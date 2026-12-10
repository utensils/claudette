defmodule ClaudetteRelayWeb.API.PageController do
  @moduledoc """
  `POST /api/v1/pages` (publish, republish and unpublish) and
  `GET /api/v1/pages` (PROTOCOL.md 22.5).

  The page id travels only inside the signed binary body, so it never
  appears in a path or in the request log. The body is refused by its length
  before it is read.
  """
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Config, Pages, RateLimit}
  alias ClaudetteRelayWeb.Errors

  @content_type "application/vnd.claudette.page-op"
  # Framing, page_op and signature on top of the content (22.5).
  @overhead 65_536

  def publish(conn, _params) do
    # When the headers arrived, for the issued_at check (22.5).
    received_ms = System.system_time(:millisecond)
    token = conn.assigns.token
    max = Config.limit(:page_max_bytes) + @overhead

    with :ok <- device_bound(token),
         :ok <- RateLimit.hit(:pages_post_account, token.account_id),
         :ok <- declared_length(conn, max),
         :ok <- content_type(conn),
         {:ok, body, conn} <- read_all(conn, max),
         {:ok, response} <- Pages.apply_upload(token, body, received_ms) do
      json(conn, response)
    else
      {:error, %Plug.Conn{} = conn, code} -> Errors.send_error(conn, code)
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  def index(conn, _params) do
    token = conn.assigns.token

    with :ok <- device_bound(token),
         :ok <- RateLimit.hit(:pages_list_device, token.device_id) do
      json(conn, %{pages: Pages.list(token.account_id)})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  defp device_bound(%{device_id: nil}), do: {:error, :pre_enrolment_only}
  defp device_bound(_token), do: :ok

  defp declared_length(conn, max) do
    case get_req_header(conn, "content-length") do
      [value] ->
        case Integer.parse(value) do
          {n, ""} when n > max -> {:error, :page_too_large}
          {n, ""} when n >= 0 -> :ok
          _ -> {:error, :invalid_request}
        end

      _ ->
        :ok
    end
  end

  defp content_type(conn) do
    case get_req_header(conn, "content-type") do
      [@content_type <> rest] when rest == "" or binary_part(rest, 0, 1) == ";" -> :ok
      _ -> {:error, :invalid_request}
    end
  end

  # Reads at most `max` bytes; a longer body is page_too_large.
  defp read_all(conn, max) do
    case read_body(conn, length: max, read_length: 1_048_576) do
      {:ok, body, conn} -> {:ok, body, conn}
      {:more, _partial, conn} -> {:error, conn, :page_too_large}
      {:error, _} -> {:error, conn, :invalid_request}
    end
  end
end
