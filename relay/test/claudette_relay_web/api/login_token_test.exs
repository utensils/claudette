defmodule ClaudetteRelayWeb.API.LoginTokenTest do
  @moduledoc "Invite sign-in, recovery, tokens and device-signed token operations (PROTOCOL.md 5.1, 5.2, 5.4)."
  use ClaudetteRelay.RelayCase

  @timeout 5_000

  alias ClaudetteRelay.{Accounts, Config, Devices, Nonces, Tokens}
  alias Phoenix.Socket.Broadcast

  setup do
    features_on()
    :ok
  end

  defp post_json(path, body, token \\ nil) do
    conn = build_conn() |> put_req_header("content-type", "application/json")
    conn = if token, do: put_req_header(conn, "authorization", "Bearer " <> token), else: conn
    post(conn, path, Jason.encode!(body))
  end

  describe "invite codes" do
    test "a code creates a new account with pre-enrolment tokens, once" do
      {:ok, code} = Accounts.create_invite()
      assert code =~ ~r/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/

      body =
        post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
        |> json_response(200)

      assert %{"account" => %{"created" => true, "display_name" => "Sean"}, "tokens" => tokens} =
               body

      assert tokens["device_id"] == nil
      assert "cra_" <> _ = tokens["access_token"]
      assert byte_size(tokens["access_token"]) == 47
      assert "crr_" <> _ = tokens["refresh_token"]
      assert tokens["access_expires_in"] == 3600
      assert tokens["refresh_expires_in"] == 5_184_000

      again = post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
      assert %{"error" => %{"code" => "invalid_invite"}} = json_response(again, 400)
    end

    test "typed codes are normalised: lower case, spaces, O and I/L" do
      {:ok, code} = Accounts.create_invite()
      typed = code |> String.downcase() |> String.replace("-", " ")
      typed = String.replace(typed, "0", "o") |> String.replace("1", "l")

      assert post_json("/api/v1/login/invite", %{code: typed, display_name: "Sean"})
             |> json_response(200)
    end

    test "an expired code is invite_expired" do
      {:ok, code} = Accounts.create_invite()

      ClaudetteRelay.Repo.update_all(ClaudetteRelay.Schemas.Invite,
        set: [expires_at: DateTime.add(DateTime.utc_now(), -1)]
      )

      assert %{"error" => %{"code" => "invite_expired"}} =
               post_json("/api/v1/login/invite", %{code: code, display_name: "x"})
               |> json_response(410)
    end

    test "an invalid display name is refused before the code is used up" do
      {:ok, code} = Accounts.create_invite()
      bad = post_json("/api/v1/login/invite", %{code: code, display_name: ""})
      assert %{"error" => %{"code" => "invalid_request"}} = json_response(bad, 400)
      good = post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
      assert %{"account" => %{"created" => true}} = json_response(good, 200)
    end

    test "failed codes block the IP after the limit" do
      put_keyword(:rate_limits, failed_codes_ip: {2, 3600})
      bad = %{code: "AAAA-AAAA-AAAA-AAAA", display_name: "x"}
      for _ <- 1..3, do: post_json("/api/v1/login/invite", bad)
      {:ok, code} = Accounts.create_invite()
      conn = post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})

      assert %{"error" => %{"code" => "rate_limited", "retry_after" => _}} =
               json_response(conn, 429)

      assert get_resp_header(conn, "retry-after") != []
    end

    test "login endpoints are limited per IP" do
      put_keyword(:rate_limits, login_ip_minute: {1, 60})
      post_json("/api/v1/login/invite", %{code: "x", display_name: "x"})

      assert json_response(
               post_json("/api/v1/login/invite", %{code: "x", display_name: "x"}),
               429
             )
    end

    test "X-Forwarded-For counts only from a trusted proxy" do
      put_keyword(:rate_limits, login_ip_minute: {1, 60})

      from = fn forwarded ->
        build_conn()
        |> put_req_header("content-type", "application/json")
        |> put_req_header("x-forwarded-for", forwarded)
        |> post("/api/v1/login/invite", Jason.encode!(%{code: "x", display_name: "x"}))
      end

      # Untrusted peer: a fresh header per request does not dodge the limit.
      from.("203.0.113.1")
      assert from.("203.0.113.2").status == 429

      # The test peer (127.0.0.1) as a trusted proxy: each client is counted.
      ClaudetteRelay.RateLimit.reset()
      put_env(:trusted_proxies, [{127, 0, 0, 1}])
      assert from.("203.0.113.3").status != 429
      assert from.("203.0.113.4").status != 429
      assert from.("203.0.113.4").status == 429
    end

    test "IPv6 clients are limited per /64" do
      put_keyword(:rate_limits, login_ip_minute: {1, 60})

      from = fn ip ->
        %{build_conn() | remote_ip: ip}
        |> put_req_header("content-type", "application/json")
        |> post("/api/v1/login/invite", Jason.encode!(%{code: "x", display_name: "x"}))
      end

      from.({0x2001, 0xDB8, 0, 0, 0, 0, 0, 1})
      assert from.({0x2001, 0xDB8, 0, 0, 0xFFFF, 1, 2, 3}).status == 429
      assert from.({0x2001, 0xDB8, 0, 1, 0, 0, 0, 1}).status != 429
    end

    test "refresh is limited per IP" do
      put_keyword(:rate_limits, refresh_ip: {1, 60})
      post_json("/api/v1/tokens/refresh", %{refresh_token: "crr_x"})
      conn = post_json("/api/v1/tokens/refresh", %{refresh_token: "crr_x"})
      assert %{"error" => %{"code" => "rate_limited"}} = json_response(conn, 429)
    end

    test "the invite_codes feature switch turns the endpoint off" do
      put_env(:features, %{
        Map.new(ClaudetteRelay.Capabilities.features(), &{&1, true})
        | invite_codes: false
      })

      assert %{"error" => %{"code" => "feature_disabled"}} =
               post_json("/api/v1/login/invite", %{code: "x"}) |> json_response(404)
    end
  end

  describe "recovery codes" do
    test "start a new log: old devices and tokens are revoked, old log not served" do
      ctx = Fixtures.account_with_root()
      phone = TestDevice.new()
      phone_tokens = Fixtures.enrol(ctx.account_id, ctx.root, phone)
      @endpoint.subscribe("device:" <> phone.device_id)

      {:ok, code} = Accounts.create_invite(recover: ctx.account_id)
      body = post_json("/api/v1/login/invite", %{code: code}) |> json_response(200)

      assert body["account"] == %{
               "account_id" => ctx.account_id,
               "display_name" => "Sean",
               "created" => false
             }

      assert Devices.head(ctx.account_id) == nil
      assert Devices.active_device(ctx.root.ed_pub) == nil
      assert {:error, :token_revoked} = Tokens.authenticate_access(phone_tokens.access_token)
      assert {:error, :token_revoked} = Tokens.authenticate_access(ctx.tokens.access_token)
      assert_receive %Broadcast{event: "device_revoked"}, @timeout

      # The new pre-enrolment pair posts a new root.
      new_root = TestDevice.new("New root")

      {entry, _} =
        TestDevice.entry(new_root, TestDevice.add_record(new_root, new_root, ctx.account_bin, 0))

      assert %{"head" => %{"seq" => 0}} =
               post_json("/api/v1/devices/root", %{entry: entry}, body["tokens"]["access_token"])
               |> json_response(200)
    end
  end

  describe "refresh" do
    setup do
      Fixtures.account_with_root()
    end

    test "rotates the pair; the new pair works", ctx do
      body =
        post_json("/api/v1/tokens/refresh", %{refresh_token: ctx.tokens.refresh_token})
        |> json_response(200)

      assert body["device_id"] == ctx.root.device_id
      assert {:ok, _} = Tokens.authenticate_access(body["access_token"])
    end

    test "a device revoked since issue gets no new pair, even before its tokens are revoked",
         ctx do
      # The device row is revoked, as an append commits it, but the token
      # revocation that follows has not run yet.
      ClaudetteRelay.Repo.update_all(ClaudetteRelay.Schemas.Device,
        set: [revoked_at: DateTime.utc_now()]
      )

      conn = post_json("/api/v1/tokens/refresh", %{refresh_token: ctx.tokens.refresh_token})
      assert %{"error" => %{"code" => "token_revoked"}} = json_response(conn, 401)
    end

    test "reuse revokes the whole family and closes its sockets", ctx do
      family = token_row(ctx.tokens).family_id
      @endpoint.subscribe("socket_family:" <> family)

      first =
        post_json("/api/v1/tokens/refresh", %{refresh_token: ctx.tokens.refresh_token})
        |> json_response(200)

      reuse = post_json("/api/v1/tokens/refresh", %{refresh_token: ctx.tokens.refresh_token})
      assert %{"error" => %{"code" => "refresh_reused"}} = json_response(reuse, 401)

      # Every descendant of that sign-in is gone, the new pair included.
      assert {:error, :token_revoked} = Tokens.authenticate_access(first["access_token"])

      assert %{"error" => %{"code" => "token_revoked"}} =
               post_json("/api/v1/tokens/refresh", %{refresh_token: first["refresh_token"]})
               |> json_response(401)

      assert_receive %Broadcast{event: "token_revoked"}, @timeout
    end

    test "unknown and expired refresh tokens", ctx do
      assert %{"error" => %{"code" => "token_invalid"}} =
               post_json("/api/v1/tokens/refresh", %{refresh_token: "crr_nope"})
               |> json_response(401)

      ClaudetteRelay.Repo.update_all(ClaudetteRelay.Schemas.Token,
        set: [expires_at: DateTime.add(DateTime.utc_now(), -1)]
      )

      # The sweeper keeps expired tokens, so the code stays exact.
      ClaudetteRelay.Sweeper.sweep()

      assert %{"error" => %{"code" => "token_expired"}} =
               post_json("/api/v1/tokens/refresh", %{refresh_token: ctx.tokens.refresh_token})
               |> json_response(401)

      assert {:error, :token_expired} =
               ClaudetteRelay.Tokens.authenticate_access(ctx.tokens.access_token)
    end
  end

  describe "revoke" do
    setup do
      Fixtures.account_with_root()
    end

    test "this_device needs only the access token and revokes that device only", ctx do
      phone = TestDevice.new()
      phone_tokens = Fixtures.enrol(ctx.account_id, ctx.root, phone)

      assert %{"revoked" => 2} =
               post_json(
                 "/api/v1/tokens/revoke",
                 %{scope: "this_device"},
                 ctx.tokens.access_token
               )
               |> json_response(200)

      assert {:ok, _} = Tokens.authenticate_access(phone_tokens.access_token)
    end

    test "all_devices needs a device signature over token_op 2", ctx do
      phone = TestDevice.new()
      phone_tokens = Fixtures.enrol(ctx.account_id, ctx.root, phone)

      # A stolen access token alone cannot log every device out.
      no_sig =
        post_json("/api/v1/tokens/revoke", %{scope: "all_devices"}, ctx.tokens.access_token)

      assert %{"error" => %{"code" => "nonce_invalid"}} = json_response(no_sig, 403)

      nonce = Nonces.issue_token_op(ctx.account_id, ctx.root.ed_pub)

      wrong =
        TestDevice.sign(
          ctx.root,
          Layouts.token_op(1, Config.origin(), nonce, ctx.account_bin, ctx.root.ed_pub)
        )

      conn =
        post_json(
          "/api/v1/tokens/revoke",
          %{scope: "all_devices", nonce: Encoding.b64(nonce), signature: Encoding.b64(wrong)},
          ctx.tokens.access_token
        )

      assert %{"error" => %{"code" => "signature_invalid"}} = json_response(conn, 403)

      nonce = Nonces.issue_token_op(ctx.account_id, ctx.root.ed_pub)

      sig =
        TestDevice.sign(
          ctx.root,
          Layouts.token_op(2, Config.origin(), nonce, ctx.account_bin, ctx.root.ed_pub)
        )

      conn =
        post_json(
          "/api/v1/tokens/revoke",
          %{scope: "all_devices", nonce: Encoding.b64(nonce), signature: Encoding.b64(sig)},
          ctx.tokens.access_token
        )

      assert %{"revoked" => n} = json_response(conn, 200)
      assert n >= 4
      assert {:error, :token_revoked} = Tokens.authenticate_access(phone_tokens.access_token)
    end
  end

  describe "device-signed tokens (5.4)" do
    setup do
      Fixtures.account_with_root()
    end

    defp nonce_for(ctx, dev) do
      post_json("/api/v1/tokens/nonce", %{account_id: ctx.account_id, device_id: dev.device_id})
      |> json_response(200)
      |> Map.fetch!("nonce")
    end

    defp device_call(ctx, dev, nonce, signer) do
      {:ok, raw} = Encoding.decode_b64(nonce, 32)

      sig =
        TestDevice.sign(
          signer,
          Layouts.token_op(1, Config.origin(), raw, ctx.account_bin, dev.ed_pub)
        )

      post_json("/api/v1/tokens/device", %{
        account_id: ctx.account_id,
        device_id: dev.device_id,
        nonce: nonce,
        signature: Encoding.b64(sig)
      })
    end

    test "an active device gets a new family and the old families are revoked", ctx do
      body = device_call(ctx, ctx.root, nonce_for(ctx, ctx.root), ctx.root) |> json_response(200)
      assert body["device_id"] == ctx.root.device_id
      assert {:error, :token_revoked} = Tokens.authenticate_access(ctx.tokens.access_token)
      assert {:ok, _} = Tokens.authenticate_access(body["access_token"])
    end

    test "a nonce is single use", ctx do
      nonce = nonce_for(ctx, ctx.root)
      assert json_response(device_call(ctx, ctx.root, nonce, ctx.root), 200)

      assert %{"error" => %{"code" => "nonce_invalid"}} =
               json_response(device_call(ctx, ctx.root, nonce, ctx.root), 403)
    end

    test "a nonce is bound to the device it was issued for", ctx do
      other = TestDevice.new("Other")
      Fixtures.enrol(ctx.account_id, ctx.root, other)
      # A nonce issued for the root, signed correctly by another active device.
      conn = device_call(ctx, other, nonce_for(ctx, ctx.root), other)
      assert %{"error" => %{"code" => "nonce_invalid"}} = json_response(conn, 403)
    end

    test "a signature by another key is refused", ctx do
      conn = device_call(ctx, ctx.root, nonce_for(ctx, ctx.root), TestDevice.new())
      assert %{"error" => %{"code" => "signature_invalid"}} = json_response(conn, 403)
    end

    test "an unknown device still gets a nonce, then device_revoked", ctx do
      stranger = TestDevice.new()
      nonce = nonce_for(ctx, stranger)

      assert %{"error" => %{"code" => "device_revoked"}} =
               json_response(device_call(ctx, stranger, nonce, stranger), 403)
    end

    test "at most four nonces are outstanding; the oldest is evicted", ctx do
      [first | _] = for _ <- 1..5, do: nonce_for(ctx, ctx.root)

      assert %{"error" => %{"code" => "nonce_invalid"}} =
               json_response(device_call(ctx, ctx.root, first, ctx.root), 403)
    end

    test "the per-device limit counts only verified calls", ctx do
      put_keyword(:rate_limits, token_device_device: {1, 3600})

      # Bad signatures by an attacker who knows the public device id.
      for _ <- 1..3 do
        assert json_response(
                 device_call(ctx, ctx.root, nonce_for(ctx, ctx.root), TestDevice.new()),
                 403
               )
      end

      assert json_response(device_call(ctx, ctx.root, nonce_for(ctx, ctx.root), ctx.root), 200)
      assert json_response(device_call(ctx, ctx.root, nonce_for(ctx, ctx.root), ctx.root), 429)
    end
  end

  describe "account and errors" do
    test "GET /api/v1/account with a pre-enrolment token" do
      {:ok, code} = Accounts.create_invite()

      %{"tokens" => tokens, "account" => account} =
        post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
        |> json_response(200)

      body =
        build_conn()
        |> put_req_header("authorization", "Bearer " <> tokens["access_token"])
        |> get("/api/v1/account")
        |> json_response(200)

      assert body == %{
               "account_id" => account["account_id"],
               "display_name" => "Sean",
               "device_id" => nil,
               "head" => nil,
               "oidc_linked" => false
             }
    end

    test "a pre-enrolment token cannot get a socket nonce" do
      ctx = Fixtures.account_with_root()
      pre = Tokens.issue_pair(ctx.account_id, nil)

      assert %{"error" => %{"code" => "pre_enrolment_only"}} =
               post_json("/api/v1/socket/nonce", %{}, pre.access_token) |> json_response(403)

      assert %{"nonce" => _, "expires_in" => 60} =
               post_json("/api/v1/socket/nonce", %{}, ctx.tokens.access_token)
               |> json_response(200)
    end

    test "missing bearer token is 401 token_invalid" do
      assert %{"error" => %{"code" => "token_invalid"}} =
               build_conn() |> get("/api/v1/account") |> json_response(401)
    end

    test "an unknown version is unsupported_version" do
      assert %{"error" => %{"code" => "unsupported_version"}} =
               build_conn() |> get("/api/v2/account") |> json_response(404)

      assert %{"error" => %{"code" => "not_found"}} =
               build_conn() |> get("/api/v1/nope") |> json_response(404)
    end
  end
end
