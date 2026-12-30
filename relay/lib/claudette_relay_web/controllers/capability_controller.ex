defmodule ClaudetteRelayWeb.CapabilityController do
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.Capabilities

  def show(conn, _params) do
    conn
    |> put_resp_header("cache-control", "max-age=300")
    |> json(Capabilities.document())
  end
end
