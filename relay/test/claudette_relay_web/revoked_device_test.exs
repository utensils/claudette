defmodule ClaudetteRelayWeb.RevokedDeviceTest do
  @moduledoc """
  A revoked device is refused at every authenticated entry point even when
  the revoke's side effects (`Devices.revoked/2`) never ran: its tokens are
  not revoked and its sockets and pipe tickets are still live (PROTOCOL.md
  5.1, 6.5).
  """
  use ClaudetteRelay.RelayCase

  import ClaudetteRelay.ChannelHelpers
  import ExUnit.CaptureLog

  alias ClaudetteRelay.{Accounts, Devices, Mailbox, PageFixtures, Pipe, Repo, TestMailbox, Tokens}
  alias ClaudetteRelay.Schemas.{Device, MailboxDelivery, PushRegistration}
  alias ClaudetteRelayWeb.{DeviceChannel, TeamChannel, UserChannel, UserSocket}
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

  # A control socket of `ctx.dev` over a real WebSocket.
  defp open_socket(ctx, port) do
    params = socket_params(ctx.dev, ctx.dev_tokens)
    query = URI.encode_query(Map.put(params, "vsn", "2.0.0"))
    encoded = Base.encode64(ctx.dev_tokens.access_token, padding: false)

    {:ok, client, _} =
      WsClient.connect(port, "/socket/v1/websocket?" <> query, [
        {"sec-websocket-protocol", "phoenix, base64url.bearer.phx." <> encoded}
      ])

    client
  end

  defp send_json(client, frame), do: WsClient.send_frame(client, {:text, Jason.encode!(frame)})

  defp join_ws(client, topic) do
    client = send_json(client, ["1", "1", topic, "phx_join", %{}])
    {client, {:text, reply}} = WsClient.recv_data(client)

    assert ["1", "1", ^topic, "phx_reply", %{"status" => "ok"}] = Jason.decode!(reply)
    client
  end

  # Every query on the table raises until it has its name back.
  defp break_lookup(table \\ "devices"),
    do: Repo.query!("ALTER TABLE #{table} RENAME TO #{table}_gone")

  defp mend_lookup(table \\ "devices"),
    do: Repo.query!("ALTER TABLE #{table}_gone RENAME TO #{table}")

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
      topic = "device:" <> ctx.dev.device_id
      client = ctx |> open_socket(start_listener()) |> join_ws(topic)
      revoke_without_side_effects(ctx)

      get = ["1", "2", topic, "device_log_get", %{"account_id" => ctx.account_id}]
      client = WsClient.send_frame(client, {:text, Jason.encode!(get)})
      {client, {:text, reply}} = WsClient.recv_data(client)

      assert ["1", "2", ^topic, "phx_reply", %{"status" => "error", "response" => response}] =
               Jason.decode!(reply)

      assert response["code"] == "device_revoked"
      assert {_client, {:close, 4010, "token_revoked"}} = WsClient.recv_data(client)
    end

    test "an event with a null ref still closes the socket", ctx do
      topic = "device:" <> ctx.dev.device_id
      client = ctx |> open_socket(start_listener()) |> join_ws(topic)
      revoke_without_side_effects(ctx)

      client = send_json(client, ["1", nil, topic, "presence_update", %{"connectable" => true}])
      assert {_client, {:close, 4010, "token_revoked"}} = WsClient.recv_data(client)
    end

    test "a device that revokes itself with a null ref still loses its tokens and socket", ctx do
      topic = "device:" <> ctx.dev.device_id
      client = ctx |> open_socket(start_listener()) |> join_ws(topic)
      # The last side effect of the append; the channel is done after it.
      @endpoint.subscribe("user:" <> ctx.account_id)

      entry = revoke_entry(ctx.account_id, ctx.dev, ctx.dev)
      client = send_json(client, ["1", nil, topic, "device_log_append", %{"entry" => entry}])

      {client, {:text, pushed}} = WsClient.recv_data(client)
      assert [nil, nil, ^topic, "device_revoked", _] = Jason.decode!(pushed)
      assert {_client, {:close, 4010, "token_revoked"}} = WsClient.recv_data(client)
      assert_receive %Broadcast{event: "device_log_updated"}, 5_000
      assert {:error, :token_revoked} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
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

  # The Rust client forgets a topic whose join is refused, but joins it again
  # after a dropped socket.
  describe "when the device lookup fails" do
    @describetag :capture_log

    setup ctx do
      @endpoint.subscribe("socket_family:" <> token_row(ctx.dev_tokens).family_id)
      %{port: start_listener()}
    end

    test "a join gets no reply, the socket is dropped, and a new one can join", ctx do
      for topic <- ["device:" <> ctx.dev.device_id, "user:" <> ctx.account_id] do
        client = open_socket(ctx, ctx.port)
        break_lookup()
        client = send_json(client, ["1", "1", topic, "phx_join", %{}])
        # The first frame back is the close: no phx_reply before it.
        assert {_client, {:close, 1013, "unavailable"}} = WsClient.recv_data(client)
        mend_lookup()

        ctx |> open_socket(ctx.port) |> join_ws(topic)
      end

      refute_received %Broadcast{event: "token_revoked"}
      assert {:ok, _} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
    end

    test "a team join whose membership lookup fails is not refused", ctx do
      owner = join_device(ctx.root, ctx.tokens)
      ref = push(owner, "team_create", %{"name" => "Crew"})
      assert_reply ref, :ok, %{team_id: team_id}, 5_000
      topic = "team:" <> team_id

      client = open_socket(ctx, ctx.port)
      break_lookup("team_members")
      client = send_json(client, ["1", "1", topic, "phx_join", %{}])
      assert {_client, {:close, 1013, "unavailable"}} = WsClient.recv_data(client)
      mend_lookup("team_members")

      ctx |> open_socket(ctx.port) |> join_ws(topic)

      # Not a member is still a plain refusal.
      client = open_socket(ctx, ctx.port)
      topic = "team:" <> Ecto.UUID.generate()
      client = send_json(client, ["1", "1", topic, "phx_join", %{}])
      {_client, {:text, reply}} = WsClient.recv_data(client)
      assert [_, _, _, "phx_reply", %{"response" => response}] = Jason.decode!(reply)
      assert response["code"] == "unauthorized_topic"
    end

    test "an event gets no reply and the socket is dropped", ctx do
      topic = "device:" <> ctx.dev.device_id
      client = ctx |> open_socket(ctx.port) |> join_ws(topic)
      break_lookup()

      client = send_json(client, ["1", "2", topic, "presence_update", %{"connectable" => true}])
      assert {_client, {:close, 1013, "unavailable"}} = WsClient.recv_data(client)
      mend_lookup()

      refute ClaudetteRelay.Realtime.DeviceRegistry.connectable?(ctx.dev.ed_pub)
      refute_received %Broadcast{event: "token_revoked"}
      assert {:ok, _} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
    end
  end

  # It joins once and then sends nothing the relay would check.
  describe "a control socket that only listens" do
    defp transport_state(ctx), do: {%{}, socket_for(ctx.dev, ctx.dev_tokens)}

    test "is closed by the periodic re-check", ctx do
      put_keyword(:timeouts, socket_recheck_ms: 20)
      client = ctx |> open_socket(start_listener()) |> join_ws("user:" <> ctx.account_id)
      revoke_without_side_effects(ctx)
      assert {:close, 4010, "token_revoked"} = next_close(client)
    end

    test "is kept while its device is active, and checked again", ctx do
      state = transport_state(ctx)
      put_keyword(:timeouts, socket_recheck_ms: 1)
      assert {:ok, ^state} = UserSocket.handle_info(:recheck_device, state)
      assert_receive :recheck_device, 5_000

      revoke_without_side_effects(ctx)

      assert {:stop, {:shutdown, :token_revoked}, {4010, "token_revoked"}, ^state} =
               UserSocket.handle_info(:recheck_device, state)

      refute_receive :recheck_device, 50
    end

    @tag :capture_log
    test "is kept when the check cannot run, and checked again", ctx do
      state = transport_state(ctx)
      put_keyword(:timeouts, socket_recheck_ms: 1)
      break_lookup()
      assert {:ok, ^state} = UserSocket.handle_info(:recheck_device, state)
      assert_receive :recheck_device, 5_000
      refute_received :device_check_unavailable
      mend_lookup()
    end

    test "costs one query a time, spread by a fifth either way", ctx do
      state = transport_state(ctx)
      test = self()
      id = "recheck-queries"

      :telemetry.attach(
        id,
        [:claudette_relay, :repo, :query],
        fn _, _, _, _ -> send(test, :query) end,
        nil
      )

      on_exit(fn -> :telemetry.detach(id) end)
      assert {:ok, _} = UserSocket.handle_info(:recheck_device, state)
      assert_received :query
      refute_received :query

      delays = for _ <- 1..200, do: UserSocket.recheck_delay(1_000)
      assert Enum.all?(delays, &(&1 in 800..1_200))
      assert Enum.min(delays) < 950 and Enum.max(delays) > 1_050
    end
  end

  # The revoke has committed, so every step that can still run must.
  describe "a side effect of a revoke that fails" do
    @describetag :capture_log

    # Something for each step to undo, on the revoked device.
    setup ctx do
      Repo.insert!(%PushRegistration{
        device_id: ctx.dev.ed_pub,
        account_id: ctx.account_id,
        platform: "fcm",
        token: "t",
        token_hash: Keys.sha256("t")
      })

      item = TestMailbox.item(ctx.root, ctx.account_id, [ctx.dev.ed_pub])
      me = %{account_id: ctx.account_id, account_bin: ctx.account_bin, device_id: ctx.root.ed_pub}
      {:ok, _} = Mailbox.post(me, item.body, System.system_time(:millisecond))

      {:ok, pipe} =
        Pipe.create(%{
          request_id: Ecto.UUID.bingenerate(),
          guest_device: ctx.dev.ed_pub,
          guest_account: ctx.account_id,
          host_device: ctx.root.ed_pub,
          host_account: ctx.account_id
        })

      {:ok, host, _} = WsClient.connect(start_listener(), "/pipe/v1")
      host = WsClient.send_frame(host, {:text, ticket(pipe.responder_ticket)})
      {host, {:text, _waiting}} = WsClient.recv_data(host)

      @endpoint.subscribe("device:" <> ctx.dev.device_id)
      revoke_without_side_effects(ctx)
      %{pipe_end: host}
    end

    for {table, step} <- [
          {"tokens", "revoking the tokens"},
          {"push_registrations", "deleting the push registrations"},
          {"mailbox_deliveries", "the mailbox clean-up"}
        ] do
      test "is logged and does not skip the others (#{table})", ctx do
        table = unquote(table)
        break_lookup(table)

        log =
          capture_log(fn -> assert :ok = Devices.revoked(ctx.account_id, [ctx.dev.ed_pub]) end)

        mend_lookup(table)
        assert log =~ "after a device log append, #{unquote(step)} failed (Postgrex.Error)"
        assert length(String.split(log, "after a device log append")) == 2
        # The kind only: the error itself names columns and values.
        refute log =~ "does not exist"

        assert_receive %Broadcast{event: "device_revoked"}, 5_000
        assert {:close, 4010, "revoked"} = next_close(ctx.pipe_end)

        left =
          for {name, true} <- [
                {"tokens",
                 match?({:ok, _}, Tokens.authenticate_access(ctx.dev_tokens.access_token))},
                {"push_registrations", Repo.exists?(PushRegistration)},
                {"mailbox_deliveries", Repo.exists?(MailboxDelivery)}
              ],
              do: name

        assert left == [table]
      end
    end
  end

  describe "when a step after a committed append fails" do
    @describetag :capture_log

    test "the revoke still gets its reply", ctx do
      ch = join_device(ctx.root, ctx.tokens)
      entry = revoke_entry(ctx.account_id, ctx.root, ctx.dev)
      # Where the peers to tell are looked up.
      break_lookup("recent_connects")

      log =
        capture_log(fn ->
          assert_reply push(ch, "device_log_append", %{"entry" => entry}), :ok, %{head: _}, 5_000
        end)

      mend_lookup("recent_connects")
      assert log =~ "announcing the new log head failed (Postgrex.Error)"
      assert Devices.active_device(ctx.dev.ed_pub) == nil
    end

    test "closing the pipes does not skip the steps after it", ctx do
      Repo.insert!(%PushRegistration{
        device_id: ctx.dev.ed_pub,
        account_id: ctx.account_id,
        platform: "fcm",
        token: "t",
        token_hash: Keys.sha256("t")
      })

      revoke_without_side_effects(ctx)
      # The index the pipes are looked up in is gone.
      :ok = Supervisor.terminate_child(ClaudetteRelay.Supervisor, Pipe.index())
      on_exit(fn -> Supervisor.restart_child(ClaudetteRelay.Supervisor, Pipe.index()) end)

      log = capture_log(fn -> assert :ok = Devices.revoked(ctx.account_id, [ctx.dev.ed_pub]) end)
      assert log =~ "closing the pipes failed (ArgumentError)"
      assert {:error, :token_revoked} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
      refute Repo.exists?(PushRegistration)
    end
  end

  test "a revoked device's posts do not use up the account's mailbox limit", ctx do
    put_keyword(:rate_limits, mailbox_post_account: {1, 3_600})
    laptop = TestDevice.new("Laptop")
    Fixtures.enrol(ctx.account_id, ctx.root, laptop)
    revoke_without_side_effects(ctx)

    post_item = fn sender, tokens ->
      tokens
      |> authed()
      |> put_req_header("content-type", "application/vnd.claudette.mailbox-item")
      |> post(
        "/api/v1/mailbox/items",
        TestMailbox.item(sender, ctx.account_id, [laptop.ed_pub]).body
      )
    end

    assert ctx.dev |> post_item.(ctx.dev_tokens) |> code(403) == "device_revoked"
    # It has a limit of its own.
    assert ctx.dev |> post_item.(ctx.dev_tokens) |> code(429) == "rate_limited"
    assert ctx.root |> post_item.(ctx.tokens) |> json_response(201)
  end

  test "a device revoked while its pipe end waits is caught when the peer arrives", ctx do
    {:ok, pipe} =
      Pipe.create(%{
        request_id: Ecto.UUID.bingenerate(),
        guest_device: ctx.dev.ed_pub,
        guest_account: ctx.account_id,
        host_device: ctx.root.ed_pub,
        host_account: ctx.account_id
      })

    port = start_listener()
    {:ok, guest, _} = WsClient.connect(port, "/pipe/v1")
    guest = WsClient.send_frame(guest, {:text, ticket(pipe.initiator_ticket)})
    {guest, {:text, _waiting}} = WsClient.recv_data(guest)
    revoke_without_side_effects(ctx)

    {:ok, host, _} = WsClient.connect(port, "/pipe/v1")
    host = WsClient.send_frame(host, {:text, ticket(pipe.responder_ticket)})
    assert {_host, {:close, 4010, "revoked"}} = WsClient.recv_data(host)
    assert {:close, 4010, "revoked"} = next_close(guest)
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
