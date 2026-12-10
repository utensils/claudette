defmodule ClaudetteRelayWeb.PipeController do
  @moduledoc "Upgrades `GET /pipe/v1` to a pipe end (PROTOCOL.md 9.1)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Capabilities, Config, RateLimit}
  alias ClaudetteRelayWeb.Errors
  alias ClaudetteRelayWeb.Plugs.ClientIp

  # Frames between 65_536 bytes and this size get close code 4008 from the
  # pipe itself; larger ones are refused by the WebSocket server (1009).
  @transport_max_frame 1_048_576

  def upgrade(conn, _params) do
    with true <- Capabilities.enabled?(:pipe) || {:error, :feature_disabled},
         :ok <- RateLimit.hit(:pipe_upgrade_ip, ClientIp.client_ip(conn)) do
      conn
      |> WebSockAdapter.upgrade(ClaudetteRelayWeb.PipeSocket, nil,
        # The pipe's own idle timer (4011) closes first; this is a backstop.
        timeout: Config.timeout(:pipe_idle_ms) + 30_000,
        max_frame_size: @transport_max_frame,
        compress: false
      )
      |> halt()
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end
end
