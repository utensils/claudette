defmodule ClaudetteRelayWeb.LogSecrecyTest do
  @moduledoc """
  Logs never contain tokens, secrets, signatures or nonces (#1117). Runs a
  full flow over HTTP and a real WebSocket with the logger at `:debug`, with
  failures mixed in, and searches the captured log for every secret that
  crossed the wire.
  """
  use ClaudetteRelay.RelayCase

  import ExUnit.CaptureLog

  alias ClaudetteRelay.{Accounts, Config, MockIdp, Oidc, Repo}
  alias ClaudetteRelay.Schemas.LoginRequest

  setup do
    features_on()
    previous = Logger.level()
    Logger.configure(level: :debug)
    on_exit(fn -> Logger.configure(level: previous) end)
    %{port: start_listener()}
  end

  defp post_json(path, body, token \\ nil) do
    conn = build_conn() |> put_req_header("content-type", "application/json")
    conn = if token, do: put_req_header(conn, "authorization", "Bearer " <> token), else: conn
    post(conn, path, Jason.encode!(body))
  end

  defp push_ws(client, ref, topic, event, payload) do
    client =
      WsClient.send_frame(client, {:text, Jason.encode!(["1", ref, topic, event, payload])})

    recv_reply(client, ref)
  end

  defp recv_reply(client, ref) do
    {client, {:text, text}} = WsClient.recv_data(client)

    case Jason.decode!(text) do
      [_, ^ref, _, "phx_reply", %{"response" => response}] -> {client, response}
      _push -> recv_reply(client, ref)
    end
  end

  test "a full flow logs none of its secrets", ctx do
    {secrets, log} =
      with_log([level: :debug], fn ->
        {:ok, code} = Accounts.create_invite()

        # A wrong code first, then the right one.
        post_json("/api/v1/login/invite", %{code: "AAAABBBBCCCCDDDD", display_name: "Sean"})

        %{"tokens" => pre, "account" => %{"account_id" => id}} =
          post_json("/api/v1/login/invite", %{code: code, display_name: "Sean"})
          |> json_response(200)

        root = TestDevice.new("Mac")
        {root_entry, _} = TestDevice.entry(root, TestDevice.add_record(root, root, bin(id), 0))

        %{"tokens" => t1} =
          post_json("/api/v1/devices/root", %{entry: root_entry}, pre["access_token"])
          |> json_response(200)

        %{"access_token" => _} =
          t2 =
          post_json("/api/v1/tokens/refresh", %{refresh_token: t1["refresh_token"]})
          |> json_response(200)

        # Reuse: refused, and the family revoked.
        post_json("/api/v1/tokens/refresh", %{refresh_token: t1["refresh_token"]})

        %{"tokens" => t3} =
          post_json("/api/v1/login/invite", %{code: elem(Accounts.create_invite(recover: id), 1)})
          |> json_response(200)

        _ = t2

        # Recovery issued a pre-enrolment pair; post a new root with it.
        root2 = TestDevice.new("Mac 2")

        {root2_entry, _} =
          TestDevice.entry(root2, TestDevice.add_record(root2, root2, bin(id), 0))

        %{"tokens" => t4} =
          post_json("/api/v1/devices/root", %{entry: root2_entry}, t3["access_token"])
          |> json_response(200)

        %{"nonce" => nonce} =
          post_json("/api/v1/socket/nonce", %{}, t4["access_token"]) |> json_response(200)

        {:ok, raw_nonce} = Encoding.decode_b64(nonce, 32)

        sig =
          TestDevice.sign(
            root2,
            Layouts.socket_auth(Config.origin(), raw_nonce, bin(id), root2.ed_pub)
          )

        query =
          URI.encode_query(%{
            "vsn" => "2.0.0",
            "device_id" => root2.device_id,
            "nonce" => nonce,
            "sig" => Encoding.b64(sig)
          })

        {:ok, ws, _} =
          WsClient.connect(ctx.port, "/socket/v1/websocket?" <> query, [
            {"sec-websocket-protocol",
             "phoenix, base64url.bearer.phx." <>
               Base.url_encode64(t4["access_token"], padding: false)}
          ])

        topic = "device:" <> root2.device_id
        {ws, %{}} = push_ws(ws, "1", topic, "phx_join", %{})
        {ws, ticket} = push_ws(ws, "2", topic, "enrol_ticket_create", %{"kind" => "device"})

        phone = TestDevice.new("Phone", 2)
        sent = String.replace(ticket["code"], "-", "")

        {request, req_sig} =
          TestDevice.enrol_request(phone, Config.origin(), <<0::128>>, Keys.sha256(sent))

        %{"enrolment_id" => eid, "poll_secret" => poll_secret} =
          post_json("/api/v1/enrolments/redeem", %{
            code: sent,
            device: TestDevice.device_json(phone),
            request: request,
            signature: req_sig
          })
          |> json_response(200)

        approve_entry = add_entry(id, root2, phone)

        {ws, %{"head" => _}} =
          push_ws(ws, "3", topic, "enrol_approve", %{
            "enrolment_id" => eid,
            "entry" => approve_entry
          })

        # 12.3: a link invite and its redeem, whose secret crosses the wire.
        {ws, %{"team_id" => team_id}} =
          push_ws(ws, "4", topic, "team_create", %{"name" => "Platform"})

        {_, link_secret, invite_record, invite_sig} =
          TestDevice.team_invite(root2, bin(team_id), bin(id))

        {ws, %{"invite_id" => invite_id}} =
          push_ws(ws, "5", topic, "team_invite_create", %{
            "team_id" => team_id,
            "invite" => invite_record,
            "signature" => invite_sig
          })

        # The inviter is already a member: refused after the secret is checked.
        {ws, %{"code" => "already_member"}} =
          push_ws(ws, "6", topic, "team_invite_redeem", %{
            "invite_id" => invite_id,
            "secret" => Encoding.b64(link_secret)
          })

        %{"tokens" => t5} =
          post_json("/api/v1/enrolments/poll", %{enrolment_id: eid, poll_secret: poll_secret})
          |> json_response(200)

        %{"nonce" => op_nonce} =
          post_json("/api/v1/tokens/nonce", %{account_id: id, device_id: phone.device_id})
          |> json_response(200)

        WsClient.close(ws)

        [code, pre, t1, t2, t3, t4, t5]
        |> Enum.flat_map(fn
          %{} = tokens -> [tokens["access_token"], tokens["refresh_token"]]
          value -> [value]
        end)
        |> Kernel.++([
          String.replace(code, "-", ""),
          nonce,
          Encoding.b64(sig),
          root_entry["record"],
          root_entry["signature"],
          root2_entry["signature"],
          approve_entry["record"],
          approve_entry["signature"],
          ticket["code"],
          sent,
          ticket["secret"],
          request,
          req_sig,
          poll_secret,
          op_nonce,
          Encoding.b64(link_secret),
          invite_record,
          invite_sig
        ])
      end)

    assert log =~ "POST /api/v1/login/invite", "the capture saw no request logs"
    refute_secrets(log, secrets)
  end

  test "an OIDC sign-in logs none of its secrets" do
    idp = MockIdp.start()
    put_env(:oidc, MockIdp.relay_config(idp))
    start_supervised!(Oidc.worker_spec(idp.issuer, MockIdp.relay_config(idp)))

    {secrets, log} =
      with_log([level: :debug], fn ->
        login = post_json("/api/v1/login/oidc", %{device_name: "Laptop"}) |> json_response(200)
        open = get(build_conn(), "/login/oidc/" <> login["login_id"])
        [location] = get_resp_header(open, "location")
        cookie = open.resp_cookies["claudette_oidc_state"].value
        verifier = Repo.get(LoginRequest, login["login_id"]).code_verifier
        %{params: params, callback: cb} = MockIdp.authorize(idp, location)

        page =
          build_conn()
          |> put_req_cookie("claudette_oidc_state", cookie)
          |> get("/login/oidc/callback", cb)
          |> html_response(200)

        [_, csrf] = Regex.run(~r/name="csrf_token" value="([^"]+)"/, page)

        build_conn()
        |> put_req_cookie("claudette_oidc_state", cookie)
        |> post("/login/oidc/#{login["login_id"]}/approve", %{csrf_token: csrf})
        |> html_response(200)

        %{"tokens" => tokens} =
          post_json("/api/v1/login/poll", %{
            login_id: login["login_id"],
            poll_secret: login["poll_secret"]
          })
          |> json_response(200)

        [
          login["poll_secret"],
          cookie,
          params["state"],
          params["nonce"],
          params["code_challenge"],
          verifier,
          cb["code"],
          csrf,
          idp.client_secret,
          Base.encode64(idp.client_id <> ":" <> idp.client_secret),
          tokens["access_token"],
          tokens["refresh_token"]
        ]
      end)

    assert log =~ "GET /login/oidc/callback", "the capture saw no request logs"
    refute_secrets(log, secrets)
  end

  # Each secret as sent, and its raw bytes as they would be inspected (for
  # example in a query log's parameters).
  defp refute_secrets(log, secrets) do
    for secret <- secrets, is_binary(secret), needle <- needles(secret) do
      refute String.contains?(log, needle),
             "the log contains a secret: " <> String.slice(needle, 0, 12) <> "..."
    end
  end

  defp needles(secret) do
    case Encoding.decode_b64(secret) do
      {:ok, raw} when byte_size(raw) >= 8 ->
        prefix = binary_part(raw, 0, min(byte_size(raw), 12))
        [secret, prefix |> inspect(binaries: :as_binaries) |> String.trim_trailing(">>")]

      _ ->
        [secret]
    end
  end
end
