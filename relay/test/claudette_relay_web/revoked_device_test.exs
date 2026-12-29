defmodule ClaudetteRelayWeb.RevokedDeviceTest do
  @moduledoc """
  A revoked device is refused at every authenticated entry point even when
  the revoke's side effects (`Devices.revoked/2`) never ran: its tokens are
  not revoked and its sockets and pipe tickets are still live (PROTOCOL.md
  5.1, 6.5).
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.ChannelHelpers

  alias ClaudetteRelay.{Accounts, Devices, PageFixtures, Pipe, Repo, TestMailbox, Tokens}
  alias ClaudetteRelay.Schemas.Device
  alias ClaudetteRelayWeb.{DeviceChannel, TeamChannel, UserChannel}
  alias Phoenix.Socket.Broadcast

  setup do
    features_on()
    ctx = Fixtures.account_with_root()
    dev = TestDevice.new("Phone")
    Map.merge(ctx, %{dev: dev, dev_tokens: Fixtures.enrol(ctx.account_id, ctx.root, dev)})
  end

  # The revoke commits and nothing else happens, as if `Devices.revoked/2`
  # had raised at once. The token itself must still be live, or these tests
  # would prove nothing.
  defp revoke_without_side_effects(ctx) do
    {:ok, _} =
      Devices.append(ctx.account_id, revoke_entry(ctx.account_id, ctx.root, ctx.dev))

    assert {:ok, _} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
    :ok
  end

  defp authed(tokens),
    do: put_req_header(build_conn(), "authorization", "Bearer " <> tokens.access_token)

  defp post_json(tokens, path, body) do
    tokens
    |> authed()
    |> put_req_header("content-type", "application/json")
    |> post(path, Jason.encode!(body))
  end

  defp code(conn, status), do: json_response(conn, status)["error"]["code"]

  describe "bearer routes" do
    test "GET /account", ctx do
      assert %{"device_id" => id} =
               ctx.dev_tokens |> authed() |> get("/api/v1/account") |> json_response(200)

      assert id == ctx.dev.device_id
      revoke_without_side_effects(ctx)

      conn = ctx.dev_tokens |> authed() |> get("/api/v1/account")
      # The same answer as for a token the revoke did reach.
      assert %{"error" => %{"code" => "token_revoked", "message" => "The token was revoked"}} ==
               json_response(conn, 401)

      # The other device of the account is still served.
      assert ctx.tokens |> authed() |> get("/api/v1/account") |> json_response(200)
    end

    test "POST /socket/nonce", ctx do
      assert ctx.dev_tokens |> post_json("/api/v1/socket/nonce", %{}) |> json_response(200)
      revoke_without_side_effects(ctx)

      assert ctx.dev_tokens |> post_json("/api/v1/socket/nonce", %{}) |> code(401) ==
               "token_revoked"

      assert ctx.tokens |> post_json("/api/v1/socket/nonce", %{}) |> json_response(200)
    end

    test "POST /tokens/revoke, /devices/root and /enrolments", ctx do
      revoke_without_side_effects(ctx)

      for {path, body} <- [
            {"/api/v1/tokens/revoke", %{scope: "this_device"}},
            {"/api/v1/tokens/revoke", %{scope: "all_devices"}},
            {"/api/v1/devices/root", %{entry: %{}}},
            {"/api/v1/enrolments", %{}}
          ] do
        assert ctx.dev_tokens |> post_json(path, body) |> code(401) == "token_revoked"
      end

      assert %{"revoked" => 2} =
               ctx.tokens
               |> post_json("/api/v1/tokens/revoke", %{scope: "this_device"})
               |> json_response(200)
    end

    test "GET and POST /pages", ctx do
      page = PageFixtures.upload(ctx, ctx.dev, PageFixtures.page_id(), "<p>hi</p>")
      assert ctx.dev_tokens |> authed() |> get("/api/v1/pages") |> json_response(200)
      revoke_without_side_effects(ctx)

      assert ctx.dev_tokens |> authed() |> get("/api/v1/pages") |> code(401) == "token_revoked"

      assert page |> PageFixtures.post_upload(ctx.dev_tokens.access_token) |> code(401) ==
               "token_revoked"

      page = PageFixtures.upload(ctx, ctx.root, PageFixtures.page_id(), "<p>hi</p>")
      assert page |> PageFixtures.post_upload(ctx.tokens.access_token) |> json_response(200)
    end

    # 21.6 fixes 403 device_revoked for the mailbox, checked per action.
    test "the mailbox keeps its own answer", ctx do
      assert ctx.dev_tokens |> authed() |> get("/api/v1/mailbox/items") |> json_response(200)
      item = TestMailbox.item(ctx.dev, ctx.account_id, [ctx.root.ed_pub])
      revoke_without_side_effects(ctx)

      for path <- ["/api/v1/mailbox/items", "/api/v1/mailbox/sent"] do
        assert ctx.dev_tokens |> authed() |> get(path) |> code(403) == "device_revoked"
      end

      conn =
        ctx.dev_tokens
        |> authed()
        |> put_req_header("content-type", "application/vnd.claudette.mailbox-item")
        |> post("/api/v1/mailbox/items", item.body)

      assert code(conn, 403) == "device_revoked"
    end

    test "a token bound to a device of an earlier log epoch", ctx do
      {:ok, %{tokens: fresh}} = Accounts.recover(ctx.account_id)
      # As if the recovery had missed this token and this device row.
      stale = Tokens.issue_pair(ctx.account_id, ctx.dev.ed_pub)
      Repo.update_all(Device, set: [revoked_at: nil, revoked_seq: nil])

      assert stale |> authed() |> get("/api/v1/account") |> code(401) == "token_revoked"
      # The pre-enrolment pair recovery hands out works.
      assert fresh |> authed() |> get("/api/v1/account") |> json_response(200)
    end

    test "a token whose device belongs to another account", ctx do
      other = Fixtures.account_with_root(TestDevice.new("Kim's"), "Kim")
      crossed = Tokens.issue_pair(ctx.account_id, other.root.ed_pub)
      assert crossed |> authed() |> get("/api/v1/account") |> code(401) == "token_revoked"
    end
  end

  describe "a pre-enrolment token" do
    test "reads the account, posts the root and then works device-bound" do
      account = Accounts.insert_account("Kim")
      pre = Tokens.issue_pair(account.id, nil)

      assert %{"device_id" => nil} =
               pre |> authed() |> get("/api/v1/account") |> json_response(200)

      dev = TestDevice.new()
      record = TestDevice.add_record(dev, dev, Fixtures.bin(account.id), 0)
      {entry, _} = TestDevice.entry(dev, record)

      assert %{"tokens" => tokens} =
               pre |> post_json("/api/v1/devices/root", %{entry: entry}) |> json_response(200)

      # The rebound pair and the new one both name the device now.
      for t <- [pre, %{access_token: tokens["access_token"]}] do
        assert %{"device_id" => id} =
                 t |> authed() |> get("/api/v1/account") |> json_response(200)

        assert id == dev.device_id
      end
    end

    test "creates a sign-in enrolment and can be revoked", ctx do
      pre = Tokens.issue_pair(ctx.account_id, nil)
      dev = TestDevice.new("Laptop")

      {request, signature} =
        TestDevice.enrol_request(
          dev,
          ClaudetteRelay.Config.origin(),
          ctx.account_bin,
          <<0::256>>
        )

      body = %{device: TestDevice.device_json(dev), request: request, signature: signature}

      assert %{"enrolment_id" => _} =
               pre |> post_json("/api/v1/enrolments", body) |> json_response(200)

      assert %{"revoked" => 2} =
               pre
               |> post_json("/api/v1/tokens/revoke", %{scope: "this_device"})
               |> json_response(200)
    end
  end

  describe "a control socket still open" do
    setup ctx do
      family = token_row(ctx.dev_tokens).family_id
      @endpoint.subscribe("socket_family:" <> family)
      :ok
    end

    test "every device channel event is refused and the socket is closed", ctx do
      ch = join_device(ctx.dev, ctx.dev_tokens)
      assert_reply push(ch, "presence_update", %{"connectable" => false}), :ok, _, 5_000
      revoke_without_side_effects(ctx)

      for {event, payload} <- [
            {"device_log_get", %{"account_id" => ctx.account_id}},
            {"device_log_append", %{"entry" => revoke_entry(ctx.account_id, ctx.root, ctx.root)}},
            {"enrol_ticket_create", %{"kind" => "device"}},
            {"presence_update", %{"connectable" => true}},
            {"team_list", %{}},
            {"push_wake", %{}},
            {"no_such_event", %{}}
          ] do
        assert_reply push(ch, event, payload), :error, %{code: "device_revoked"}, 5_000
        assert_receive %Broadcast{event: "token_revoked"}, 5_000
      end
    end

    test "the client gets the reply, then close 4010", ctx do
      params = socket_params(ctx.dev, ctx.dev_tokens)
      query = URI.encode_query(Map.put(params, "vsn", "2.0.0"))
      encoded = Base.encode64(ctx.dev_tokens.access_token, padding: false)

      {:ok, client, _} =
        WsClient.connect(start_listener(), "/socket/v1/websocket?" <> query, [
          {"sec-websocket-protocol", "phoenix, base64url.bearer.phx." <> encoded}
        ])

      topic = "device:" <> ctx.dev.device_id
      join = Jason.encode!(["1", "1", topic, "phx_join", %{}])
      client = WsClient.send_frame(client, {:text, join})
      {client, {:text, _joined}} = WsClient.recv_data(client)
      revoke_without_side_effects(ctx)

      get = ["1", "2", topic, "device_log_get", %{"account_id" => ctx.account_id}]
      client = WsClient.send_frame(client, {:text, Jason.encode!(get)})
      {client, {:text, reply}} = WsClient.recv_data(client)

      assert ["1", "2", ^topic, "phx_reply", %{"status" => "error", "response" => response}] =
               Jason.decode!(reply)

      assert response["code"] == "device_revoked"
      assert {_client, {:close, 4010, "token_revoked"}} = WsClient.recv_data(client)
    end

    test "no topic can be joined", ctx do
      owner = join_device(ctx.root, ctx.tokens)
      ref = push(owner, "team_create", %{"name" => "Crew"})
      assert_reply ref, :ok, %{team_id: team_id}, 5_000

      socket = socket_for(ctx.dev, ctx.dev_tokens)
      assert {:ok, _, _} = subscribe_and_join(socket, TeamChannel, "team:" <> team_id, %{})
      revoke_without_side_effects(ctx)

      for {channel, topic} <- [
            {DeviceChannel, "device:" <> ctx.dev.device_id},
            {UserChannel, "user:" <> ctx.account_id},
            {TeamChannel, "team:" <> team_id}
          ] do
        assert {:error, %{code: "device_revoked"}} =
                 subscribe_and_join(socket, channel, topic, %{})

        assert_receive %Broadcast{event: "token_revoked"}, 5_000
      end
    end
  end

  test "a pipe ticket of a revoked device closes the pipe with 4010", ctx do
    {:ok, pipe} =
      Pipe.create(%{
        request_id: Ecto.UUID.bingenerate(),
        guest_device: ctx.dev.ed_pub,
        guest_account: ctx.account_id,
        host_device: ctx.root.ed_pub,
        host_account: ctx.account_id
      })

    port = start_listener()
    {:ok, host, _} = WsClient.connect(port, "/pipe/v1")
    host = WsClient.send_frame(host, {:text, ticket(pipe.responder_ticket)})
    {host, {:text, waiting}} = WsClient.recv_data(host)
    assert %{"status" => "waiting"} = Jason.decode!(waiting)
    revoke_without_side_effects(ctx)

    {:ok, guest, _} = WsClient.connect(port, "/pipe/v1")
    guest = WsClient.send_frame(guest, {:text, ticket(pipe.initiator_ticket)})
    assert {_guest, {:close, 4010, "revoked"}} = WsClient.recv_data(guest)
    assert {:close, 4010, "revoked"} = next_close(host)
  end

  defp ticket(raw), do: Jason.encode!(%{v: 1, ticket: Encoding.b64(raw)})

  # The waiting end hears `paired` before the close: the claim pairs first.
  defp next_close(client) do
    case WsClient.recv_data(client) do
      {client, {:text, _paired}} -> next_close(client)
      {_client, frame} -> frame
    end
  end
end
