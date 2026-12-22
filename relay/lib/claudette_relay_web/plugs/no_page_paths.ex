defmodule ClaudetteRelayWeb.Plugs.NoPagePaths do
  @moduledoc """
  The relay origin serves no page path (PROTOCOL.md 22.2): `/p/...` and
  `/l/...` answer `404 not_found` here, before the request is logged, so a
  page id sent to the relay origin by mistake never reaches the log (22.1).
  Pages are only ever served by the content host
  (`ClaudetteRelayWeb.ContentEndpoint`).
  """

  @behaviour Plug

  @impl true
  def init(opts), do: opts

  @impl true
  def call(%Plug.Conn{path_info: [prefix | _]} = conn, _opts) when prefix in ["p", "l"],
    do: ClaudetteRelayWeb.Errors.send_error(conn, :not_found)

  def call(conn, _opts), do: conn
end
