defmodule ClaudetteRelay.ConcurrencyTest do
  @moduledoc """
  Exactly-once actions under real concurrency. These tests run outside the
  SQL sandbox (`:auto` mode, so each racer has its own connection and its own
  transaction): inside the sandbox every process shares one connection and
  the races could not happen. The module is synchronous, so nothing else runs
  meanwhile; the tables are emptied afterwards.
  """
  use ExUnit.Case, async: false

  import ClaudetteRelay.Fixtures
  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{
    Accounts,
    Config,
    Devices,
    Enrolments,
    Nonces,
    Oidc,
    Pipe,
    RateLimit,
    Repo,
    Teams,
    TestDevice,
    TokenOps,
    Tokens
  }

  alias ClaudetteRelay.Pipe.Quota
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Schemas.{Account, Device, LogEntry, LoginRequest, TeamMember, Token}
  alias Ecto.Adapters.SQL.Sandbox

  @racers 16
  @tables ~w(team_invites team_shared_devices team_members teams recent_connects login_requests enrolments enrol_tickets devices device_log_entries nonces tokens invites accounts)

  setup do
    Sandbox.mode(Repo, :auto)
    truncate()
    RateLimit.reset()
    Quota.reset()

    on_exit(fn ->
      truncate()
      Sandbox.mode(Repo, :manual)
    end)
  end

  defp truncate, do: Repo.query!("TRUNCATE " <> Enum.join(@tables, ", ") <> " CASCADE")

  # Starts `@racers` processes, releases them together, and returns their results.
  defp race(fun, n \\ @racers) do
    parent = self()

    tasks =
      for i <- 1..n do
        Task.async(fn ->
          send(parent, {:ready, self()})

          receive do
            :go -> fun.(i)
          end
        end)
      end

    for _ <- tasks, do: assert_receive({:ready, _}, 5_000)
    for t <- tasks, do: send(t.pid, :go)
    Task.await_many(tasks, 15_000)
  end

  defp pipe_server(results),
    do:
      Enum.find_value(results, fn
        {:ok, _, p} -> p.server
        _ -> nil
      end)

  defp oks(results), do: Enum.count(results, &match?({:ok, _}, &1))

  test "an invite with one use is redeemed exactly once" do
    {:ok, code} = Accounts.create_invite(uses: 1)
    results = race(fn i -> Accounts.redeem_invite(code, "Racer #{i}") end)
    assert oks(results) == 1
    assert Repo.aggregate(Account, :count) == 1
  end

  test "an invite with three uses is redeemed exactly three times" do
    {:ok, code} = Accounts.create_invite(uses: 3)
    results = race(fn i -> Accounts.redeem_invite(code, "Racer #{i}") end)
    assert oks(results) == 3
    assert Repo.aggregate(Account, :count) == 3
  end

  test "a refresh token rotates exactly once" do
    %{tokens: tokens} = account_with_root()
    results = race(fn _ -> Tokens.refresh(tokens.refresh_token) end)
    assert oks(results) == 1
    # Every loser presented a used token: reuse, and the family is revoked,
    # including the pair the winner was just issued.
    assert Enum.all?(
             results -- Enum.filter(results, &match?({:ok, _}, &1)),
             &(&1 == {:error, :refresh_reused})
           )

    {:ok, winner} = Enum.find(results, &match?({:ok, _}, &1))
    assert {:error, :token_revoked} = Tokens.authenticate_access(winner.access_token)
    assert {:error, :token_revoked} = Tokens.refresh(winner.refresh_token)
  end

  # Plays an append or a recovery in progress: holds the account row FOR
  # UPDATE and revokes `device` until told to commit.
  defp hold_revocation(account_id, device) do
    parent = self()

    holder =
      Task.async(fn ->
        Repo.transaction(fn ->
          Repo.query!("SELECT 1 FROM accounts WHERE id = $1 FOR UPDATE", [
            Ecto.UUID.dump!(account_id)
          ])

          Repo.update_all(from(d in Device, where: d.device_id == ^device.ed_pub),
            set: [revoked_seq: 99, revoked_at: DateTime.utc_now()]
          )

          send(parent, :holding)
          receive do: (:commit -> :ok)
        end)
      end)

    assert_receive :holding, 5_000
    holder
  end

  defp blocked?(task) do
    :timer.sleep(300)
    Task.yield(task, 0) == nil
  end

  test "a refresh waits for a revocation in progress, then gets no pair" do
    ctx = account_with_root()
    dev = TestDevice.new("Phone")
    tokens = enrol(ctx.account_id, ctx.root, dev)

    holder = hold_revocation(ctx.account_id, dev)
    refresh = Task.async(fn -> Tokens.refresh(tokens.refresh_token) end)
    assert blocked?(refresh)
    send(holder.pid, :commit)
    Task.await(holder)
    assert {:error, :token_revoked} = Task.await(refresh)
  end

  test "a device-signed token request waits for a revocation in progress, then is refused" do
    ctx = account_with_root()
    dev = TestDevice.new("Phone")
    enrol(ctx.account_id, ctx.root, dev)
    nonce = Nonces.issue_token_op(ctx.account_id, dev.ed_pub)

    sig =
      TestDevice.sign(
        dev,
        Layouts.token_op(1, Config.origin(), nonce, ctx.account_bin, dev.ed_pub)
      )

    holder = hold_revocation(ctx.account_id, dev)

    issue =
      Task.async(fn ->
        TokenOps.issue(ctx.account_id, ctx.account_bin, dev.ed_pub, nonce, sig)
      end)

    assert blocked?(issue)
    send(holder.pid, :commit)
    Task.await(holder)
    assert {:error, :device_revoked} = Task.await(issue)
  end

  # A sign-in enrolment of `dev` with a pre-enrolment pair of its own.
  defp signin_enrolment(ctx, dev, pre \\ nil) do
    pre = pre || Tokens.issue_pair(ctx.account_id, nil)
    {pre, Enrolments.create_signin(token_row(pre), signin_params(ctx, dev))}
  end

  # A request is taken once, and the time is all that tells two apart.
  defp signin_params(ctx, dev) do
    at =
      System.system_time(:millisecond) +
        rem(System.unique_integer([:monotonic, :positive]), 9_000)

    {request, sig} =
      TestDevice.enrol_request(dev, Config.origin(), ctx.account_bin, <<0::256>>, at)

    %{"device" => TestDevice.device_json(dev), "request" => request, "signature" => sig}
  end

  # Every active device is pushed the request and can post it again. If that
  # took, the approval would bind the copier's own tokens to the new device.
  test "copies of one sign-in request, racing: one is taken, and only its tokens are bound" do
    ctx = account_with_root()
    dev = TestDevice.new("New")
    params = signin_params(ctx, dev)
    copies = 5
    pairs = for _ <- 1..copies, do: Tokens.issue_pair(ctx.account_id, nil)
    rows = Enum.map(pairs, &token_row/1)
    put_open_limit(copies)

    # All past the checks before the lock, and waiting for it.
    holder = hold_row(from a in Account, where: a.id == ^ctx.account_id)

    posts =
      for row <- rows, do: Task.async(fn -> Enrolments.create_signin(row, params) end)

    assert blocked?(hd(posts))
    send(holder.pid, :commit)
    Task.await(holder)
    results = Task.await_many(posts, 15_000)

    assert oks(results) == 1
    assert Enum.count(results, &(&1 == {:error, :invalid_request})) == copies - 1

    winner = Enum.find_index(results, &match?({:ok, _}, &1))
    {:ok, %{enrolment_id: id}} = Enum.at(results, winner)
    assert {:ok, _} = Task.await(approve(ctx, id, dev))

    for {pair, i} <- Enum.with_index(pairs),
        do: assert(token_row(pair).device_id == if(i == winner, do: dev.ed_pub))
  end

  defp put_open_limit(n) do
    for {key, over} <- [
          policy: [open_signin_enrolments_per_account: n],
          rate_limits: [signin_enrolment_account: {n, 3_600}]
        ] do
      old = Application.fetch_env!(:claudette_relay, key)
      Application.put_env(:claudette_relay, key, Keyword.merge(old, over))
      on_exit(fn -> Application.put_env(:claudette_relay, key, old) end)
    end
  end

  # Locks a row of `query` until told to go on.
  defp hold_row(query) do
    parent = self()

    holder =
      Task.async(fn ->
        Repo.transaction(fn ->
          Repo.one!(from(r in query, lock: "FOR UPDATE"))
          send(parent, :holding)
          receive do: (:commit -> :ok)
        end)
      end)

    assert_receive :holding, 5_000
    holder
  end

  defp approve(ctx, id, dev) do
    entry = add_entry(ctx.account_id, ctx.root, dev)
    Task.async(fn -> Enrolments.approve(ctx.account_id, ctx.root.ed_pub, id, entry) end)
  end

  defp unbound_tokens(account_id) do
    Repo.aggregate(
      from(t in Token, where: t.account_id == ^account_id and is_nil(t.device_id)),
      :count
    )
  end

  # The approval stops at the access token it has to bind; the refresh token
  # is free. Were the device committed by then, the refresh would slip in
  # between and leave a pair without a device, which no revoke of the device
  # reaches.
  test "a refresh during an approval leaves no pair without a device" do
    ctx = account_with_root()
    dev = TestDevice.new("New")
    {pre, {:ok, %{enrolment_id: id}}} = signin_enrolment(ctx, dev)

    holder = hold_row(from t in Token, where: t.id == ^token_row(pre).id)
    approve = approve(ctx, id, dev)
    assert blocked?(approve)
    refresh = Task.async(fn -> Tokens.refresh(pre.refresh_token) end)
    # Time to slip in, if it can.
    blocked?(refresh)
    send(holder.pid, :commit)
    Task.await(holder)

    assert {:ok, _} = Task.await(approve)
    assert {:ok, pair} = Task.await(refresh)
    assert unbound_tokens(ctx.account_id) == 0

    {:ok, _} = Devices.append(ctx.account_id, revoke_entry(ctx.account_id, ctx.root, dev))
    assert {:error, :token_revoked} = Tokens.refresh(pair.refresh_token)
  end

  test "an approval binds every family its device signed in with, and no other" do
    ctx = account_with_root()
    dev = TestDevice.new("New")
    {first, {:ok, _}} = signin_enrolment(ctx, dev)
    {second, {:ok, %{enrolment_id: id}}} = signin_enrolment(ctx, dev)
    {other, {:ok, _}} = signin_enrolment(ctx, TestDevice.new("Other"))

    assert {:ok, _} = Task.await(approve(ctx, id, dev))
    for pre <- [first, second], do: assert(token_row(pre).device_id == dev.ed_pub)
    assert token_row(other).device_id == nil
  end

  test "a second sign-in enrolment waits for an approval in progress, then is refused" do
    ctx = account_with_root()
    dev = TestDevice.new("New")
    {pre, {:ok, %{enrolment_id: id}}} = signin_enrolment(ctx, dev)
    late = Tokens.issue_pair(ctx.account_id, nil)

    holder = hold_row(from t in Token, where: t.id == ^token_row(pre).id)
    approve = approve(ctx, id, dev)
    assert blocked?(approve)
    second = Task.async(fn -> signin_enrolment(ctx, dev, late) end)
    assert blocked?(second)
    send(holder.pid, :commit)
    Task.await(holder)

    assert {:ok, _} = Task.await(approve)
    assert {_, {:error, :device_known}} = Task.await(second)
  end

  test "a socket nonce is consumed exactly once" do
    %{root: root, tokens: tokens} = ctx = account_with_root()
    row = token_row(tokens)
    nonce = Nonces.issue_socket(ctx.account_id, root.ed_pub, row.id)
    results = race(fn _ -> Nonces.consume("socket", nonce) end)
    assert oks(results) == 1
  end

  test "an enrolment ticket is redeemed exactly once" do
    ctx = account_with_root()
    {:ok, ticket} = Enrolments.create_ticket(ctx.account_id, ctx.root.ed_pub, "device")
    sent = String.replace(ticket.code, "-", "")

    results =
      race(fn i ->
        dev = TestDevice.new("Racer #{i}")

        {request, sig} =
          TestDevice.enrol_request(dev, Config.origin(), <<0::128>>, Keys.sha256(sent))

        params = %{
          "code" => sent,
          "device" => TestDevice.device_json(dev),
          "request" => request,
          "signature" => sig
        }

        # Distinct addresses, so the failed-code limiter is not what stops them.
        Enrolments.redeem(params, {10, 0, 0, i})
      end)

    assert oks(results) == 1
  end

  defp pending_enrolment(ctx) do
    {:ok, ticket} = Enrolments.create_ticket(ctx.account_id, ctx.root.ed_pub, "device")
    sent = String.replace(ticket.code, "-", "")
    dev = TestDevice.new("New")
    {request, sig} = TestDevice.enrol_request(dev, Config.origin(), <<0::128>>, Keys.sha256(sent))

    params = %{
      "code" => sent,
      "device" => TestDevice.device_json(dev),
      "request" => request,
      "signature" => sig
    }

    {:ok, %{enrolment_id: id, poll_secret: secret}} = Enrolments.redeem(params, {127, 0, 0, 1})
    {dev, id, secret}
  end

  test "an enrolment is approved exactly once, and the log grows by one entry" do
    ctx = account_with_root()
    {dev, id, _secret} = pending_enrolment(ctx)
    entry = add_entry(ctx.account_id, ctx.root, dev)

    results = race(fn _ -> Enrolments.approve(ctx.account_id, ctx.root.ed_pub, id, entry) end)
    assert oks(results) == 1
    assert Repo.aggregate(LogEntry, :count) == 2
    assert %{seq: 1} = Devices.head(ctx.account_id)
  end

  test "approve and deny racing on one enrolment: exactly one wins" do
    ctx = account_with_root()
    {dev, id, secret} = pending_enrolment(ctx)
    entry = add_entry(ctx.account_id, ctx.root, dev)

    results =
      race(fn i ->
        if rem(i, 2) == 0,
          do: Enrolments.approve(ctx.account_id, ctx.root.ed_pub, id, entry),
          else: Enrolments.deny(ctx.account_id, ctx.root.ed_pub, id)
      end)

    approved = oks(results)
    denied = Enum.count(results, &(&1 == :ok))
    assert approved + denied == 1

    # The poll agrees with whichever won, and the log with it.
    {:ok, %{status: status}} = Enrolments.poll(id, secret)
    assert status == if(approved == 1, do: "approved", else: "denied")
    assert Repo.aggregate(LogEntry, :count) == 1 + approved
  end

  test "an approved enrolment delivers its tokens exactly once" do
    ctx = account_with_root()
    {dev, id, secret} = pending_enrolment(ctx)

    {:ok, _} =
      Enrolments.approve(
        ctx.account_id,
        ctx.root.ed_pub,
        id,
        add_entry(ctx.account_id, ctx.root, dev)
      )

    results = race(fn _ -> Enrolments.poll(id, secret) end)
    assert Enum.count(results, &match?({:ok, %{status: "approved"}}, &1)) == 1
  end

  test "concurrent appends at the same seq: exactly one wins, no fork" do
    ctx = account_with_root()

    entries =
      for i <- 1..@racers, do: add_entry(ctx.account_id, ctx.root, TestDevice.new("Racer #{i}"))

    results = race(fn i -> Devices.append(ctx.account_id, Enum.at(entries, i - 1)) end)
    assert oks(results) == 1
    assert Repo.aggregate(LogEntry, :count) == 2
  end

  test "the root entry is posted exactly once" do
    account = Accounts.insert_account("Sean")
    account_bin = bin(account.id)

    results =
      race(fn i ->
        dev = TestDevice.new("Root #{i}")
        {entry, _} = TestDevice.entry(dev, TestDevice.add_record(dev, dev, account_bin, 0))
        Devices.append(account.id, entry, root: true)
      end)

    assert oks(results) == 1
    assert Repo.aggregate(LogEntry, :count) == 1
  end

  test "a completed OIDC login delivers its tokens exactly once" do
    {:ok, login} = Oidc.start("Laptop")
    account = Accounts.insert_account("Ada")

    Repo.update_all(LoginRequest,
      set: [status: "complete", account_id: account.id, account_created: true]
    )

    results = race(fn _ -> Oidc.poll(login.login_id, login.poll_secret) end)
    assert Enum.count(results, &match?({:ok, %{status: "complete"}}, &1)) == 1
  end

  test "a pipe ticket is claimed exactly once" do
    {:ok, pipe} =
      Pipe.create(%{
        request_id: Ecto.UUID.bingenerate(),
        guest_device: Keys.random(32),
        guest_account: Ecto.UUID.generate(),
        host_device: Keys.random(32),
        host_account: Ecto.UUID.generate()
      })

    # Racers stay alive until every result is in: an end that leaves would
    # stop the pipe and turn later claims into errors for the wrong reason.
    parent = self()

    racers =
      for _ <- 1..@racers do
        spawn_link(fn ->
          receive do: (:go -> send(parent, {:claim, Pipe.claim(pipe.initiator_ticket)}))
          receive do: (:done -> :ok)
        end)
      end

    Enum.each(racers, &send(&1, :go))

    results =
      for _ <- racers,
          do: receive(do: ({:claim, r} -> r), after: (5_000 -> flunk("racer timed out")))

    assert Enum.count(results, &match?({:ok, _, _}, &1)) == 1
    assert Process.alive?(pipe_server(results))
    Enum.each(racers, &send(&1, :done))
  end

  defp teams_on do
    features = Application.fetch_env!(:claudette_relay, :features)
    Application.put_env(:claudette_relay, :features, Map.put(features, :teams, true))
    on_exit(fn -> Application.put_env(:claudette_relay, :features, features) end)
  end

  defp team_ctx(a),
    do: %{account_id: a.account_id, account_bin: a.account_bin, device_id: a.root.ed_pub}

  defp members(team_id),
    do: Repo.aggregate(from(m in TeamMember, where: m.team_id == ^team_id), :count)

  test "a link invite is redeemed exactly once, by one of many accounts" do
    teams_on()
    owner = account_with_root()

    {:ok, %{team_id: team_id}} =
      Teams.dispatch("team_create", team_ctx(owner), %{"name" => "Race"})

    {_, secret, record, sig} = TestDevice.team_invite(owner.root, bin(team_id), owner.account_bin)

    {:ok, %{invite_id: invite_id}} =
      Teams.dispatch("team_invite_create", team_ctx(owner), %{
        "team_id" => team_id,
        "invite" => record,
        "signature" => sig
      })

    racers = for _ <- 1..@racers, do: account_with_root()
    payload = %{"invite_id" => invite_id, "secret" => Encoding.b64(secret)}

    results =
      race(fn i ->
        Teams.dispatch("team_invite_redeem", team_ctx(Enum.at(racers, i - 1)), payload)
      end)

    assert oks(results) == 1
    assert Enum.count(results, &(&1 == {:error, :invalid_invite})) == @racers - 1
    assert members(team_id) == 2
  end

  test "a targeted invite redeemed by several devices of its account at once joins it once" do
    teams_on()
    owner = account_with_root()
    target = account_with_root()
    devices = for _ <- 2..@racers, do: TestDevice.new()
    Enum.each(devices, &enrol(target.account_id, target.root, &1))

    {:ok, %{team_id: team_id}} =
      Teams.dispatch("team_create", team_ctx(owner), %{"name" => "Race"})

    {_, nil, record, sig} =
      TestDevice.team_invite(owner.root, bin(team_id), owner.account_bin,
        target: target.account_bin
      )

    {:ok, %{invite_id: invite_id}} =
      Teams.dispatch("team_invite_create", team_ctx(owner), %{
        "team_id" => team_id,
        "target_account_id" => target.account_id,
        "invite" => record,
        "signature" => sig
      })

    ctxs = [team_ctx(target) | Enum.map(devices, &%{team_ctx(target) | device_id: &1.ed_pub})]

    results =
      race(fn i ->
        Teams.dispatch("team_invite_redeem", Enum.at(ctxs, i - 1), %{"invite_id" => invite_id})
      end)

    assert oks(results) == 1
    assert members(team_id) == 2
  end

  test "teams_per_account is exact under concurrent creates and redeems by one account" do
    teams_on()

    owner = account_with_root()
    joiner = account_with_root()
    half = div(@racers, 2)

    invites =
      for i <- 1..half do
        {:ok, %{team_id: team_id}} =
          Teams.dispatch("team_create", team_ctx(owner), %{"name" => "T#{i}"})

        {_, secret, record, sig} =
          TestDevice.team_invite(owner.root, bin(team_id), owner.account_bin)

        {:ok, %{invite_id: id}} =
          Teams.dispatch("team_invite_create", team_ctx(owner), %{
            "team_id" => team_id,
            "invite" => record,
            "signature" => sig
          })

        %{"invite_id" => id, "secret" => Encoding.b64(secret)}
      end

    # The owner made its teams; now cap every account at 4.
    policy = Application.fetch_env!(:claudette_relay, :policy)
    Application.put_env(:claudette_relay, :policy, Keyword.put(policy, :teams_per_account, 4))
    on_exit(fn -> Application.put_env(:claudette_relay, :policy, policy) end)

    results =
      race(fn i ->
        if i <= half,
          do: Teams.dispatch("team_create", team_ctx(joiner), %{"name" => "J#{i}"}),
          else:
            Teams.dispatch("team_invite_redeem", team_ctx(joiner), Enum.at(invites, i - half - 1))
      end)

    assert oks(results) == 4
    assert Enum.count(results, &(&1 == {:error, :too_many_teams})) == @racers - 4

    assert Repo.aggregate(
             from(m in TeamMember, where: m.account_id == ^joiner.account_id),
             :count
           ) ==
             4
  end

  ## Mailbox (21.6)

  defp mailbox_pair do
    s = account_with_root(TestDevice.new("Sam's Mac"), "Sam")
    r = account_with_root(TestDevice.new("Rae's Mac"), "Rae")
    r2 = TestDevice.new("Rae's Studio")
    enrol(r.account_id, r.root, r2)
    now = DateTime.utc_now()

    Repo.insert!(%ClaudetteRelay.Schemas.RecentConnect{
      id: Ecto.UUID.generate(),
      request_id: Ecto.UUID.generate(),
      guest_account_id: s.account_id,
      guest_device_id: s.root.ed_pub,
      host_account_id: r.account_id,
      host_device_id: r.root.ed_pub,
      offered_at: now,
      accepted_at: now
    })

    ctx = %{account_id: s.account_id, account_bin: bin(s.account_id), device_id: s.root.ed_pub}
    {s, r, r2, ctx}
  end

  defp mailbox_post(ctx, item),
    do: ClaudetteRelay.Mailbox.post(ctx, item.body, System.system_time(:millisecond))

  test "a mailbox item is fetched at most 3 times per device" do
    {s, r, _r2, ctx} = mailbox_pair()
    item = ClaudetteRelay.TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
    {:ok, _} = mailbox_post(ctx, item)

    results = race(fn _ -> ClaudetteRelay.Mailbox.fetch(r.root.ed_pub, item.item_id) end)
    assert oks(results) == 3
    assert Enum.count(results, &match?({:error, {:fetch_limit, _}}, &1)) == @racers - 3
  end

  test "the last two acks of an item, racing, delete it exactly once" do
    {s, r, r2, ctx} = mailbox_pair()

    for _ <- 1..5 do
      item = ClaudetteRelay.TestMailbox.item(s.root, s.account_id, [r.root.ed_pub, r2.ed_pub])
      {:ok, _} = mailbox_post(ctx, item)
      devices = {r.root.ed_pub, r2.ed_pub}

      assert race(fn i -> ClaudetteRelay.Mailbox.ack(elem(devices, i - 1), item.item_id) end, 2) ==
               [:ok, :ok]

      refute Repo.exists?(
               from i in ClaudetteRelay.Schemas.MailboxItem, where: i.id == ^item.item_id
             )
    end
  end

  test "identical mailbox posts, racing, store one item and all succeed" do
    {s, r, _r2, ctx} = mailbox_pair()
    item = ClaudetteRelay.TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])

    bodies = fn ->
      length(Path.wildcard(Path.join([ClaudetteRelay.Mailbox.DiskStorage.dir(), "*", "*"])))
    end

    before = bodies.()

    results = race(fn _ -> mailbox_post(ctx, item) end)
    assert oks(results) == @racers
    # Every losing racer deleted the body it wrote: one body is left.
    assert bodies.() == before + 1
    assert results |> Enum.uniq() |> length() == 1
    assert Repo.aggregate(ClaudetteRelay.Schemas.MailboxItem, :count) == 1
    assert Repo.aggregate(ClaudetteRelay.Schemas.MailboxDelivery, :count) == 1
  end

  test "the per (sender account, device) cap is exact under concurrent posts" do
    {s, r, _r2, ctx} = mailbox_pair()
    cap = 5
    policy = Application.fetch_env!(:claudette_relay, :policy)

    Application.put_env(
      :claudette_relay,
      :policy,
      Keyword.put(policy, :mailbox_pending_per_sender_device, cap)
    )

    on_exit(fn -> Application.put_env(:claudette_relay, :policy, policy) end)

    results =
      race(
        fn _ ->
          mailbox_post(
            ctx,
            ClaudetteRelay.TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
          )
        end,
        cap + 10
      )

    assert oks(results) == cap
    assert Enum.count(results, &match?({:error, {:mailbox_full, _}}, &1)) == 10
  end

  test "posts racing a recipient's revocation leave no delivery to it" do
    {s, r, r2, ctx} = mailbox_pair()
    r2_ed = r2.ed_pub

    results =
      race(fn
        1 ->
          {:ok, result} = Devices.append(r.account_id, revoke_entry(r.account_id, r.root, r2))
          Devices.after_append(r.account_id, result)
          :revoked

        _ ->
          item = ClaudetteRelay.TestMailbox.item(s.root, s.account_id, [r2_ed])
          mailbox_post(ctx, item)
      end)

    assert :revoked in results

    refute Repo.exists?(
             from d in ClaudetteRelay.Schemas.MailboxDelivery, where: d.device_id == ^r2_ed
           )
  end
end
