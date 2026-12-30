defmodule ClaudetteRelayWeb.RealtimeTest do
  @moduledoc "Topics, presence, log reads and revocation over Channels (PROTOCOL.md 6.5, 6.6, 7.3 to 7.5)."
  use ClaudetteRelay.RelayCase

  @timeout 5_000

  import ClaudetteRelay.ChannelHelpers

  alias ClaudetteRelay.{Devices, Repo, Tokens}
  alias ClaudetteRelay.Realtime.DeviceRegistry
  alias ClaudetteRelay.Schemas.RecentConnect
  alias ClaudetteRelayWeb.{DeviceChannel, UserChannel}
  alias Phoenix.Socket.Broadcast

  setup do
    features_on()
    Fixtures.account_with_root()
  end

  describe "topics" do
    test "a socket may join only its own device topic", ctx do
      socket = socket_for(ctx.root, ctx.tokens)
      other = TestDevice.new()

      assert {:error, %{code: "unauthorized_topic"}} =
               subscribe_and_join(socket, DeviceChannel, "device:" <> other.device_id, %{})
    end

    test "a socket may join only its own account's user topic", ctx do
      socket = socket_for(ctx.root, ctx.tokens)

      assert {:error, %{code: "unauthorized_topic"}} =
               subscribe_and_join(socket, UserChannel, "user:" <> Ecto.UUID.generate(), %{})
    end

    test "an unknown event gets an error reply", ctx do
      ch = join_device(ctx.root, ctx.tokens)
      assert_reply push(ch, "no_such_event", %{}), :error, %{code: "invalid_request"}, @timeout
    end
  end

  describe "presence" do
    test "meta carries exactly device_id, online_at, connectable and app_version", ctx do
      _ch = join_user(ctx.root, ctx.tokens)
      assert_push "presence_state", state, @timeout
      key = ctx.root.device_id
      assert %{^key => %{metas: [meta]}} = state

      assert meta |> Map.delete(:phx_ref) |> Map.keys() |> Enum.sort() ==
               [:app_version, :connectable, :device_id, :online_at]

      assert meta.app_version == "0.31.0"
      assert meta.connectable == false
    end

    test "presence_update changes connectable", ctx do
      device_ch = join_device(ctx.root, ctx.tokens)
      _user_ch = join_user(ctx.root, ctx.tokens)
      assert_push "presence_state", _, @timeout
      # The join itself is the first diff.
      assert_push "presence_diff", %{joins: %{}}, @timeout

      assert_reply push(device_ch, "presence_update", %{"connectable" => true}),
                   :ok,
                   %{},
                   @timeout

      assert_push "presence_diff", %{joins: joins}, @timeout
      assert [%{connectable: true}] = joins[ctx.root.device_id].metas
    end

    test "after a device channel rejoin the meta matches the registry", ctx do
      device_ch = join_device(ctx.root, ctx.tokens)
      _user_ch = join_user(ctx.root, ctx.tokens)
      assert_push "presence_state", _, @timeout
      assert_push "presence_diff", %{joins: %{}}, @timeout

      assert_reply push(device_ch, "presence_update", %{"connectable" => true}),
                   :ok,
                   %{},
                   @timeout

      assert_push "presence_diff", %{joins: %{}}, @timeout

      Process.unlink(device_ch.channel_pid)
      ref = leave(device_ch)
      assert_reply ref, :ok, %{}, @timeout
      assert_push "presence_diff", %{joins: joins}, @timeout
      assert [%{connectable: false}] = joins[ctx.root.device_id].metas
      refute DeviceRegistry.connectable?(ctx.root.ed_pub)

      _rejoined = join_device(ctx.root, ctx.tokens)
      refute_push "presence_diff", _, 100
    end

    test "a channel killed without terminate is corrected by the rejoin", ctx do
      device_ch = join_device(ctx.root, ctx.tokens)
      _user_ch = join_user(ctx.root, ctx.tokens)
      assert_push "presence_state", _, @timeout
      assert_push "presence_diff", %{joins: %{}}, @timeout

      assert_reply push(device_ch, "presence_update", %{"connectable" => true}),
                   :ok,
                   %{},
                   @timeout

      assert_push "presence_diff", %{joins: %{}}, @timeout

      Process.unlink(device_ch.channel_pid)
      ref = Process.monitor(device_ch.channel_pid)
      Process.exit(device_ch.channel_pid, :kill)
      assert_receive {:DOWN, ^ref, _, _, _}, @timeout
      refute_push "presence_diff", _, 50

      _rejoined = join_device(ctx.root, ctx.tokens)
      assert_push "presence_diff", %{joins: joins}, @timeout
      assert [%{connectable: false}] = joins[ctx.root.device_id].metas
    end
  end

  describe "device_log_get" do
    test "a device reads its own account's log, paged by since_seq", ctx do
      Fixtures.enrol(ctx.account_id, ctx.root, TestDevice.new())
      ch = join_device(ctx.root, ctx.tokens)

      ref = push(ch, "device_log_get", %{"account_id" => ctx.account_id, "since_seq" => 1})
      assert_reply ref, :ok, %{entries: [%{seq: 1}], head: %{seq: 1}}, @timeout
    end

    test "another account's log needs a recent connect", ctx do
      other = Fixtures.account_with_root(TestDevice.new("Kim's"), "Kim")
      ch = join_device(ctx.root, ctx.tokens)
      payload = %{"account_id" => other.account_id}
      assert_reply push(ch, "device_log_get", payload), :error, %{code: "unauthorized"}, @timeout

      # An offer from that account to this device in the last 24 hours.
      Repo.insert!(%RecentConnect{
        id: Ecto.UUID.generate(),
        request_id: Ecto.UUID.generate(),
        guest_account_id: other.account_id,
        guest_device_id: other.root.ed_pub,
        host_account_id: ctx.account_id,
        host_device_id: ctx.root.ed_pub,
        offered_at: DateTime.utc_now()
      })

      assert_reply push(ch, "device_log_get", payload), :ok, %{entries: [_]}, @timeout
    end
  end

  describe "device_log_updated" do
    test "reaches the account and devices of other accounts with a recent accepted connect",
         ctx do
      other = Fixtures.account_with_root(TestDevice.new("Kim's"), "Kim")

      Repo.insert!(%RecentConnect{
        id: Ecto.UUID.generate(),
        request_id: Ecto.UUID.generate(),
        guest_account_id: other.account_id,
        guest_device_id: other.root.ed_pub,
        host_account_id: ctx.account_id,
        host_device_id: ctx.root.ed_pub,
        offered_at: DateTime.utc_now(),
        accepted_at: DateTime.utc_now()
      })

      @endpoint.subscribe("user:" <> ctx.account_id)
      @endpoint.subscribe("device:" <> other.root.device_id)

      {:ok, result} =
        Devices.append(ctx.account_id, add_entry(ctx.account_id, ctx.root, TestDevice.new()))

      Devices.after_append(ctx.account_id, result)

      user_topic = "user:" <> ctx.account_id
      peer_topic = "device:" <> other.root.device_id

      assert_receive %Broadcast{
                       topic: ^user_topic,
                       event: "device_log_updated",
                       payload: %{head: %{seq: 1}}
                     },
                     @timeout

      assert_receive %Broadcast{
                       topic: ^peer_topic,
                       event: "device_log_updated",
                       payload: %{account_id: id}
                     },
                     @timeout

      assert id == ctx.account_id
    end
  end

  describe "revocation over device_log_append" do
    setup ctx do
      dev = TestDevice.new("Phone")
      tokens = Fixtures.enrol(ctx.account_id, ctx.root, dev)
      %{dev: dev, dev_tokens: tokens}
    end

    test "revokes tokens, tells the device and closes its sockets", ctx do
      ch = join_device(ctx.root, ctx.tokens)
      family = token_row(ctx.dev_tokens).family_id
      @endpoint.subscribe("socket_family:" <> family)
      @endpoint.subscribe("device:" <> ctx.dev.device_id)

      ref =
        push(ch, "device_log_append", %{
          "entry" => revoke_entry(ctx.account_id, ctx.root, ctx.dev)
        })

      assert_reply ref, :ok, %{head: %{seq: 2}}, @timeout

      dev_topic = "device:" <> ctx.dev.device_id
      assert_receive %Broadcast{topic: ^dev_topic, event: "device_revoked"}, @timeout
      assert_receive %Broadcast{event: "token_revoked"}, @timeout
      assert {:error, :token_revoked} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
      assert Devices.active_device(ctx.dev.ed_pub) == nil
    end

    # The Rust client waits for this reply to know its own entry was
    # accepted (6.5); a reply queued behind the close never arrives.
    test "a device that revokes itself gets the reply before its socket closes", ctx do
      port = start_listener()
      params = socket_params(ctx.dev, ctx.dev_tokens)
      query = URI.encode_query(Map.put(params, "vsn", "2.0.0"))
      encoded = Base.encode64(ctx.dev_tokens.access_token, padding: false)

      {:ok, client, _} =
        WsClient.connect(port, "/socket/v1/websocket?" <> query, [
          {"sec-websocket-protocol", "phoenix, base64url.bearer.phx." <> encoded}
        ])

      topic = "device:" <> ctx.dev.device_id

      client =
        WsClient.send_frame(client, {:text, Jason.encode!(["1", "1", topic, "phx_join", %{}])})

      {client, {:text, _joined}} = WsClient.recv_data(client)

      # The last side effect of the append; the channel is done after it.
      @endpoint.subscribe("user:" <> ctx.account_id)
      entry = revoke_entry(ctx.account_id, ctx.dev, ctx.dev)
      frame = ["1", "2", topic, "device_log_append", %{"entry" => entry}]
      client = WsClient.send_frame(client, {:text, Jason.encode!(frame)})

      {client, {:text, reply}} = WsClient.recv_data(client)

      assert ["1", "2", ^topic, "phx_reply", %{"status" => "ok", "response" => response}] =
               Jason.decode!(reply)

      assert %{"head" => %{"seq" => 2, "hash" => hash}} = response
      assert hash == Devices.head(ctx.account_id).hash

      {client, {:text, pushed}} = WsClient.recv_data(client)
      assert [nil, nil, ^topic, "device_revoked", _] = Jason.decode!(pushed)
      assert {_client, {:close, 4010, "token_revoked"}} = WsClient.recv_data(client)
      # The channel still deletes push and mailbox rows before it announces.
      assert_receive %Broadcast{event: "device_log_updated"}, 5_000
      assert {:error, :token_revoked} = Tokens.authenticate_access(ctx.dev_tokens.access_token)
      assert Devices.active_device(ctx.dev.ed_pub) == nil
    end

    test "only revocations: an add record is refused here", ctx do
      ch = join_device(ctx.root, ctx.tokens)
      entry = add_entry(ctx.account_id, ctx.root, TestDevice.new())

      assert_reply push(ch, "device_log_append", %{"entry" => entry}),
                   :error,
                   %{
                     code: "device_log_invalid"
                   },
                   @timeout
    end

    test "a stale seq gets seq_conflict", ctx do
      ch = join_device(ctx.root, ctx.tokens)
      entry = revoke_entry(ctx.account_id, ctx.root, ctx.dev, seq: 1)

      assert_reply push(ch, "device_log_append", %{"entry" => entry}),
                   :error,
                   %{
                     code: "seq_conflict"
                   },
                   @timeout
    end
  end
end
