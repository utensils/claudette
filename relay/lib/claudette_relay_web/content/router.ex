defmodule ClaudetteRelayWeb.Content.Router do
  @moduledoc """
  Every path the content host serves (PROTOCOL.md 22.2). A plain plug, not a
  Phoenix router, so no route or parameter is ever logged. Anything not
  listed is `404` under `default-src 'none'`.

  For an unknown, expired or unpublished page, or a page of the other mode,
  every page path answers the same `404`; a taken-down page answers `410`
  on every path, its report form included. While `pages` is off every path
  but `/robots.txt` is `404 feature_disabled`.
  """

  @behaviour Plug

  import Plug.Conn

  alias ClaudetteRelay.{Capabilities, Pages, RateLimit}
  alias ClaudetteRelay.Pages.ContentHost
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelayWeb.Content.HTML
  alias ClaudetteRelayWeb.Plugs.ClientIp

  require Logger

  @external_resource reader_path = Path.join([__DIR__, "../../../priv/content/reader.js"])
  @external_resource css_path = Path.join([__DIR__, "../../../priv/content/page.css"])
  @reader_js File.read!(reader_path)
  @page_css File.read!(css_path)

  # A report form submission is small: a reason and at most 2000 bytes of
  # details, percent-encoded.
  @report_body_max 8_192

  @doc "The reader script's bytes, as served."
  def reader_js, do: @reader_js

  @impl true
  def init(opts), do: opts

  # Any crash becomes a fixed 500 sent from the conn that came in, so the
  # before_send hook of Content.Headers still adds the 22.2 headers. The log
  # names only the exception's type: its message or arguments could carry
  # a page id.
  @impl true
  def call(conn, _opts) do
    dispatch(conn)
  catch
    kind, reason ->
      Logger.error("content host request failed: #{crash_type(kind, reason)}")
      conn |> kind("error") |> html(500, HTML.message("Error", "Something went wrong."))
  end

  defp crash_type(:error, reason), do: inspect(Exception.normalize(:error, reason, []).__struct__)
  defp crash_type(kind, _reason), do: Atom.to_string(kind)

  defp dispatch(%Plug.Conn{method: "GET", path_info: ["robots.txt"]} = conn) do
    conn
    |> kind("robots")
    |> put_resp_content_type("text/plain")
    |> send_resp(200, "User-agent: *\nDisallow: /\n")
  end

  defp dispatch(conn) do
    cond do
      not Capabilities.enabled?(:pages) ->
        conn |> kind("disabled") |> html(404, HTML.feature_disabled())

      # 22.2: only requests for the content origin's host are served.
      String.downcase(conn.host || "") != ContentHost.host() ->
        conn |> kind("wrong_host") |> not_found()

      true ->
        route(conn)
    end
  end

  defp route(%Plug.Conn{method: "GET", path_info: ["_", "reader.js"]} = conn) do
    conn
    |> kind("asset")
    |> put_resp_content_type("text/javascript")
    |> send_resp(200, @reader_js)
  end

  defp route(%Plug.Conn{method: "GET", path_info: ["_", "page.css"]} = conn) do
    conn
    |> kind("asset")
    |> put_resp_content_type("text/css")
    |> send_resp(200, @page_css)
  end

  defp route(%Plug.Conn{path_info: [prefix, id | rest]} = conn) when prefix in ["p", "l"] do
    mode = if prefix == "p", do: :public, else: :private_link

    case RateLimit.hit(:content_load_ip, ClientIp.client_ip(conn)) do
      :ok -> page(conn, mode, id, rest)
      {:error, {:rate_limited, retry}} -> rate_limited(conn, retry)
    end
  end

  defp route(conn), do: not_found(conn)

  defp page(conn, mode, id, rest) do
    with {:ok, action} <- action(conn.method, mode, rest),
         {:ok, page_id} <- Encoding.decode_b64(id, 16) do
      conn = kind(conn, Atom.to_string(action))

      case Pages.lookup(page_id, mode) do
        {:live, page} -> serve(conn, action, page, page_path(mode, id))
        :taken_down -> html(conn, 410, HTML.gone(), HTML.frame_policy())
        :not_found -> not_found(conn)
      end
    else
      _ -> not_found(conn)
    end
  end

  defp action("GET", :public, []), do: {:ok, :frame}
  defp action("GET", :public, ["doc"]), do: {:ok, :doc}
  defp action("GET", :private_link, []), do: {:ok, :reader}
  defp action("GET", :private_link, ["blob"]), do: {:ok, :blob}
  defp action("GET", :private_link, ["frame"]), do: {:ok, :shell}
  defp action("GET", _mode, ["report"]), do: {:ok, :report_form}
  defp action("POST", _mode, ["report"]), do: {:ok, :report}
  defp action(_method, _mode, _rest), do: :error

  defp page_path(:public, id), do: "/p/" <> id
  defp page_path(:private_link, id), do: "/l/" <> id

  # 22.3
  defp serve(conn, :frame, page, path) do
    html(conn, 200, HTML.frame(path, Pages.publisher(page), page.expires_at), HTML.frame_policy())
  end

  defp serve(conn, :doc, page, path) do
    case get_req_header(conn, "sec-fetch-dest") do
      # Opened directly: show it inside the publisher frame.
      [dest] when dest != "iframe" ->
        conn |> put_resp_header("location", path) |> send_resp(303, "")

      _ ->
        case Pages.content(page) do
          nil ->
            not_found(conn)

          content ->
            conn
            |> put_resp_header("content-security-policy", ContentHost.document_policy())
            |> put_resp_content_type("text/html")
            |> send_resp(200, content)
        end
    end
  end

  # 22.4
  defp serve(conn, :reader, _page, _path),
    do: html(conn, 200, HTML.reader(), HTML.reader_policy())

  defp serve(conn, :blob, page, _path) do
    case Pages.content(page) do
      nil ->
        not_found(conn)

      blob ->
        conn
        |> put_resp_header("content-type", "application/octet-stream")
        |> send_resp(200, blob)
    end
  end

  defp serve(conn, :shell, _page, _path),
    do: html(conn, 200, HTML.shell(), ContentHost.document_policy())

  # 22.6
  defp serve(conn, :report_form, _page, _path),
    do: html(conn, 200, HTML.report_form(), HTML.frame_policy())

  defp serve(conn, :report, page, _path) do
    cond do
      not same_origin_post?(conn) ->
        html(conn, 403, HTML.message("Not allowed", "Send reports from the report form."))

      true ->
        case RateLimit.hit(:page_report_ip, ClientIp.client_ip(conn)) do
          :ok -> submit_report(conn, page)
          {:error, {:rate_limited, retry}} -> rate_limited(conn, retry)
        end
    end
  end

  # 22.6: a report comes from the content host's own form. A browser that
  # sends Sec-Fetch-Site must say same-origin; otherwise an Origin header,
  # when present, must be the content origin. A client sending neither
  # (no browser) is let through: the rate limit still applies.
  defp same_origin_post?(conn) do
    case get_req_header(conn, "sec-fetch-site") do
      [site] ->
        site == "same-origin"

      _ ->
        case get_req_header(conn, "origin") do
          [] -> true
          [origin] -> origin == ContentHost.origin()
          _ -> false
        end
    end
  end

  defp submit_report(conn, page) do
    mode = ClaudetteRelay.Protocol.PageOp.mode_name(page.mode)

    with {:ok, params, conn} <- read_form(conn),
         reason when is_binary(reason) <- params["reason"],
         details = Map.get(params, "details", ""),
         result when result != {:error, :invalid} <-
           Pages.report(page.page_id, mode, reason, details) do
      case result do
        :ok -> html(conn, 200, HTML.report_thanks(), HTML.frame_policy())
        :taken_down -> html(conn, 410, HTML.gone(), HTML.frame_policy())
        :not_found -> not_found(conn)
      end
    else
      {:error, %Plug.Conn{} = conn} ->
        html(conn, 400, HTML.bad_report(), HTML.frame_policy())

      _ ->
        html(conn, 400, HTML.bad_report(), HTML.frame_policy())
    end
  end

  # The form body, read here (the endpoint has no parsers) and capped.
  defp read_form(conn) do
    with ["application/x-www-form-urlencoded" <> _] <- get_req_header(conn, "content-type"),
         {:ok, body, conn} <- read_body(conn, length: @report_body_max) do
      try do
        {:ok, URI.decode_query(body), conn}
      rescue
        _ -> {:error, conn}
      end
    else
      {:more, _partial, conn} -> {:error, conn}
      {:error, _reason} -> {:error, conn}
      _ -> {:error, conn}
    end
  end

  defp rate_limited(conn, retry) do
    conn
    |> kind("rate_limited")
    |> put_resp_header("retry-after", Integer.to_string(retry))
    |> html(429, HTML.rate_limited(), HTML.frame_policy())
  end

  defp not_found(conn), do: html(conn, 404, HTML.not_found())

  defp html(conn, status, body, policy \\ "default-src 'none'") do
    conn
    |> put_resp_header("content-security-policy", policy)
    |> put_resp_content_type("text/html")
    |> send_resp(status, body)
  end

  defp kind(conn, kind), do: put_private(conn, :content_kind, kind)
end
