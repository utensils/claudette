defmodule ClaudetteRelay.Pages.ContentHost do
  @moduledoc """
  The content host's settings (PROTOCOL.md 22.2): its origin, the check that
  keeps it off the relay's own host, and the document policy (D5) its pages
  run under.

  `CONTENT_HOST` is a hostname (`pages.example.net`, served as
  `https://pages.example.net`) or a full origin (`http://localhost:4001`, for
  development). The relay refuses to turn `pages` on when that origin is not
  `https` (plain `http` only on a loopback host), has a path, query, user or
  an IPv6 literal, is longer than 255 bytes, or has the relay's own host on
  any port. An IPv4 address is accepted only as a dotted quad: `127.1`,
  `2130706433` and `0x7f000001` are refused, and both hosts are compared in
  canonical form, so another spelling of the relay's address is caught.

  It logs a warning when the two hosts share a registrable domain. The check
  is a heuristic, not the Public Suffix List: two hostnames share a
  registrable domain when their last two labels are equal
  (`relay.example.net` and `pages.example.net`). That misses suffixes such as
  `co.uk` (where it warns for unrelated `a.co.uk` and `b.co.uk`) and skips IP
  addresses and single-label hosts. It only warns; operators SHOULD use a
  separate registrable domain whatever it says.
  """

  require Logger

  alias ClaudetteRelay.Config

  @loopback ["localhost", "127.0.0.1"]
  @max_origin 255

  # D5 (src/documents/csp.rs): the document sandbox. Never add
  # allow-same-origin or allow-forms.
  @sandbox "allow-scripts allow-popups"

  @doc "The sandbox attribute and CSP directive of a page's document (D5)."
  def sandbox, do: @sandbox

  @doc "The `Permissions-Policy` of the document sandbox (D5)."
  def permissions_policy,
    do: "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()"

  @doc "The configured content origin, canonical, or nil when unset or invalid."
  def origin do
    case check() do
      {:ok, origin} -> origin
      {:error, _} -> nil
    end
  end

  @doc "Whether the configured content origin is usable (22.2)."
  def valid?, do: match?({:ok, _}, check())

  @doc """
  Checks the configured content origin against the relay's. Returns
  `{:ok, canonical_origin}` or `{:error, reason}`.
  """
  def check, do: check(settings()[:content_host], Config.origin())

  @doc false
  def check(nil, _relay_origin), do: {:error, :unset}

  def check(value, relay_origin) when is_binary(value) do
    with {:ok, uri} <- parse(value),
         origin = Config.normalize_origin(URI.to_string(%{uri | path: nil})),
         :ok <- if(byte_size(origin) <= @max_origin, do: :ok, else: {:error, :too_long}),
         :ok <- not_relay_host(uri.host, relay_origin) do
      {:ok, origin}
    end
  end

  defp parse(value) do
    value = String.trim(value)
    value = if String.contains?(value, "://"), do: value, else: "https://" <> value

    case URI.new(value) do
      {:ok, %URI{scheme: scheme, host: host, userinfo: nil, query: nil, fragment: nil} = uri}
      when scheme in ["https", "http"] and is_binary(host) and host != "" and
             uri.path in [nil, "", "/"] ->
        host = String.downcase(host)

        cond do
          String.contains?(host, ":") -> {:error, :ipv6_literal}
          not valid_hostname?(host) -> {:error, :invalid}
          numeric_noncanonical?(host) -> {:error, :numeric_host}
          scheme == "http" and host not in @loopback -> {:error, :insecure}
          true -> {:ok, %{uri | host: host}}
        end

      _ ->
        {:error, :invalid}
    end
  end

  defp valid_hostname?(host),
    do: host =~ ~r/\A[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*\z/

  # A host whose last label is all digits or hex (`2130706433`, `0x7f000001`,
  # `127.1`, `0177.0.0.1`) is an IPv4 address in a form other than the dotted
  # quad, or no hostname at all. Only the canonical dotted quad is accepted,
  # so the same-host check below cannot be bypassed by another spelling.
  defp numeric_noncanonical?(host) do
    last = host |> String.split(".") |> List.last()

    last =~ ~r/\A(0x[0-9a-f]*|[0-9]+)\z/ and
      not match?({:ok, _}, :inet.parse_ipv4strict_address(String.to_charlist(host)))
  end

  defp not_relay_host(host, relay_origin) do
    if canonical_host(host) == canonical_host(relay_host(relay_origin)),
      do: {:error, :same_host},
      else: :ok
  end

  # Any IPv4 spelling the resolver would accept, as a dotted quad.
  defp canonical_host(host) do
    case :inet.parse_ipv4_address(String.to_charlist(host)) do
      {:ok, ip} -> ip |> :inet.ntoa() |> to_string()
      _ -> host
    end
  end

  @doc "The content origin's host, or nil (requests for any other `Host` are 404)."
  def host do
    case origin() do
      nil -> nil
      origin -> URI.parse(origin).host
    end
  end

  defp relay_host(relay_origin), do: String.downcase(URI.parse(relay_origin).host || "")

  @doc """
  Whether two hosts share a registrable domain, by the last-two-labels
  heuristic in the module doc. IP addresses and single-label hosts never do.
  """
  def same_registrable_domain?(a, b) do
    case {registrable(a), registrable(b)} do
      {nil, _} -> false
      {_, nil} -> false
      {x, y} -> x == y
    end
  end

  defp registrable(host) do
    host = String.downcase(host)

    cond do
      match?({:ok, _}, :inet.parse_address(String.to_charlist(host))) -> nil
      true -> host |> String.split(".") |> registrable_labels()
    end
  end

  defp registrable_labels(labels) when length(labels) >= 2,
    do: labels |> Enum.take(-2) |> Enum.join(".")

  defp registrable_labels(_), do: nil

  @doc """
  Logs, once at boot, why `pages` is off although switched on, or that the
  content host shares the relay's registrable domain. Never logs a page id.
  """
  def log_config_problems(switched_on?) do
    case check() do
      {:ok, origin} ->
        relay = relay_host(Config.origin())

        if same_registrable_domain?(URI.parse(origin).host, relay) do
          Logger.warning(
            "the content host #{origin} shares a registrable domain with the relay; " <>
              "use a separate domain for pages (PROTOCOL.md 22.2)"
          )
        end

      {:error, reason} when switched_on? ->
        Logger.error("pages is switched on but stays off: #{explain(reason)}")

      {:error, _} ->
        :ok
    end
  end

  defp explain(:unset), do: "CONTENT_HOST is not set"
  defp explain(:same_host), do: "CONTENT_HOST is the relay's own host"
  defp explain(:insecure), do: "CONTENT_HOST must be https (plain http only on localhost)"
  defp explain(:too_long), do: "CONTENT_HOST is longer than 255 bytes"
  defp explain(:ipv6_literal), do: "CONTENT_HOST may not be an IPv6 literal"

  defp explain(:numeric_host),
    do: "CONTENT_HOST may be an IPv4 address only as a dotted quad (a.b.c.d)"

  defp explain(:invalid), do: "CONTENT_HOST is not a hostname or an origin without a path"

  @doc "The CDN hosts pages may load from (`PAGES_CDN_HOSTS`), valid ones only."
  def cdn_hosts do
    settings()
    |> Keyword.get(:cdn_hosts, [])
    |> Enum.filter(&valid_cdn_host?/1)
    |> Enum.uniq()
  end

  # src/documents/settings.rs is_valid_host: lowercase labels, at least one
  # dot, and a top-level label of two or more letters. No scheme, port, path,
  # wildcard, whitespace, `;` or `'` can pass.
  @doc false
  def valid_cdn_host?(host) when is_binary(host) do
    case String.split(host, ".") |> Enum.split(-1) do
      {[_ | _] = head, [tld]} ->
        head_str = Enum.join(head, ".")

        head_str != "" and head_str =~ ~r/\A[a-z0-9.\-]+\z/ and String.length(tld) >= 2 and
          tld =~ ~r/\A[a-z]+\z/

      _ ->
        false
    end
  end

  def valid_cdn_host?(_), do: false

  @doc """
  The document policy (22.2): the D5 header policy
  (`src/documents/csp.rs` `header_policy`) with `frame-ancestors` set to the
  content origin.
  """
  def document_policy, do: document_policy(cdn_hosts(), origin())

  @doc false
  def document_policy(cdn_hosts, frame_ancestor) do
    cdns = Enum.map(cdn_hosts, &("https://" <> &1))
    ancestors = if frame_ancestor, do: frame_ancestor, else: "'none'"

    [
      "default-src 'none'",
      directive("script-src", ["'unsafe-inline'", "'unsafe-eval'"], cdns, []),
      directive("style-src", ["'unsafe-inline'"], cdns, ["https://fonts.googleapis.com"]),
      directive("font-src", ["data:"], cdns, ["https://fonts.gstatic.com"]),
      directive("img-src", ["data:", "blob:"], cdns, []),
      "media-src data: blob:",
      "connect-src 'none'",
      "form-action 'none'",
      "base-uri 'none'",
      "webrtc 'block'",
      "frame-ancestors " <> ancestors,
      "sandbox " <> @sandbox
    ]
    |> Enum.join("; ")
  end

  defp directive(name, sources, cdns, trailing),
    do: Enum.join([name | sources] ++ cdns ++ trailing, " ")

  @doc "Whether the content host is served over https (HSTS is sent then)."
  def https? do
    case origin() do
      "https://" <> _ -> true
      _ -> false
    end
  end

  defp settings, do: Application.get_env(:claudette_relay, :pages, [])
end
