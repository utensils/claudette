defmodule ClaudetteRelayWeb.MailboxTest do
  @moduledoc """
  The mailbox (PROTOCOL.md 21): posting with every check of 21.6 in order,
  addressing (21.8), caps and rate limits (21.10, 15), fetch, ack, withdraw,
  the sent list, expiry, revocation, the `mailbox_item` push (21.7) and the
  phase 3 log-read rules (6.6).
  """
  use ClaudetteRelay.RelayCase

  @timeout 5_000

  import Ecto.Query

  alias ClaudetteRelay.{Accounts, Devices, Mailbox, Repo, Sweeper, TestMailbox}
  alias ClaudetteRelay.Mailbox.Storage
  alias ClaudetteRelay.Protocol.MailboxLayouts
  alias ClaudetteRelay.Schemas.{MailboxDelivery, MailboxItem, RecentConnect, Team, TeamMember}
  alias Phoenix.Socket.Broadcast

  @type_header "application/vnd.claudette.mailbox-item"

  setup do
    features_on()
    s = Fixtures.account_with_root(TestDevice.new("Sam's Mac"), "Sam")
    r = Fixtures.account_with_root(TestDevice.new("Rae's Mac"), "Rae")
    %{s: s, r: r}
  end

  ## Helpers

  defp authed(tokens),
    do: build_conn() |> put_req_header("authorization", "Bearer " <> tokens.access_token)

  defp post_body(tokens, body, content_type \\ @type_header) do
    tokens
    |> authed()
    |> put_req_header("content-type", content_type)
    |> post("/api/v1/mailbox/items", body)
  end

  defp post_item(acc, recipients, opts \\ []) do
    item = TestMailbox.item(acc.root, acc.account_id, ids(recipients), opts)
    {post_body(acc.tokens, item.body), item}
  end

  defp ids(devices), do: Enum.map(devices, fn %{ed_pub: pub} -> pub end)

  defp error(conn, status) do
    %{"error" => error} = json_response(conn, status)
    error
  end

  defp code(conn, status), do: error(conn, status)["code"]

  defp fetch(tokens, item_id), do: tokens |> authed() |> get("/api/v1/mailbox/items/#{item_id}")

  defp ack(tokens, item_id),
    do: tokens |> authed() |> post("/api/v1/mailbox/items/#{item_id}/ack")

  defp withdraw(tokens, item_id),
    do: tokens |> authed() |> delete("/api/v1/mailbox/items/#{item_id}")

  defp pending(tokens),
    do:
      tokens |> authed() |> get("/api/v1/mailbox/items") |> json_response(200) |> Map.get("items")

  defp sent(tokens, before \\ nil) do
    path = if before, do: "/api/v1/mailbox/sent?before=#{before}", else: "/api/v1/mailbox/sent"
    tokens |> authed() |> get(path)
  end

  # An accepted connect between the two accounts' roots, `ago_s` seconds ago.
  defp connect!(guest, host, opts \\ []) do
    at = DateTime.add(DateTime.utc_now(), -Keyword.get(opts, :ago_s, 0), :second)

    Repo.insert!(%RecentConnect{
      id: Ecto.UUID.generate(),
      request_id: Ecto.UUID.generate(),
      guest_account_id: guest.account_id,
      guest_device_id: guest.root.ed_pub,
      host_account_id: host.account_id,
      host_device_id: host.root.ed_pub,
      offered_at: at,
      accepted_at: if(Keyword.get(opts, :accepted, true), do: at)
    })
  end

  defp enrol_desk(acc, name, kind \\ 1) do
    dev = TestDevice.new(name, kind)
    tokens = Fixtures.enrol(acc.account_id, acc.root, dev)
    {dev, tokens}
  end

  defp revoke!(acc, dev) do
    {:ok, result} = Devices.append(acc.account_id, revoke_entry(acc.account_id, acc.root, dev))
    Devices.after_append(acc.account_id, result)
  end

  defp team!([owner | _] = accounts) do
    team_id = Ecto.UUID.generate()
    now = DateTime.utc_now()

    Repo.insert!(%Team{
      id: team_id,
      name: "Crew",
      created_by_account_id: owner.account_id,
      owner_account_id: owner.account_id,
      inserted_at: now,
      updated_at: now
    })

    for acc <- accounts,
        do:
          Repo.insert!(%TeamMember{team_id: team_id, account_id: acc.account_id, joined_at: now})
  end

  defp storage_key(item_id),
    do: Repo.one(from i in MailboxItem, where: i.id == ^item_id, select: i.storage_key)

  defp stored?(item_id), do: Repo.exists?(from i in MailboxItem, where: i.id == ^item_id)

  ## Posting and receiving

  describe "a full exchange" do
    test "post, push, list, fetch, ack; the item goes with its last delivery", %{s: s, r: r} do
      connect!(s, r)
      {r2, r2_tokens} = enrol_desk(r, "Rae's Studio")
      @endpoint.subscribe("device:" <> r.root.device_id)

      {conn, item} = post_item(s, [r.root, r2])

      assert json_response(conn, 201) == %{
               "item_id" => item.item_id,
               "expires_at" =>
                 item.header
                 |> MailboxLayouts.parse_header(256)
                 |> elem(1)
                 |> Map.get(:expires_at),
               "recipients" => 2
             }

      topic = "device:" <> r.root.device_id
      sender_account = s.account_id
      sender_device = s.root.device_id
      item_id = item.item_id

      assert_receive %Broadcast{
                       topic: ^topic,
                       event: "mailbox_item",
                       payload: %{
                         item_id: ^item_id,
                         sender_account_id: ^sender_account,
                         sender_device_id: ^sender_device,
                         padded_size: 65_536,
                         expires_at: _
                       }
                     },
                     @timeout

      assert [%{"item_id" => ^item_id, "sender_account_id" => ^sender_account} = listed] =
               pending(r.tokens)

      assert listed["sender_device_id"] == sender_device
      assert listed["padded_size"] == 65_536

      conn = fetch(r.tokens, item.item_id)
      assert get_resp_header(conn, "content-type") == [@type_header]

      # This device's wrap only, in the header's order.
      wrap = Enum.at(item.wraps, Enum.find_index(item.recipients, &(&1 == r.root.ed_pub)))

      assert response(conn, 200) ==
               <<byte_size(item.header)::32>> <>
                 item.header <> item.signature <> wrap <> item.ciphertext

      key = storage_key(item.item_id)
      assert {:ok, _} = Storage.get(key)

      assert json_response(ack(r.tokens, item.item_id), 200) == %{}
      assert pending(r.tokens) == []
      assert code(fetch(r.tokens, item.item_id), 404) == "not_found"
      assert code(ack(r.tokens, item.item_id), 404) == "not_found"
      assert stored?(item.item_id)

      # The sender's list shows who has yet to acknowledge.
      assert %{"items" => [%{"pending_device_ids" => [pending_id]}]} =
               json_response(sent(s.tokens), 200)

      assert pending_id == r2.device_id

      assert json_response(ack(r2_tokens, item.item_id), 200) == %{}
      refute stored?(item.item_id)
      assert Storage.get(key) == {:error, :not_found}
      assert json_response(sent(s.tokens), 200)["items"] == []
    end

    test "a fetch with any Accept header gets the binary item", %{s: s, r: r} do
      connect!(s, r)
      {conn, item} = post_item(s, [r.root])
      assert conn.status == 201

      conn =
        r.tokens
        |> authed()
        |> put_req_header("accept", @type_header)
        |> get("/api/v1/mailbox/items/#{item.item_id}")

      assert conn.status == 200
    end

    test "an identical re-post returns the same 201 and changes nothing", %{s: s, r: r} do
      connect!(s, r)
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
      first = post_body(s.tokens, item.body) |> json_response(201)

      topic = "device:" <> r.root.device_id
      @endpoint.subscribe(topic)

      assert post_body(s.tokens, item.body) |> json_response(201) == first
      refute_receive %Broadcast{topic: ^topic, event: "mailbox_item"}, 100
      assert Repo.aggregate(MailboxItem, :count) == 1
      assert Repo.aggregate(MailboxDelivery, :count) == 1

      # Any other reuse of the id is refused.
      other = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub], item_id: item.item_id)
      assert code(post_body(s.tokens, other.body), 400) == "invalid_request"
    end

    test "a sender may address its own account's desktops, itself included", %{s: s} do
      {desk, desk_tokens} = enrol_desk(s, "Sam's Studio")
      {conn, item} = post_item(s, [s.root, desk])
      assert json_response(conn, 201)["recipients"] == 2
      assert [%{"item_id" => id}] = pending(desk_tokens)
      assert id == item.item_id
    end

    test "a shared team makes another account addressable", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root])
      assert code(conn, 403) == "not_reachable"

      team!([s, r])

      {conn, _} = post_item(s, [r.root])
      assert conn.status == 201
    end
  end

  ## Refusals, in the order of 21.6

  describe "post refusals" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "a wrong content type", %{s: s, r: r} do
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])

      assert code(post_body(s.tokens, item.body, "application/octet-stream"), 400) ==
               "invalid_request"
    end

    test "a declared body over the cap is refused before it is read", %{s: s} do
      put_limits(%{mailbox_item_max_bytes: 65_536})

      conn =
        s.tokens
        |> authed()
        |> put_req_header("content-type", @type_header)
        |> put_req_header("content-length", Integer.to_string(65_536 + 65_536 + 1))
        |> post("/api/v1/mailbox/items", "x")

      assert code(conn, 413) == "item_too_large"
    end

    test "a body over the cap without a declared length", %{s: s, r: r} do
      put_limits(%{mailbox_item_max_bytes: 65_536})
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub], padded_size: 131_072)
      assert code(post_body(s.tokens, item.body), 413) == "item_too_large"
    end

    test "framing: short, long, or a header_len that disagrees", %{s: s, r: r} do
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
      body = item.body
      <<len::32, rest::binary>> = body

      for bad <- [
            body <> <<0>>,
            binary_part(body, 0, byte_size(body) - 1),
            <<len + 1::32>> <> rest,
            <<len - 1::32>> <> rest,
            <<>>,
            <<0, 0>>
          ] do
        assert code(post_body(s.tokens, bad), 400) == "invalid_request"
      end
    end

    test "header parse: content kind, order, duplicates, count", %{s: s, r: r} do
      {r2, _} = enrol_desk(r, "Rae's Studio")
      [lo, hi] = Enum.sort([r.root.ed_pub, r2.ed_pub])

      for opts <- [
            [content_kind: 2],
            [recipients_override: [hi, lo]],
            [recipients_override: [lo, lo]]
          ] do
        recipients = Keyword.get(opts, :recipients_override, [lo])
        opts = Keyword.delete(opts, :recipients_override) |> Keyword.put(:sort, false)
        item = TestMailbox.item(s.root, s.account_id, recipients, opts)
        assert code(post_body(s.tokens, item.body), 400) == "invalid_request", inspect(opts)
      end

      put_limits(%{mailbox_max_recipients: 1})
      item = TestMailbox.item(s.root, s.account_id, [lo, hi])
      assert code(post_body(s.tokens, item.body), 400) == "invalid_request"
    end

    test "another relay's origin", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root], origin: "https://other.example.com")
      assert code(conn, 400) == "invalid_request"
    end

    test "a header naming another account or device than the token's", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root], sender_account: Fixtures.bin(r.account_id))
      assert code(conn, 400) == "invalid_request"

      {conn, _} = post_item(s, [r.root], sender_device: r.root.ed_pub, sign_with: r.root)
      assert code(conn, 400) == "invalid_request"
    end

    test "created_at outside the clock skew", %{s: s, r: r} do
      now = System.system_time(:millisecond)

      for created_at <- [now - 121_000, now + 121_000] do
        {conn, _} = post_item(s, [r.root], created_at: created_at)
        assert code(conn, 400) == "clock_skew"
      end

      {conn, _} = post_item(s, [r.root], created_at: now - 100_000)
      assert conn.status == 201
    end

    test "expires_at not after created_at, or past the expiry cap", %{s: s, r: r} do
      now = System.system_time(:millisecond)

      for expires_at <- [now, now - 1, now + 2_592_000_000 + 1] do
        {conn, _} = post_item(s, [r.root], created_at: now, expires_at: expires_at)
        assert code(conn, 400) == "invalid_request"
      end

      {conn, _} = post_item(s, [r.root], created_at: now, expires_at: now + 2_592_000_000)
      assert conn.status == 201

      put_limits(%{mailbox_max_expiry_seconds: 3_600})
      {conn, _} = post_item(s, [r.root], created_at: now, expires_at: now + 3_600_001)
      assert code(conn, 400) == "invalid_request"
    end

    test "padded_size: not a bucket, or above the operator's cap", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root], padded_size: 65_537)
      assert code(conn, 400) == "invalid_request"

      {conn, _} = post_item(s, [r.root], padded_size: 32_768)
      assert code(conn, 400) == "invalid_request"

      # 128 KiB is a bucket above an operator cap of 64 KiB. Over HTTP the
      # body-length check answers first (tested above), so the padded_size
      # check is exercised on the context directly.
      put_limits(%{mailbox_item_max_bytes: 65_536})
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub], padded_size: 131_072)
      ctx = %{account_id: s.account_id, account_bin: s.account_bin, device_id: s.root.ed_pub}
      now = System.system_time(:millisecond)
      assert Mailbox.post(ctx, item.body, now) == {:error, :item_too_large}
    end

    test "a 2 MiB item round-trips", %{s: s, r: r} do
      {conn, item} = post_item(s, [r.root], padded_size: 2_097_152)
      assert conn.status == 201
      body = response(fetch(r.tokens, item.item_id), 200)
      assert byte_size(body) == 4 + byte_size(item.header) + 64 + 80 + 2_097_152
      assert binary_part(body, byte_size(body) - 2_097_152, 2_097_152) == item.ciphertext
    end

    test "a body_hash that does not match the ciphertext", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root], body_hash: :crypto.strong_rand_bytes(32))
      assert code(conn, 400) == "invalid_request"
    end

    test "a signature that does not verify", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root], sign_with: TestDevice.new())
      assert code(conn, 403) == "signature_invalid"
    end

    test "a pre-enrolment token", %{s: s, r: r} do
      pre = ClaudetteRelay.Tokens.issue_pair(s.account_id, nil)
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
      assert code(post_body(pre, item.body), 403) == "pre_enrolment_only"
      assert code(pre |> authed() |> get("/api/v1/mailbox/items"), 403) == "pre_enrolment_only"
    end

    test "the post rate limit", %{s: s, r: r} do
      put_keyword(:rate_limits, mailbox_post_account: {1, 3_600})
      {conn, _} = post_item(s, [r.root])
      assert conn.status == 201
      {conn, _} = post_item(s, [r.root])
      assert code(conn, 429) == "rate_limited"
      assert error(conn, 429)["retry_after"] > 0
    end
  end

  ## Addressing (21.8)

  describe "not_reachable" do
    test "another account with no team and no accepted connect", %{s: s, r: r} do
      {conn, _} = post_item(s, [r.root])

      assert error(conn, 403) == %{
               "code" => "not_reachable",
               "message" => "1 recipient cannot be addressed",
               "device_ids" => [r.root.device_id]
             }
    end

    test "an offer that was not accepted, or an accepted connect older than 24 hours",
         %{s: s, r: r} do
      connect!(r, s, accepted: false)
      {conn, _} = post_item(s, [r.root])
      assert code(conn, 403) == "not_reachable"

      connect!(s, r, ago_s: 86_401)
      {conn, _} = post_item(s, [r.root])
      assert code(conn, 403) == "not_reachable"
    end

    test "an accepted connect counts in either direction, per account", %{s: s, r: r} do
      # The connect was between the roots; another device of each account
      # benefits.
      connect!(r, s)
      {s2, s2_tokens} = enrol_desk(s, "Sam's Studio")
      {r2, _} = enrol_desk(r, "Rae's Studio")
      item = TestMailbox.item(s2, s.account_id, [r2.ed_pub])
      assert post_body(s2_tokens, item.body).status == 201
    end

    test "phones and servers are refused, even in the sender's own account", %{s: s, r: r} do
      connect!(s, r)
      {phone, _} = enrol_desk(s, "Sam's Phone", 2)
      {server, _} = enrol_desk(r, "Rae's Server", 3)
      {conn, _} = post_item(s, [phone, server, r.root])

      error = error(conn, 403)
      assert error["code"] == "not_reachable"
      assert Enum.sort(error["device_ids"]) == Enum.sort([phone.device_id, server.device_id])
      assert error["message"] == "2 recipients cannot be addressed"
    end

    test "revoked and unknown devices, all listed together", %{s: s, r: r} do
      connect!(s, r)
      {gone, _} = enrol_desk(r, "Rae's Old Mac")
      revoke!(r, gone)
      stranger = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      unknown = TestDevice.new()

      {conn, _} = post_item(s, [gone, unknown, stranger.root, r.root])
      error = error(conn, 403)

      assert Enum.sort(error["device_ids"]) ==
               Enum.sort([gone.device_id, unknown.device_id, stranger.root.device_id])

      assert Repo.aggregate(MailboxItem, :count) == 0
    end

    test "a team counts only while teams is on", %{s: s, r: r} do
      team!([s, r])

      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :teams, false)
      )

      {conn, _} = post_item(s, [r.root])
      assert code(conn, 403) == "not_reachable"
    end
  end

  ## Caps (21.10)

  describe "caps" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "stored bytes per sender account", %{s: s, r: r} do
      put_limits(%{mailbox_account_stored_bytes: 131_072})
      assert elem(post_item(s, [r.root]), 0).status == 201
      assert elem(post_item(s, [r.root]), 0).status == 201
      {conn, _} = post_item(s, [r.root])
      assert code(conn, 403) == "quota_exceeded"

      # Each item counts once, however many recipients it has.
      Repo.delete_all(MailboxItem)
      {r2, _} = enrol_desk(r, "Rae's Studio")
      assert elem(post_item(s, [r.root, r2]), 0).status == 201
      assert elem(post_item(s, [r.root, r2]), 0).status == 201
    end

    test "pending deliveries per recipient device, listing every full device", %{s: s, r: r} do
      put_limits(%{mailbox_pending_per_device: 2})
      {r2, _} = enrol_desk(r, "Rae's Studio")
      {r3, _} = enrol_desk(r, "Rae's Laptop")

      # Two items from two senders fill r.root and r2; r3 stays free.
      other = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      connect!(other, r)
      assert elem(post_item(s, [r.root, r2]), 0).status == 201
      assert elem(post_item(other, [r.root, r2]), 0).status == 201

      {conn, _} = post_item(s, [r.root, r2, r3])
      error = error(conn, 409)
      assert error["code"] == "mailbox_full"
      assert Enum.sort(error["device_ids"]) == Enum.sort([r.root.device_id, r2.device_id])
      assert error["message"] == "2 recipients have too many pending items"

      assert elem(post_item(s, [r3]), 0).status == 201
    end

    test "pending deliveries per (sender account, device)", %{s: s, r: r} do
      put_keyword(:policy, mailbox_pending_per_sender_device: 1)
      assert elem(post_item(s, [r.root]), 0).status == 201
      {conn, _} = post_item(s, [r.root])
      assert error(conn, 409)["device_ids"] == [r.root.device_id]

      # Another sender is not held back by s's items.
      other = Fixtures.account_with_root(TestDevice.new("Kim's Mac"), "Kim")
      connect!(other, r)
      assert elem(post_item(other, [r.root]), 0).status == 201
    end

    test "quota_exceeded is checked before mailbox_full", %{s: s, r: r} do
      put_limits(%{mailbox_account_stored_bytes: 65_536})
      put_keyword(:policy, mailbox_pending_per_sender_device: 1)
      assert elem(post_item(s, [r.root]), 0).status == 201
      {conn, _} = post_item(s, [r.root])
      assert code(conn, 403) == "quota_exceeded"
    end

    test "the pending list is capped at mailbox_pending_per_device, oldest first", %{s: s, r: r} do
      now = System.system_time(:millisecond)

      ids =
        for i <- 1..3 do
          {conn, item} = post_item(s, [r.root], created_at: now - 3_000 + i * 1_000)
          assert conn.status == 201
          item.item_id
        end

      assert Enum.map(pending(r.tokens), & &1["item_id"]) == ids
      put_limits(%{mailbox_pending_per_device: 2})
      assert Enum.map(pending(r.tokens), & &1["item_id"]) == Enum.take(ids, 2)
    end
  end

  ## Fetch, ack and withdraw

  describe "fetch" do
    setup %{s: s, r: r} do
      connect!(s, r)
      {conn, item} = post_item(s, [r.root])
      assert conn.status == 201
      %{item: item}
    end

    test "at most 3 fetches per (item, device), then fetch_limit", %{r: r, item: item} do
      for _ <- 1..3, do: assert(fetch(r.tokens, item.item_id).status == 200)
      conn = fetch(r.tokens, item.item_id)
      # Not rate_limited: the cap never resets, so a client must not retry.
      assert code(conn, 429) == "fetch_limit"
      # retry_after is the time until the item expires, not a backoff.
      retry_after = error(conn, 429)["retry_after"]
      assert retry_after > 300
      assert get_resp_header(conn, "retry-after") == [Integer.to_string(retry_after)]

      # The device can still acknowledge it.
      assert ack(r.tokens, item.item_id).status == 200
      assert code(fetch(r.tokens, item.item_id), 404) == "not_found"
    end

    test "another device, an unknown id and a malformed id are all not_found",
         %{s: s, r: r, item: item} do
      {_, r2_tokens} = enrol_desk(r, "Rae's Studio")
      assert code(fetch(r2_tokens, item.item_id), 404) == "not_found"
      assert code(fetch(s.tokens, item.item_id), 404) == "not_found"
      assert code(ack(r2_tokens, item.item_id), 404) == "not_found"
      assert code(fetch(r.tokens, Ecto.UUID.generate()), 404) == "not_found"
      assert code(fetch(r.tokens, "not-a-uuid"), 404) == "not_found"
      assert code(fetch(r.tokens, String.upcase(item.item_id)), 404) == "not_found"
    end

    test "the per-device fetch rate limit", %{r: r, item: item} do
      put_keyword(:rate_limits, mailbox_fetch_device: {1, 60})
      assert fetch(r.tokens, item.item_id).status == 200
      # The rate, not the cap: rate_limited, with a short retry_after.
      conn = fetch(r.tokens, item.item_id)
      assert code(conn, 429) == "rate_limited"
      assert error(conn, 429)["retry_after"] <= 60
    end
  end

  describe "withdraw" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "before any fetch: every delivery goes, and the item is not_found", %{s: s, r: r} do
      {r2, r2_tokens} = enrol_desk(r, "Rae's Studio")
      {conn, item} = post_item(s, [r.root, r2])
      assert conn.status == 201
      key = storage_key(item.item_id)

      # Any active device of the sender's account may withdraw.
      {_, s2_tokens} = enrol_desk(s, "Sam's Studio")
      assert json_response(withdraw(s2_tokens, item.item_id), 200) == %{"pending" => 2}

      refute stored?(item.item_id)
      assert Storage.get(key) == {:error, :not_found}
      assert code(fetch(r.tokens, item.item_id), 404) == "not_found"
      assert pending(r2_tokens) == []
      assert code(withdraw(s.tokens, item.item_id), 404) == "not_found"
    end

    test "counts only the deliveries left", %{s: s, r: r} do
      {r2, _} = enrol_desk(r, "Rae's Studio")
      {_, item} = post_item(s, [r.root, r2])
      assert ack(r.tokens, item.item_id).status == 200
      assert json_response(withdraw(s.tokens, item.item_id), 200) == %{"pending" => 1}
    end

    test "another account's item is not_found", %{s: s, r: r} do
      {_, item} = post_item(s, [r.root])
      assert code(withdraw(r.tokens, item.item_id), 404) == "not_found"
      assert stored?(item.item_id)
    end
  end

  describe "rate limits" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "the pending and sent lists share one limit per device", %{s: s} do
      put_keyword(:rate_limits, mailbox_list_device: {1, 60})
      assert s.tokens |> authed() |> get("/api/v1/mailbox/items") |> json_response(200)
      assert code(sent(s.tokens), 429) == "rate_limited"
      assert code(s.tokens |> authed() |> get("/api/v1/mailbox/items"), 429) == "rate_limited"
    end

    test "ack, per device", %{s: s, r: r} do
      put_keyword(:rate_limits, mailbox_ack_device: {1, 60})
      {_, a} = post_item(s, [r.root])
      {_, b} = post_item(s, [r.root])
      assert ack(r.tokens, a.item_id).status == 200
      assert code(ack(r.tokens, b.item_id), 429) == "rate_limited"
    end

    test "withdraw, per device", %{s: s, r: r} do
      put_keyword(:rate_limits, mailbox_withdraw_device: {1, 60})
      {_, a} = post_item(s, [r.root])
      {_, b} = post_item(s, [r.root])
      assert withdraw(s.tokens, a.item_id).status == 200
      assert code(withdraw(s.tokens, b.item_id), 429) == "rate_limited"
    end
  end

  ## The sent list

  describe "sent list" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "pages newest first by (created_at, item_id), with tied timestamps", %{s: s, r: r} do
      put_keyword(:policy, mailbox_sent_page_items: 2)
      now = System.system_time(:millisecond)

      # Five items: three share one created_at, one is older, one newer.
      times = [now, now, now, now - 5_000, now + 5_000]

      posted =
        for t <- times do
          {conn, item} = post_item(s, [r.root], created_at: t)
          assert conn.status == 201
          {t, Ecto.UUID.dump!(item.item_id), item.item_id}
        end

      expected =
        posted |> Enum.sort(:desc) |> Enum.map(fn {_, _, id} -> id end)

      pages = collect_pages(s.tokens, nil, [])
      assert Enum.map(pages, &length/1) == [2, 2, 1]
      assert pages |> List.flatten() |> Enum.map(& &1["item_id"]) == expected
    end

    test "another account's items are not listed; a bad cursor is invalid_request",
         %{s: s, r: r} do
      {_, _} = post_item(s, [r.root])

      assert json_response(sent(r.tokens), 200) == %{
               "items" => [],
               "more" => false,
               "next" => nil
             }

      for bad <- [
            "x",
            "1.2",
            "-1.#{Ecto.UUID.generate()}",
            "01.#{Ecto.UUID.generate()}",
            "99999999999999999999.#{Ecto.UUID.generate()}"
          ] do
        assert code(sent(s.tokens, URI.encode_www_form(bad)), 400) == "invalid_request"
      end
    end
  end

  defp collect_pages(tokens, before, acc) do
    body = sent(tokens, before && URI.encode_www_form(before)) |> json_response(200)
    acc = [body["items"] | acc]

    if body["more"] do
      assert is_binary(body["next"])
      collect_pages(tokens, body["next"], acc)
    else
      assert body["next"] == nil
      Enum.reverse(acc)
    end
  end

  ## Expiry, revocation, recovery

  describe "expiry" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "an expired item is gone for every request before the sweep, then swept",
         %{s: s, r: r} do
      {_, item} = post_item(s, [r.root])
      {_, kept} = post_item(s, [r.root])
      key = storage_key(item.item_id)
      past = System.system_time(:millisecond) - 1

      Repo.update_all(from(i in MailboxItem, where: i.id == ^item.item_id),
        set: [expires_at: past]
      )

      assert code(fetch(r.tokens, item.item_id), 404) == "not_found"
      assert code(ack(r.tokens, item.item_id), 404) == "not_found"
      assert code(withdraw(s.tokens, item.item_id), 404) == "not_found"
      assert Enum.map(pending(r.tokens), & &1["item_id"]) == [kept.item_id]

      assert Enum.map(json_response(sent(s.tokens), 200)["items"], & &1["item_id"]) == [
               kept.item_id
             ]

      assert %{"mailbox_items" => 1} = Sweeper.sweep()
      refute stored?(item.item_id)
      assert stored?(kept.item_id)
      assert Storage.get(key) == {:error, :not_found}
    end

    test "the id of an expired, unswept item is free again", %{s: s, r: r} do
      {_, item} = post_item(s, [r.root])

      Repo.update_all(from(i in MailboxItem, where: i.id == ^item.item_id),
        set: [expires_at: System.system_time(:millisecond) - 1]
      )

      {conn, _} = post_item(s, [r.root], item_id: item.item_id)
      assert json_response(conn, 201)["item_id"] == item.item_id
      assert Repo.aggregate(MailboxItem, :count) == 1
      assert fetch(r.tokens, item.item_id).status == 200
    end

    test "the sweep deletes items by expires_at", %{s: s, r: r} do
      now = System.system_time(:millisecond)
      {_, short} = post_item(s, [r.root], created_at: now, expires_at: now + 60_000)
      {_, long} = post_item(s, [r.root], created_at: now, expires_at: now + 3_600_000)

      Sweeper.sweep(DateTime.add(DateTime.utc_now(), 120, :second))
      refute stored?(short.item_id)
      assert stored?(long.item_id)
    end
  end

  describe "revocation and recovery" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "a revoked recipient's deliveries go, and items left with none", %{s: s, r: r} do
      {r2, _} = enrol_desk(r, "Rae's Studio")
      {r3, _} = enrol_desk(r, "Rae's Laptop")
      {_, only_r2} = post_item(s, [r2])
      {_, shared} = post_item(s, [r2, r3])
      key = storage_key(only_r2.item_id)

      revoke!(r, r2)

      refute stored?(only_r2.item_id)
      assert Storage.get(key) == {:error, :not_found}
      assert stored?(shared.item_id)

      assert Repo.all(
               from d in MailboxDelivery, where: d.item_id == ^shared.item_id, select: d.device_id
             ) == [r3.ed_pub]
    end

    test "a revoked sender's items go", %{s: s, r: r} do
      {s2, s2_tokens} = enrol_desk(s, "Sam's Studio")
      item = TestMailbox.item(s2, s.account_id, [r.root.ed_pub])
      assert post_body(s2_tokens, item.body).status == 201
      revoke!(s, s2)
      refute stored?(item.item_id)
      assert pending(r.tokens) == []
    end

    test "recovery drops every delivery to the account and every item it sent", %{s: s, r: r} do
      {_, from_s} = post_item(s, [r.root])
      {_, to_s} = post_item(r, [s.root])
      {:ok, _} = Accounts.recover(s.account_id)
      refute stored?(from_s.item_id)
      refute stored?(to_s.item_id)
    end

    test "the sweeper catches deliveries a revocation missed", %{s: s, r: r} do
      {r2, _} = enrol_desk(r, "Rae's Studio")
      {_, item} = post_item(s, [r2])

      # As if a post had committed after the revoke's clean-up ran.
      now = DateTime.utc_now()

      Repo.update_all(from(d in ClaudetteRelay.Schemas.Device, where: d.device_id == ^r2.ed_pub),
        set: [revoked_at: now]
      )

      Sweeper.sweep()
      refute stored?(item.item_id)
    end
  end

  ## The flag

  describe "feature_disabled" do
    test "every endpoint answers 404 feature_disabled with mailbox off", %{s: s, r: r} do
      connect!(s, r)
      {_, item} = post_item(s, [r.root])

      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :mailbox, false)
      )

      new = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])

      for conn <- [
            post_body(s.tokens, new.body),
            r.tokens |> authed() |> get("/api/v1/mailbox/items"),
            fetch(r.tokens, item.item_id),
            ack(r.tokens, item.item_id),
            withdraw(s.tokens, item.item_id),
            sent(s.tokens)
          ] do
        assert code(conn, 404) == "feature_disabled"
      end

      assert stored?(item.item_id)
    end

    test "with mailbox off, a request without a token also gets feature_disabled (D88)",
         %{s: s} do
      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :mailbox, false)
      )

      id = Ecto.UUID.generate()

      for conn <- [
            build_conn()
            |> put_req_header("content-type", @type_header)
            |> post("/api/v1/mailbox/items", "x"),
            build_conn() |> get("/api/v1/mailbox/items"),
            build_conn() |> get("/api/v1/mailbox/items/#{id}"),
            build_conn() |> post("/api/v1/mailbox/items/#{id}/ack"),
            build_conn() |> delete("/api/v1/mailbox/items/#{id}"),
            build_conn() |> get("/api/v1/mailbox/sent"),
            build_conn()
            |> put_req_header("authorization", "Bearer cra_not_a_token")
            |> get("/api/v1/mailbox/sent"),
            s.tokens |> authed() |> get("/api/v1/mailbox/sent")
          ] do
        assert code(conn, 404) == "feature_disabled"
      end

      # With the mailbox on, no token is 401.
      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :mailbox, true)
      )

      assert code(build_conn() |> get("/api/v1/mailbox/sent"), 401) == "token_invalid"
    end
  end

  ## Hardening

  describe "the calling device" do
    setup %{s: s, r: r} do
      connect!(s, r)
      {_, item} = post_item(s, [r.root])
      %{item: item}
    end

    test "every route refuses a device no longer active, even with a live token",
         %{s: s, r: r, item: item} do
      # As if a recovery committed after the token was checked.
      for acc <- [s, r] do
        Repo.update_all(
          from(d in ClaudetteRelay.Schemas.Device, where: d.device_id == ^acc.root.ed_pub),
          set: [revoked_at: DateTime.utc_now()]
        )
      end

      for conn <- [
            r.tokens |> authed() |> get("/api/v1/mailbox/items"),
            fetch(r.tokens, item.item_id),
            ack(r.tokens, item.item_id),
            withdraw(s.tokens, item.item_id),
            sent(s.tokens),
            post_body(s.tokens, TestMailbox.item(s.root, s.account_id, [r.root.ed_pub]).body)
          ] do
        assert code(conn, 403) == "device_revoked"
      end
    end

    test "HEAD on a fetch is refused and not counted", %{r: r, item: item} do
      conn = r.tokens |> authed() |> head("/api/v1/mailbox/items/#{item.item_id}")
      assert conn.status == 405
      assert get_resp_header(conn, "allow") == ["GET"]
      assert Repo.one(from d in MailboxDelivery, select: d.fetch_count) == 0
    end

    test "a lost body deletes the item instead of spending fetches", %{r: r, item: item} do
      :ok = Storage.delete(storage_key(item.item_id))
      {conn, log} = ExUnit.CaptureLog.with_log(fn -> fetch(r.tokens, item.item_id) end)
      assert code(conn, 404) == "not_found"
      assert log =~ "body is missing"
      refute log =~ item.item_id
      refute stored?(item.item_id)
      assert pending(r.tokens) == []
    end
  end

  describe "post order" do
    setup %{s: s, r: r} do
      connect!(s, r)
      :ok
    end

    test "the body length is checked before the content type", %{s: s} do
      conn =
        s.tokens
        |> authed()
        |> put_req_header("content-type", "text/plain")
        |> put_req_header("content-length", Integer.to_string(Mailbox.max_upload_bytes() + 1))
        |> post("/api/v1/mailbox/items", "x")

      assert code(conn, 413) == "item_too_large"
    end

    test "an identical re-post is answered before the time and addressing checks",
         %{s: s, r: r} do
      item = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
      first = post_body(s.tokens, item.body) |> json_response(201)

      # Later than the clock skew, and the recipient is no longer addressable.
      Repo.delete_all(RecentConnect)
      ctx = %{account_id: s.account_id, account_bin: s.account_bin, device_id: s.root.ed_pub}
      later = System.system_time(:millisecond) + 600_000

      assert Mailbox.post(ctx, item.body, later) ==
               {:ok, %{item_id: first["item_id"], expires_at: first["expires_at"], recipients: 1}}

      # A new item still meets both checks.
      other = TestMailbox.item(s.root, s.account_id, [r.root.ed_pub])
      assert code(post_body(s.tokens, other.body), 403) == "not_reachable"
    end
  end

  describe "body storage" do
    alias ClaudetteRelay.Mailbox.DiskStorage

    test "bodies are 0600 in 0700 fan-out directories; the root's mode is left alone" do
      key = Ecto.UUID.generate()
      :ok = Storage.put(key, "body")
      path = Path.join([DiskStorage.dir(), String.slice(key, -2, 2), key])
      assert Bitwise.band(File.stat!(path).mode, 0o777) == 0o600
      assert Bitwise.band(File.stat!(Path.dirname(path)).mode, 0o777) == 0o700
      :ok = Storage.delete(key)
    end

    test "the sweeper deletes old bodies with no item and old partial writes", %{s: s, r: r} do
      connect!(s, r)
      {_, item} = post_item(s, [r.root])
      kept = storage_key(item.item_id)

      orphan_old = Ecto.UUID.generate()
      orphan_new = Ecto.UUID.generate()
      :ok = Storage.put(orphan_old, "x")
      :ok = Storage.put(orphan_new, "x")
      partial = Path.join([DiskStorage.dir(), "zz", Ecto.UUID.generate() <> ".tmp"])
      File.mkdir_p!(Path.dirname(partial))
      File.write!(partial, "x")

      two_hours_ago = System.os_time(:second) - 7_200

      for key <- [kept, orphan_old] do
        File.touch!(Path.join([DiskStorage.dir(), String.slice(key, -2, 2), key]), two_hours_ago)
      end

      File.touch!(partial, two_hours_ago)

      Sweeper.sweep()

      assert {:ok, _} = Storage.get(kept)
      assert Storage.get(orphan_old) == {:error, :not_found}
      assert {:ok, _} = Storage.get(orphan_new)
      refute File.exists?(partial)
      :ok = Storage.delete(orphan_new)
    end

    test "the boot check warns on a group- or world-writable root and does not chmod it" do
      root = Path.join(System.tmp_dir!(), "mailbox-open-#{System.unique_integer([:positive])}")
      File.mkdir_p!(root)
      File.chmod!(root, 0o777)
      on_exit(fn -> File.rm_rf(root) end)
      put_env(:mailbox_dir, root)

      {result, log} = ExUnit.CaptureLog.with_log(fn -> Mailbox.check_storage!() end)
      assert result == :ok
      assert log =~ "group- or world-writable"
      assert Bitwise.band(File.stat!(root).mode, 0o777) == 0o777
    end

    test "the sweeper skips body pruning with the mailbox off and no directory set" do
      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :mailbox, false)
      )

      put_env(:mailbox_dir, nil)
      assert %{"mailbox_items" => 0} = Sweeper.sweep()
      assert Mailbox.prune_bodies(0) == 0

      # A configured directory that does not exist yet is skipped too.
      put_env(
        :mailbox_dir,
        Path.join(System.tmp_dir!(), "mailbox-absent-#{System.unique_integer([:positive])}")
      )

      assert Mailbox.prune_bodies(0) == 0
    end

    test "the boot check refuses an unusable directory and passes a usable one" do
      assert Mailbox.check_storage!() == :ok

      file =
        Path.join(System.tmp_dir!(), "mailbox-not-a-dir-#{System.unique_integer([:positive])}")

      File.write!(file, "")
      on_exit(fn -> File.rm(file) end)
      put_env(:mailbox_dir, file)

      assert_raise RuntimeError, ~r/mailbox storage is not usable/, fn ->
        Mailbox.check_storage!()
      end

      # With the mailbox off nothing is checked.
      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :mailbox, false)
      )

      assert Mailbox.check_storage!() == :ok
    end
  end

  ## Log reads (6.6, phase 3)

  describe "log reads" do
    test "a recipient may read the sender's log while it has a pending delivery; the sender gets nothing from posting",
         %{s: s, r: r} do
      connect!(s, r)
      {_, item} = post_item(s, [r.root])
      {_, r2_tokens} = enrol_desk(r, "Rae's Studio")
      r2 = Fixtures.token_row(r2_tokens).device_id

      # Addressability ends: the connect is now older than 24 hours.
      Repo.update_all(RecentConnect,
        set: [
          offered_at: DateTime.add(DateTime.utc_now(), -90_000, :second),
          accepted_at: DateTime.add(DateTime.utc_now(), -90_000, :second)
        ]
      )

      refute Mailbox.may_address_account?(s.account_id, r.account_id)

      # The recipient device reads the sender's log through its delivery.
      assert Devices.can_read_log?(r.account_id, r.root.ed_pub, s.account_id)
      # Another device of the recipient account has no delivery.
      refute Devices.can_read_log?(r.account_id, r2, s.account_id)
      # Posting gave the sender nothing on the recipient's log.
      refute Devices.can_read_log?(s.account_id, s.root.ed_pub, r.account_id)

      assert ack(r.tokens, item.item_id).status == 200
      refute Devices.can_read_log?(r.account_id, r.root.ed_pub, s.account_id)
    end

    test "an addressable account's log, for every device of either account", %{s: s, r: r} do
      {s2, _} = enrol_desk(s, "Sam's Studio")
      {r2, _} = enrol_desk(r, "Rae's Studio")
      refute Devices.can_read_log?(s.account_id, s2.ed_pub, r.account_id)

      # One accepted connect between the roots.
      connect!(s, r)

      for {reader_account, reader, account} <- [
            {s.account_id, s2.ed_pub, r.account_id},
            {r.account_id, r2.ed_pub, s.account_id},
            {s.account_id, s.root.ed_pub, r.account_id},
            {r.account_id, r.root.ed_pub, s.account_id}
          ] do
        assert Devices.can_read_log?(reader_account, reader, account)
      end
    end

    test "with the mailbox off, the phase 3 rules grant nothing", %{s: s, r: r} do
      {s2, _} = enrol_desk(s, "Sam's Studio")
      connect!(s, r)
      {_, _} = post_item(s, [r.root])

      Repo.update_all(RecentConnect,
        set: [offered_at: DateTime.add(DateTime.utc_now(), -90_000, :second), accepted_at: nil]
      )

      put_env(
        :features,
        Map.put(Application.fetch_env!(:claudette_relay, :features), :mailbox, false)
      )

      refute Devices.can_read_log?(r.account_id, r.root.ed_pub, s.account_id)

      connect!(s, r)
      # The existing per-device rules still hold: s's root had a request accepted.
      assert Devices.can_read_log?(s.account_id, s.root.ed_pub, r.account_id)
      refute Devices.can_read_log?(s.account_id, s2.ed_pub, r.account_id)
    end

    test "over the channel, a sender's other device reads an addressable account's log",
         %{s: s, r: r} do
      {s2, s2_tokens} = enrol_desk(s, "Sam's Studio")
      connect!(s, r)
      ch = ClaudetteRelay.ChannelHelpers.join_device(s2, s2_tokens)
      ref = push(ch, "device_log_get", %{"account_id" => r.account_id})
      assert_reply ref, :ok, %{entries: [_]}, @timeout
    end
  end
end
