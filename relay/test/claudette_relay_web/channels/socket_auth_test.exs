defmodule ClaudetteRelayWeb.SocketAuthTest do
  @moduledoc "Control socket authentication (PROTOCOL.md 7.2), one test per check."
  use ClaudetteRelay.RelayCase

  alias ClaudetteRelay.{Config, Devices, Nonces, Tokens}
  alias ClaudetteRelayWeb.UserSocket

  setup do
    Fixtures.account_with_root()
  end

  defp connect_with(params, access),
    do: connect(UserSocket, params, connect_info: %{auth_token: access})

  test "a device-bound token, an active device, a fresh nonce and a valid signature connect",
       ctx do
    params = socket_params(ctx.root, ctx.tokens)
    assert {:ok, socket} = connect_with(params, ctx.tokens.access_token)
    assert socket.assigns.device_id == ctx.root.ed_pub
  end

  test "a replayed nonce is refused", ctx do
    params = socket_params(ctx.root, ctx.tokens)
    assert {:ok, _} = connect_with(params, ctx.tokens.access_token)
    assert {:error, :nonce_invalid} = connect_with(params, ctx.tokens.access_token)
  end

  test "the nonce is consumed even when the signature fails", ctx do
    params = socket_params(ctx.root, ctx.tokens)
    bad = %{params | "sig" => Encoding.b64(:binary.copy(<<1>>, 64))}
    assert {:error, :signature_invalid} = connect_with(bad, ctx.tokens.access_token)
    assert {:error, :nonce_invalid} = connect_with(params, ctx.tokens.access_token)
  end

  test "a nonce issued for another token is refused", ctx do
    other = Tokens.issue_pair(ctx.account_id, ctx.root.ed_pub)
    params = socket_params(ctx.root, other)
    assert {:error, :nonce_invalid} = connect_with(params, ctx.tokens.access_token)
  end

  test "an expired nonce is refused", ctx do
    put_keyword(:timeouts, socket_nonce_ttl_s: -1)
    params = socket_params(ctx.root, ctx.tokens)
    assert {:error, :nonce_invalid} = connect_with(params, ctx.tokens.access_token)
  end

  test "a signature over another relay origin is refused", ctx do
    row = token_row(ctx.tokens)
    nonce = Nonces.issue_socket(ctx.account_id, ctx.root.ed_pub, row.id)
    msg = Layouts.socket_auth("https://evil.example.com", nonce, ctx.account_bin, ctx.root.ed_pub)

    params = %{
      "device_id" => ctx.root.device_id,
      "nonce" => Encoding.b64(nonce),
      "sig" => Encoding.b64(TestDevice.sign(ctx.root, msg))
    }

    assert {:error, :signature_invalid} = connect_with(params, ctx.tokens.access_token)
    assert Config.origin() == "https://relay.example.com"
  end

  test "a pre-enrolment token cannot open a socket", ctx do
    pre = Tokens.issue_pair(ctx.account_id, nil)

    assert {:error, :token_invalid} =
             connect_with(socket_params(ctx.root, ctx.tokens), pre.access_token)
  end

  test "the query device must be the token's device", ctx do
    other = TestDevice.new()
    Fixtures.enrol(ctx.account_id, ctx.root, other)
    params = %{socket_params(ctx.root, ctx.tokens) | "device_id" => other.device_id}
    assert {:error, :token_invalid} = connect_with(params, ctx.tokens.access_token)
  end

  test "a revoked device cannot connect", ctx do
    other = TestDevice.new()
    tokens = Fixtures.enrol(ctx.account_id, ctx.root, other)
    params = socket_params(other, tokens)
    {:ok, result} = Devices.append(ctx.account_id, revoke_entry(ctx.account_id, ctx.root, other))
    Devices.after_append(ctx.account_id, result)
    # Revocation revoked its tokens too; a token minted afterwards still fails
    # on the device check.
    fresh = Tokens.issue_pair(ctx.account_id, other.ed_pub)
    assert {:error, :token_revoked} = connect_with(params, tokens.access_token)

    assert {:error, :device_revoked} =
             connect_with(socket_params(other, fresh), fresh.access_token)
  end

  test "a missing or unknown token is refused", ctx do
    params = socket_params(ctx.root, ctx.tokens)
    assert {:error, :token_invalid} = connect_with(params, nil)
    assert {:error, :token_invalid} = connect_with(params, "cra_unknown")
  end

  test "an expired token is refused", ctx do
    params = socket_params(ctx.root, ctx.tokens)
    row = token_row(ctx.tokens)

    ClaudetteRelay.Repo.update!(
      Ecto.Changeset.change(row, expires_at: DateTime.add(DateTime.utc_now(), -1, :second))
    )

    assert {:error, :token_expired} = connect_with(params, ctx.tokens.access_token)
  end

  describe "over a real WebSocket" do
    setup do
      %{port: start_listener()}
    end

    test "the token travels in Sec-WebSocket-Protocol and phoenix is echoed", ctx do
      params = socket_params(ctx.root, ctx.tokens)
      query = URI.encode_query(Map.put(params, "vsn", "2.0.0"))
      encoded = Base.encode64(ctx.tokens.access_token, padding: false)

      assert {:ok, client, headers} =
               WsClient.connect(ctx.port, "/socket/v1/websocket?" <> query, [
                 {"sec-websocket-protocol", "phoenix, base64url.bearer.phx." <> encoded}
               ])

      assert {"sec-websocket-protocol", "phoenix"} in headers

      topic = "device:" <> ctx.root.device_id

      client =
        WsClient.send_frame(client, {:text, Jason.encode!(["1", "1", topic, "phx_join", %{}])})

      {_client, {:text, reply}} = WsClient.recv_data(client)
      assert ["1", "1", ^topic, "phx_reply", %{"status" => "ok"}] = Jason.decode!(reply)
    end

    test "revoking the token's family closes the socket with 4010 token_revoked", ctx do
      params = socket_params(ctx.root, ctx.tokens)
      query = URI.encode_query(Map.put(params, "vsn", "2.0.0"))
      encoded = Base.encode64(ctx.tokens.access_token, padding: false)

      {:ok, client, _} =
        WsClient.connect(ctx.port, "/socket/v1/websocket?" <> query, [
          {"sec-websocket-protocol", "phoenix, base64url.bearer.phx." <> encoded}
        ])

      topic = "device:" <> ctx.root.device_id

      client =
        WsClient.send_frame(client, {:text, Jason.encode!(["1", "1", topic, "phx_join", %{}])})

      {client, {:text, _joined}} = WsClient.recv_data(client)

      ClaudetteRelay.Tokens.revoke_families([token_row(ctx.tokens).family_id])
      assert {_client, {:close, 4010, "token_revoked"}} = WsClient.recv_data(client)
    end

    test "a refused connect answers 403 with the error body", ctx do
      params = socket_params(ctx.root, ctx.tokens)
      query = URI.encode_query(%{params | "sig" => Encoding.b64(:binary.copy(<<2>>, 64))})
      encoded = Base.encode64(ctx.tokens.access_token, padding: false)

      assert {:error, 403, body} =
               WsClient.connect(ctx.port, "/socket/v1/websocket?" <> query, [
                 {"sec-websocket-protocol", "phoenix, base64url.bearer.phx." <> encoded}
               ])

      assert %{"error" => %{"code" => "signature_invalid"}} = Jason.decode!(body)
    end
  end
end
