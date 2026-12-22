defmodule ClaudetteRelayWeb.Content.Headers do
  @moduledoc """
  The headers every content-host response carries (PROTOCOL.md 22.2), set
  just before sending so that error pages, redirects and 404s get them too:

    * `X-Robots-Tag`, `Referrer-Policy`, `X-Content-Type-Options`,
      `Cache-Control`, `Cross-Origin-Resource-Policy` and the document
      sandbox's `Permissions-Policy`;
    * `Strict-Transport-Security` when the content origin is `https`;
    * `Content-Security-Policy: default-src 'none'` unless the response set
      its own.

  Any `Set-Cookie` is removed, and no request cookie is ever read.

  Each request is logged as its method, the kind of path (`page`, `doc`,
  `reader`, ...), the status and the time taken: never the path, which
  carries a page id (22.1).
  """

  @behaviour Plug

  import Plug.Conn

  require Logger

  alias ClaudetteRelay.Pages.ContentHost

  @not_found_policy "default-src 'none'"

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    start = System.monotonic_time()

    conn
    |> put_private(:content_kind, "other")
    |> register_before_send(fn conn ->
      conn = put_headers(conn)
      log(conn, start)
      conn
    end)
  end

  @doc "Adds the 22.2 headers to `conn`'s response."
  def put_headers(conn) do
    conn =
      conn
      |> delete_resp_header("set-cookie")
      |> put_resp_header("x-robots-tag", "noindex, nofollow, noarchive")
      |> put_resp_header("referrer-policy", "no-referrer")
      |> put_resp_header("x-content-type-options", "nosniff")
      |> put_resp_header("cache-control", "private, no-store")
      |> put_resp_header("cross-origin-resource-policy", "same-origin")
      |> put_resp_header("permissions-policy", ContentHost.permissions_policy())

    conn =
      if get_resp_header(conn, "content-security-policy") == [],
        do: put_resp_header(conn, "content-security-policy", @not_found_policy),
        else: conn

    if ContentHost.https?(),
      do: put_resp_header(conn, "strict-transport-security", "max-age=31536000"),
      else: conn
  end

  defp log(conn, start) do
    ms = System.convert_time_unit(System.monotonic_time() - start, :native, :millisecond)

    Logger.info(fn ->
      "content #{conn.method} #{conn.private[:content_kind]} #{conn.status} in #{ms}ms"
    end)
  end
end
