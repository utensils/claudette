defmodule ClaudetteRelay.SweeperTest do
  @moduledoc "Deleting expired rows without changing what any lookup returns."
  use ClaudetteRelay.RelayCase

  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{Enrolments, Nonces, Oidc, Repo, Sweeper, Tokens}

  alias ClaudetteRelay.Schemas.{
    EnrolTicket,
    Enrolment,
    LoginRequest,
    Nonce,
    RecentConnect,
    Token
  }

  @day 86_400

  setup do
    features_on()
    ctx = Fixtures.account_with_root()
    token = Fixtures.token_row(ctx.tokens)
    _ = Nonces.issue_socket(ctx.account_id, ctx.root.ed_pub, token.id)
    {:ok, _} = Oidc.start("Laptop")
    {:ok, _} = Enrolments.create_ticket(ctx.account_id, ctx.root.ed_pub, "device")
    insert_enrolment(ctx.account_id)
    Map.put(ctx, :token, token)
  end

  test "rows still live survive a sweep" do
    counts = Sweeper.sweep()
    assert Enum.all?(counts, fn {_table, n} -> n == 0 end)

    for schema <- [Nonce, LoginRequest, EnrolTicket, Enrolment, Token],
        do: assert(Repo.aggregate(schema, :count) > 0, inspect(schema))
  end

  test "expired nonces, logins and enrolments go at expiry; tickets a day later" do
    soon = DateTime.add(DateTime.utc_now(), 3_600, :second)
    counts = Sweeper.sweep(soon)

    for table <- ~w(nonces login_requests enrolments), do: assert(counts[table] >= 1, table)

    for schema <- [Nonce, LoginRequest, Enrolment],
        do: assert(Repo.aggregate(schema, :count) == 0, inspect(schema))

    assert Repo.aggregate(EnrolTicket, :count) == 1
    Sweeper.sweep(DateTime.add(DateTime.utc_now(), 2 * @day, :second))
    assert Repo.aggregate(EnrolTicket, :count) == 0
  end

  test "tokens stay one refresh lifetime past their expiry", ctx do
    {:ok, _} = Tokens.refresh(ctx.tokens.refresh_token)
    used = from t in Token, where: t.kind == "refresh" and not is_nil(t.used_at)
    ttl = Application.fetch_env!(:claudette_relay, :timeouts)[:refresh_ttl_s]

    Sweeper.sweep(DateTime.add(DateTime.utc_now(), ttl + 60, :second))
    assert Repo.aggregate(used, :count) == 1
    assert Repo.aggregate(from(t in Token, where: t.kind == "access"), :count) == 2

    Sweeper.sweep(DateTime.add(DateTime.utc_now(), 2 * ttl + 60, :second))
    assert Repo.aggregate(Token, :count) == 0
  end

  test "the sweeper process deletes on its interval" do
    Repo.update_all(Nonce, set: [expires_at: DateTime.add(DateTime.utc_now(), -1)])
    start_supervised!({Sweeper, 20})
    wait_until(fn -> Repo.aggregate(Nonce, :count) == 0 end)
  end

  test "recent connects go once both offer and acceptance leave the window", ctx do
    now = DateTime.utc_now()
    old = DateTime.add(now, -2 * @day, :second)
    insert_connect(ctx, old, nil)
    insert_connect(ctx, old, old)
    kept_accepted = insert_connect(ctx, old, now)
    kept_offered = insert_connect(ctx, now, nil)

    assert %{"recent_connects" => 2} = Sweeper.sweep(now)

    assert Repo.all(from r in RecentConnect, select: r.id) |> Enum.sort() ==
             Enum.sort([kept_accepted, kept_offered])
  end

  defp wait_until(fun, tries \\ 100) do
    cond do
      fun.() -> :ok
      tries == 0 -> flunk("condition never held")
      true -> Process.sleep(10) && wait_until(fun, tries - 1)
    end
  end

  defp insert_connect(ctx, offered_at, accepted_at) do
    id = Encoding.new_id()

    Repo.insert!(%RecentConnect{
      id: id,
      request_id: Encoding.new_id(),
      guest_account_id: ctx.account_id,
      guest_device_id: ctx.root.ed_pub,
      host_account_id: ctx.account_id,
      host_device_id: ctx.root.ed_pub,
      offered_at: offered_at,
      accepted_at: accepted_at
    })

    id
  end

  defp insert_enrolment(account_id) do
    now = DateTime.utc_now()

    Repo.insert!(%Enrolment{
      id: Encoding.new_id(),
      account_id: account_id,
      via: "ticket",
      device_id: :crypto.strong_rand_bytes(32),
      x25519_pub: :crypto.strong_rand_bytes(32),
      binding_sig: :crypto.strong_rand_bytes(64),
      device_kind: 1,
      name: "Phone",
      request: "r",
      signature: "s",
      poll_secret_hash: :crypto.strong_rand_bytes(32),
      status: "pending",
      expires_at: DateTime.add(now, 600, :second),
      inserted_at: now,
      updated_at: now
    })
  end
end
