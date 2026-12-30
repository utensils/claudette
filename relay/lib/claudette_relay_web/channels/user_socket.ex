defmodule ClaudetteRelayWeb.UserSocket do
  @moduledoc """
  The control socket, `/socket/v1/websocket` (PROTOCOL.md 7.1, 7.2).

  Authentication: the access token arrives in `Sec-WebSocket-Protocol`
  (Phoenix `auth_token: true`), and `device_id`, `nonce` and `sig` in the
  query. The socket is accepted only when the token is device-bound and live,
  the device is active, the single-use nonce was issued for this token (it is
  consumed now whatever happens next), and `sig` verifies over `socket_auth`
  built with the relay's own origin.

  Every `socket_recheck_ms`, give or take a fifth, the socket re-checks that
  its device is active (5.1). Joins and device events do so themselves; this
  is for a socket that only listens, whose device was revoked while the side
  effect that closes it failed.
  """

  use Phoenix.Socket

  alias ClaudetteRelay.{Config, Devices, Nonces, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Realtime.Notify
  alias ClaudetteRelayWeb.ActiveDevice

  # Revocation closes the socket with 4010 token_revoked (5.1, 6.5), not the
  # plain 1000 of Phoenix's "disconnect".
  defoverridable init: 1, handle_info: 2, handle_in: 2

  @impl true
  def init(state) do
    schedule_recheck()
    super(state)
  end

  @impl true
  def handle_info(%Phoenix.Socket.Broadcast{event: "token_revoked"}, state),
    do: {:stop, {:shutdown, :token_revoked}, {4010, "token_revoked"}, state}

  # The device re-check of an event could not run (`ActiveDevice`).
  def handle_info(:device_check_unavailable, state), do: drop(state)

  # A failed lookup says nothing about the device, and unlike a join nobody
  # waits for the answer: keep the socket and ask again next time.
  def handle_info(:recheck_device, {_channels, socket} = state) do
    case ActiveDevice.check(socket) do
      :inactive ->
        {:stop, {:shutdown, :token_revoked}, {4010, "token_revoked"}, state}

      _active_or_unavailable ->
        schedule_recheck()
        {:ok, state}
    end
  end

  def handle_info(message, state), do: super(message, state)

  # The same for a join. This process waits for the channel's answer, and the
  # channel sends the notice before it answers, so it is here by now: close
  # instead of sending the join error.
  @impl true
  def handle_in(message, state) do
    case super(message, state) do
      {:reply, :error, _frame, state} = result ->
        receive do
          :device_check_unavailable -> drop(state)
        after
          0 -> result
        end

      result ->
        result
    end
  end

  # Spread out, so sockets that reconnected together after a restart do not
  # keep querying together.
  defp schedule_recheck do
    with ms when is_integer(ms) <- Config.timeout(:socket_recheck_ms) do
      Process.send_after(self(), :recheck_device, recheck_delay(ms))
    end
  end

  @doc false
  def recheck_delay(ms) do
    spread = div(ms, 5)
    ms - spread + :rand.uniform(2 * spread + 1) - 1
  end

  # 1013, "try again later".
  defp drop(state),
    do: {:stop, {:shutdown, :unavailable}, {1013, "unavailable"}, state}

  channel "device:*", ClaudetteRelayWeb.DeviceChannel
  channel "user:*", ClaudetteRelayWeb.UserChannel
  channel "team:*", ClaudetteRelayWeb.TeamChannel

  @impl true
  def connect(params, socket, connect_info) do
    case authenticate(params, connect_info[:auth_token]) do
      {:ok, token, account_bin} ->
        {:ok,
         assign(socket,
           account_id: token.account_id,
           account_bin: account_bin,
           device_id: token.device_id,
           family_id: token.family_id
         )}

      {:error, _code} = error ->
        error
    end
  end

  @doc "The checks of 7.2, in order."
  def authenticate(params, auth_token) do
    with {:ok, token} <- Tokens.authenticate_access(auth_token),
         :ok <- if(is_binary(token.device_id), do: :ok, else: {:error, :token_invalid}),
         {:ok, device_id} <- decode(params["device_id"], 32, :token_invalid),
         :ok <- if(device_id == token.device_id, do: :ok, else: {:error, :token_invalid}),
         :ok <- active(token),
         {:ok, nonce} <- decode(params["nonce"], 32, :nonce_invalid),
         :ok <- consume_nonce(nonce, token),
         {:ok, sig} <- decode(params["sig"], 64, :signature_invalid),
         {:ok, account_bin} <- Encoding.uuid_to_bin(token.account_id),
         :ok <- verify(sig, nonce, account_bin, device_id) do
      {:ok, token, account_bin}
    end
  end

  defp decode(value, len, code) do
    case Encoding.decode_b64(value, len) do
      {:ok, bytes} -> {:ok, bytes}
      :error -> {:error, code}
    end
  end

  defp active(token) do
    case Devices.active_device(token.device_id) do
      %{account_id: account_id} when account_id == token.account_id -> :ok
      _ -> {:error, :device_revoked}
    end
  end

  defp consume_nonce(nonce, token) do
    case Nonces.consume("socket", nonce) do
      {:ok, %{token_id: token_id}} when token_id == token.id -> :ok
      _ -> {:error, :nonce_invalid}
    end
  end

  defp verify(sig, nonce, account_bin, device_id) do
    msg = Layouts.socket_auth(Config.origin(), nonce, account_bin, device_id)
    if Keys.verify(msg, sig, device_id), do: :ok, else: {:error, :signature_invalid}
  end

  # Revoking any token of the family closes this socket (5.1, 6.5).
  @impl true
  def id(socket), do: Notify.family_socket_id(socket.assigns.family_id)

  @messages %{
    token_invalid: "The access token is not valid",
    token_expired: "The access token has expired",
    token_revoked: "The access token was revoked",
    device_revoked: "This device is not active",
    nonce_invalid: "The nonce is unknown, expired or used",
    signature_invalid: "The signature does not verify"
  }

  @doc "The websocket `error_handler`: HTTP 403 with the error body of section 16."
  def handle_error(conn, reason) do
    code = if Map.has_key?(@messages, reason), do: reason, else: :token_invalid
    body = Jason.encode!(%{error: %{code: code, message: @messages[code]}})

    conn
    |> Plug.Conn.put_resp_content_type("application/json")
    |> Plug.Conn.send_resp(403, body)
  end
end
