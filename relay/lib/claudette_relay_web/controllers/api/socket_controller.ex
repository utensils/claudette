defmodule ClaudetteRelayWeb.API.SocketController do
  @moduledoc "`POST /api/v1/socket/nonce` (PROTOCOL.md 7.2)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Config, Nonces, RateLimit}
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelayWeb.Errors

  def nonce(conn, _params) do
    token = conn.assigns.token

    with :ok <- if(is_binary(token.device_id), do: :ok, else: {:error, :pre_enrolment_only}),
         :ok <- RateLimit.hit(:socket_nonce_device, token.device_id) do
      nonce = Nonces.issue_socket(token.account_id, token.device_id, token.id)
      json(conn, %{nonce: Encoding.b64(nonce), expires_in: Config.timeout(:socket_nonce_ttl_s)})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end
end
