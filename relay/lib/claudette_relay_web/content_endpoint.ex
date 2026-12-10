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

  @doc """
  The endpoint as a child, or none. It listens on `CONTENT_PORT` only when
  `pages` is switched on and `CONTENT_HOST` is set, so a relay without pages
  binds no second port (an upgrade with that port taken still boots, and
  several dev relays do not collide). When it would serve nothing (tests,
  `server: false`) it is started so tests can call it.
  """
  def child_specs do
    features = Application.get_env(:claudette_relay, :features, %{})
    content_host = Application.get_env(:claudette_relay, :pages, [])[:content_host]
    serving? = Phoenix.Endpoint.server?(:claudette_relay, __MODULE__)

    if start?(Map.get(features, :pages, false), content_host, serving?),
      do: [__MODULE__],
      else: []
  end

  @doc false
  def start?(pages_switched_on?, content_host, serving?)
  def start?(_on, _host, false), do: true
  def start?(true, host, true) when is_binary(host) and host != "", do: true
  def start?(_on, _host, _serving), do: false

  plug ClaudetteRelayWeb.Content.Headers
  plug Plug.Head
  # Catches any crash in the router and answers a fixed 500 that still
  # carries the 22.2 headers.
  plug ClaudetteRelayWeb.Content.Router
end
