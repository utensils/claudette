defmodule ClaudetteRelayWeb.Plugs.ClientIp do
  @moduledoc """
  The client address for per-IP rate limits, in `conn.assigns.client_ip`.

  `X-Forwarded-For` is trusted only when the socket peer is one of the
  operator's `trusted_proxies` (`RELAY_TRUSTED_PROXIES`). The client is then
  the right-most address in the header that is not itself a trusted proxy.
  Otherwise the socket peer is the client, so a spoofed header changes nothing.
  """

  @behaviour Plug

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts), do: Plug.Conn.assign(conn, :client_ip, client_ip(conn))

  @doc "The rate-limit key for the client: its address, or its /64 for IPv6."
  def client_ip(conn) do
    trusted = ClaudetteRelay.Config.trusted_proxies()

    ip =
      if conn.remote_ip in trusted do
        conn
        |> Plug.Conn.get_req_header("x-forwarded-for")
        |> Enum.flat_map(&String.split(&1, ","))
        |> Enum.map(&parse/1)
        |> Enum.reverse()
        |> Enum.find(conn.remote_ip, &(&1 != nil and &1 not in trusted))
      else
        conn.remote_ip
      end

    key(ip)
  end

  # Rate limits key IPv6 clients on their /64: one host usually holds a whole
  # /64 and could otherwise rotate addresses within it.
  defp key({a, b, c, d, _, _, _, _}),
    do: (:inet.ntoa({a, b, c, d, 0, 0, 0, 0}) |> to_string()) <> "/64"

  defp key(ip), do: ip |> :inet.ntoa() |> to_string()

  defp parse(value) do
    case value |> String.trim() |> String.to_charlist() |> :inet.parse_address() do
      {:ok, ip} -> ip
      _ -> nil
    end
  end
end
