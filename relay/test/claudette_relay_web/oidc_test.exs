defmodule ClaudetteRelayWeb.OidcTest do
  @moduledoc """
  OIDC sign-in (PROTOCOL.md 5.3) against a mock provider running inside the
  suite (`ClaudetteRelay.MockIdp`). One test per ID-token check.
  """
  use ClaudetteRelay.RelayCase

  alias ClaudetteRelay.{MockIdp, Oidc, Repo}
  alias ClaudetteRelay.Schemas.{Account, LoginRequest}

  @cookie "claudette_oidc_state"

  setup do
    features_on()
    idp = MockIdp.start()
    put_env(:oidc, MockIdp.relay_config(idp))
    start_supervised!(Oidc.worker_spec(idp.issuer, MockIdp.relay_config(idp)))
    %{idp: idp}
  end

  defp start_login(name \\ "Ada's MacBook") do
    conn = post(build_conn(), "/api/v1/login/oidc", %{device_name: name})
    json_response(conn, 200)
  end

  # Opens the one-time link; returns the IdP redirect and the state cookie.
  defp open_link(login) do
    conn = get(build_conn(), "/login/oidc/" <> login["login_id"])
    assert conn.status == 302
    [location] = get_resp_header(conn, "location")
    %{location: location, cookie: conn.resp_cookies[@cookie]}
  end

  defp callback(callback_params, cookie_value) do
    build_conn()
    |> put_req_cookie(@cookie, cookie_value)
    |> get("/login/oidc/callback", callback_params)
  end

  defp csrf_of(html) do
    [_, token] = Regex.run(~r/name="csrf_token" value="([^"]+)"/, html)
    token
  end

  defp decide(login, action, csrf, cookie_value) do
    build_conn()
    |> put_req_cookie(@cookie, cookie_value)
    |> post("/login/oidc/#{login["login_id"]}/#{action}", %{csrf_token: csrf})
  end

  defp poll(login) do
    post(build_conn(), "/api/v1/login/poll", %{
      login_id: login["login_id"],
      poll_secret: login["poll_secret"]
    })
  end

  # Runs the browser half up to the confirmation page.
  defp to_confirmation(ctx, claims \\ %{}, opts \\ []) do
    login = start_login()
    %{location: location, cookie: cookie} = open_link(login)
    %{callback: cb} = MockIdp.authorize(ctx.idp, location, claims, opts)
    conn = callback(cb, cookie.value)
    %{login: login, conn: conn, cookie: cookie.value}
  end

  test "the capability document advertises OIDC with its display name" do
    doc = json_response(get(build_conn(), "/.well-known/claudette-relay"), 200)
    assert doc["features"]["oidc"] == true
    assert doc["oidc"] == %{"display_name" => "Test SSO"}
  end

  test "start returns the login handle, a user code and the poll interval" do
    login = start_login()
    assert {:ok, _} = Ecto.UUID.cast(login["login_id"])
    assert {:ok, _} = Encoding.decode_b64(login["poll_secret"], 32)
    assert login["browser_url"] == "https://relay.example.com/login/oidc/" <> login["login_id"]
    assert login["user_code"] =~ ~r/^\d{3}-\d{3}$/
    assert login["expires_in"] == 600
    assert is_integer(login["interval"])
  end

  test "an invalid device name is refused" do
    conn = post(build_conn(), "/api/v1/login/oidc", %{device_name: ""})
    assert json_response(conn, 400)["error"]["code"] == "invalid_request"
  end

  test "the redirect uses PKCE S256, a nonce, a state, and the registered callback", ctx do
    login = start_login()
    %{location: location, cookie: cookie} = open_link(login)
    assert String.starts_with?(location, ctx.idp.issuer <> "/authorize?")
    params = URI.decode_query(URI.parse(location).query)

    assert params["code_challenge_method"] == "S256"
    assert byte_size(params["code_challenge"]) == 43
    assert byte_size(params["nonce"]) >= 43
    assert params["state"] == cookie.value
    assert params["client_id"] == ctx.idp.client_id
    assert params["redirect_uri"] == "https://relay.example.com/login/oidc/callback"
    assert params["response_type"] == "code"
    assert "openid" in String.split(params["scope"])

    assert cookie.http_only and cookie.secure and cookie.same_site == "Lax"
    assert cookie.path == "/login/oidc"
  end

  test "the one-time link works once: a second load is 410", ctx do
    login = start_login()
    _ = open_link(login)
    conn = get(build_conn(), "/login/oidc/" <> login["login_id"])
    assert conn.status == 410
    assert MockIdp.token_requests(ctx.idp) == 0
  end

  test "approve: the app gets complete with pre-enrolment tokens exactly once", ctx do
    %{login: login, conn: conn, cookie: cookie} = to_confirmation(ctx)
    html = html_response(conn, 200)
    assert html =~ login["user_code"]
    assert get_resp_header(conn, "x-frame-options") == ["DENY"]
    assert [csp] = get_resp_header(conn, "content-security-policy")
    assert csp =~ "frame-ancestors 'none'"

    assert json_response(poll(login), 200) == %{"status" => "pending"}

    assert html_response(decide(login, "approve", csrf_of(html), cookie), 200) =~ "signed in"

    body = json_response(poll(login), 200)
    assert body["status"] == "complete"
    assert body["account"]["created"] == true
    assert body["account"]["display_name"] == "Ada Lovelace"
    assert String.starts_with?(body["tokens"]["access_token"], "cra_")
    assert String.starts_with?(body["tokens"]["refresh_token"], "crr_")

    {:ok, %{device_id: nil}} =
      ClaudetteRelay.Tokens.authenticate_access(body["tokens"]["access_token"])

    assert json_response(poll(login), 410)["error"]["code"] == "login_expired"
    assert MockIdp.token_requests(ctx.idp) == 1
  end

  test "a second sign-in with the same (iss, sub) finds the same account", ctx do
    first = to_confirmation(ctx)
    decide(first.login, "approve", csrf_of(first.conn.resp_body), first.cookie)
    a = json_response(poll(first.login), 200)

    second = to_confirmation(ctx)
    decide(second.login, "approve", csrf_of(second.conn.resp_body), second.cookie)
    b = json_response(poll(second.login), 200)

    assert a["account"]["account_id"] == b["account"]["account_id"]
    assert b["account"]["created"] == false
    assert Repo.aggregate(Account, :count) == 1
  end

  test "cancel: the app gets denied", ctx do
    %{login: login, conn: conn, cookie: cookie} = to_confirmation(ctx)

    assert html_response(decide(login, "cancel", csrf_of(conn.resp_body), cookie), 200) =~
             "cancelled"

    assert json_response(poll(login), 200) == %{"status" => "denied"}
    assert Repo.aggregate(Account, :count) == 0
  end

  test "approve needs the page's CSRF token", ctx do
    %{login: login, cookie: cookie} = to_confirmation(ctx)

    assert decide(login, "approve", Encoding.b64(:crypto.strong_rand_bytes(32)), cookie).status ==
             400

    assert decide(login, "approve", nil, cookie).status == 400
    assert json_response(poll(login), 200) == %{"status" => "pending"}
  end

  test "approve needs the state cookie of the browser that started the login", ctx do
    %{login: login, conn: conn} = to_confirmation(ctx)
    other = Encoding.b64(:crypto.strong_rand_bytes(32))
    assert decide(login, "approve", csrf_of(conn.resp_body), other).status == 400
    assert json_response(poll(login), 200) == %{"status" => "pending"}
  end

  test "the callback needs the state cookie to match", ctx do
    login = start_login()
    %{location: location} = open_link(login)
    %{callback: cb} = MockIdp.authorize(ctx.idp, location)
    assert callback(cb, Encoding.b64(:crypto.strong_rand_bytes(32))).status == 400
    assert MockIdp.token_requests(ctx.idp) == 0
  end

  test "the callback is used once, whatever the outcome", ctx do
    login = start_login()
    %{location: location, cookie: cookie} = open_link(login)
    %{callback: cb} = MockIdp.authorize(ctx.idp, location)
    assert callback(cb, cookie.value).status == 200
    assert callback(cb, cookie.value).status == 400
    assert MockIdp.token_requests(ctx.idp) == 1
  end

  test "an IdP error response denies the login", ctx do
    login = start_login()
    %{location: location, cookie: cookie} = open_link(login)
    %{params: params} = MockIdp.authorize(ctx.idp, location)
    conn = callback(%{"error" => "access_denied", "state" => params["state"]}, cookie.value)
    assert conn.status == 400
    assert json_response(poll(login), 200) == %{"status" => "denied"}
  end

  # One test per ID-token check: each must deny the login. Each case is a
  # function of the provider, returning {claims, sign options}.
  for {name, make} <- [
        {"a wrong issuer", quote(do: fn _ -> {%{"iss" => "https://evil.example.com"}, []} end)},
        {"a wrong audience", quote(do: fn _ -> {%{"aud" => "someone-else"}, []} end)},
        {"a foreign azp",
         quote(do: fn idp -> {%{"aud" => [idp.client_id, "other"], "azp" => "other"}, []} end)},
        {"an expired token",
         quote(do: fn _ -> {%{"exp" => System.system_time(:second) - 60}, []} end)},
        {"an old iat",
         quote(do: fn _ -> {%{"iat" => System.system_time(:second) - 3600}, []} end)},
        {"a future iat",
         quote(do: fn _ -> {%{"iat" => System.system_time(:second) + 3600}, []} end)},
        {"a missing iat", quote(do: fn _ -> {%{"iat" => :delete}, []} end)},
        {"a wrong nonce", quote(do: fn _ -> {%{"nonce" => "replayed"}, []} end)},
        {"a missing nonce", quote(do: fn _ -> {%{"nonce" => :delete}, []} end)},
        {"a missing sub", quote(do: fn _ -> {%{"sub" => :delete}, []} end)},
        {"a signature by another key",
         quote(do: fn _ -> {%{}, [sign_with: JOSE.JWK.generate_key({:rsa, 2048})]} end)},
        {"an HS256 token keyed with the client secret",
         quote(
           do: fn idp ->
             {%{}, [alg: "HS256", sign_with: JOSE.JWK.from_oct(idp.client_secret)]}
           end
         )}
      ] do
    test "an ID token with #{name} is refused", ctx do
      {claims, opts} = unquote(make).(ctx.idp)
      %{login: login, conn: conn} = to_confirmation(ctx, claims, opts)
      assert conn.status == 400
      refute conn.resp_body =~ "csrf_token"
      assert json_response(poll(login), 200) == %{"status" => "denied"}
      assert Repo.aggregate(Account, :count) == 0
    end
  end

  test "the confirmation page escapes the device name", ctx do
    login = start_login(~s{<script>alert("x")</script>})
    %{location: location, cookie: cookie} = open_link(login)
    %{callback: cb} = MockIdp.authorize(ctx.idp, location, %{"name" => "<b>Mallory</b>"})
    html = html_response(callback(cb, cookie.value), 200)
    refute html =~ "<script>"
    assert html =~ "&lt;script&gt;"
  end

  test "polling faster than the interval is slow_down" do
    put_keyword(:timeouts, login_interval_s: 2)
    login = start_login()
    assert json_response(poll(login), 200)["status"] == "pending"
    conn = poll(login)
    assert json_response(conn, 429)["error"]["code"] == "slow_down"
  end

  test "a wrong poll secret is login_expired and does not touch the login" do
    login = start_login()

    conn =
      post(build_conn(), "/api/v1/login/poll", %{
        login_id: login["login_id"],
        poll_secret: Encoding.b64(:crypto.strong_rand_bytes(32))
      })

    assert json_response(conn, 410)["error"]["code"] == "login_expired"
    assert Repo.get(LoginRequest, login["login_id"]).last_polled_at == nil
  end

  test "an expired login cannot be opened or polled" do
    login = start_login()

    Repo.update_all(LoginRequest,
      set: [expires_at: DateTime.add(DateTime.utc_now(), -1, :second)]
    )

    assert get(build_conn(), "/login/oidc/" <> login["login_id"]).status == 410
    assert json_response(poll(login), 410)["error"]["code"] == "login_expired"
  end

  test "with OIDC switched off, start is feature_disabled" do
    put_env(:features, %{
      Map.new(ClaudetteRelay.Capabilities.features(), &{&1, true})
      | oidc: false
    })

    conn = post(build_conn(), "/api/v1/login/oidc", %{device_name: "x"})
    assert json_response(conn, 404)["error"]["code"] == "feature_disabled"
  end
end
