defmodule ClaudetteRelay.Config do
  @moduledoc """
  Runtime settings, read on every call so tests and operators can change them
  (see `config/config.exs` for the defaults and their PROTOCOL.md sections).
  """

  @app :claudette_relay

  @doc """
  The relay origin (PROTOCOL.md 2.4): scheme, lowercase host, and the port only
  when it is not the scheme's default. Never derived from a request's Host.
  """
  def origin do
    case Application.get_env(@app, :relay_origin) do
      nil -> normalize_origin(ClaudetteRelayWeb.Endpoint.url())
      origin -> normalize_origin(origin)
    end
  end

  @doc "Normalises an origin string to `scheme://host[:port]`."
  def normalize_origin(url) do
    uri = URI.parse(url)
    host = String.downcase(uri.host || "")

    default? =
      (uri.scheme == "https" and uri.port == 443) or (uri.scheme == "http" and uri.port == 80)

    if default? or is_nil(uri.port),
      do: "#{uri.scheme}://#{host}",
      else: "#{uri.scheme}://#{host}:#{uri.port}"
  end

  @doc "A lifetime or timeout from `:timeouts`."
  def timeout(key), do: @app |> Application.fetch_env!(:timeouts) |> Keyword.fetch!(key)

  @doc "A count from `:policy`."
  def policy(key), do: @app |> Application.fetch_env!(:policy) |> Keyword.fetch!(key)

  @doc "A `{count, window_seconds}` rate limit from `:rate_limits`."
  def rate_limit(key), do: @app |> Application.fetch_env!(:rate_limits) |> Keyword.fetch!(key)

  @doc "A pipe limit from `:limits` (also served in the capability document)."
  def limit(key), do: @app |> Application.fetch_env!(:limits) |> Map.fetch!(key)

  @doc "The OIDC configuration map, or nil when OIDC is not configured."
  def oidc, do: Application.get_env(@app, :oidc)

  @doc "Seconds an IP stays blocked after too many failed codes."
  def failed_code_block_s, do: Application.fetch_env!(@app, :failed_code_block_s)

  @doc "Trusted reverse proxy addresses, as parsed IP tuples."
  def trusted_proxies, do: Application.get_env(@app, :trusted_proxies, [])
end
