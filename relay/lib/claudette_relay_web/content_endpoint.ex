defmodule ClaudetteRelayWeb.ContentEndpoint do
  @moduledoc """
  The content host (PROTOCOL.md 22.2): a second endpoint, on its own origin
  (`CONTENT_HOST`), that serves public pages, private-link readers and their
  assets, and nothing else.

  It has no session, no cookies, no CSRF pipeline, no body parsers, no
  socket and no `Plug.Telemetry`: Phoenix's request log names the path, and
  every path here carries a page id, which is a secret (22.1).
  `ClaudetteRelayWeb.Content.Headers` adds the headers of 22.2 to every
  response and logs each request without its path.
  """
  use Phoenix.Endpoint, otp_app: :claudette_relay

  plug ClaudetteRelayWeb.Content.Headers
  plug Plug.Head
  plug ClaudetteRelayWeb.Content.Router
end
