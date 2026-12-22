defmodule ClaudetteRelayWeb.API.FallbackController do
  @moduledoc "Unknown API paths: `unsupported_version` for any version but v1 (PROTOCOL.md 16)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelayWeb.Errors

  def not_found(conn, %{"path" => ["v1" | _]}), do: Errors.send_error(conn, :not_found)
  def not_found(conn, _params), do: Errors.send_error(conn, :unsupported_version)
end
