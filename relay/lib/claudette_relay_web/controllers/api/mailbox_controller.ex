defmodule ClaudetteRelayWeb.API.MailboxController do
  @moduledoc """
  The mailbox endpoints (PROTOCOL.md 21.6). Each needs a device-bound token
  and answers `404 feature_disabled` while `mailbox` is off. Items travel as
  `application/vnd.claudette.mailbox-item` bodies, never as JSON.

  Nothing here logs an item's bytes, header fields or the recipients.
  """
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Mailbox, RateLimit}
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelayWeb.Errors

  @content_type "application/vnd.claudette.mailbox-item"

  plug :gate

  # Feature first, then the token's binding (21.6).
  defp gate(conn, _opts) do
    cond do
      not Mailbox.enabled?() -> Errors.send_error(conn, :feature_disabled)
      not is_binary(conn.assigns.token.device_id) -> Errors.send_error(conn, :pre_enrolment_only)
      true -> conn
    end
  end

  defp ctx(conn) do
    token = conn.assigns.token
    {:ok, account_bin} = Encoding.uuid_to_bin(token.account_id)
    %{account_id: token.account_id, account_bin: account_bin, device_id: token.device_id}
  end

  @doc "`POST /api/v1/mailbox/items`."
  def create(conn, _params) do
    # 21.6: `created_at` is checked against the clock when the request's
    # headers arrived, so a slow upload does not count.
    received_ms = System.system_time(:millisecond)
    ctx = ctx(conn)

    with :ok <- content_type(conn),
         :ok <- RateLimit.hit(:mailbox_post_account, ctx.account_id),
         {:ok, body, conn} <- read_item(conn, Mailbox.max_upload_bytes()),
         {:ok, stored} <- Mailbox.post(ctx, body, received_ms) do
      conn |> put_status(201) |> json(stored)
    else
      {:error, {code, device_ids}} when code in [:not_reachable, :mailbox_full] ->
        Errors.send_error_fields(conn, code, %{
          message: devices_message(code, length(device_ids)),
          device_ids: Enum.map(device_ids, &Encoding.b64/1)
        })

      {:error, :quota_exceeded} ->
        Errors.send_error_fields(conn, :quota_exceeded, %{
          message: "The account's stored mailbox items are at the cap"
        })

      {:error, code} ->
        Errors.send_error(conn, code)
    end
  end

  @doc "`GET /api/v1/mailbox/items`: pending items for this device."
  def index(conn, _params) do
    ctx = ctx(conn)

    with :ok <- RateLimit.hit(:mailbox_list_device, ctx.device_id) do
      json(conn, %{items: Mailbox.pending(ctx.device_id)})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  @doc "`GET /api/v1/mailbox/items/:item_id`."
  def show(conn, %{"item_id" => item_id}) do
    ctx = ctx(conn)

    with :ok <- RateLimit.hit(:mailbox_fetch_device, ctx.device_id),
         {:ok, delivery} <- Mailbox.fetch(ctx.device_id, item_id) do
      conn
      |> put_resp_content_type(@content_type, nil)
      |> send_resp(200, delivery)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  @doc "`POST /api/v1/mailbox/items/:item_id/ack`."
  def ack(conn, %{"item_id" => item_id}) do
    ctx = ctx(conn)

    with :ok <- RateLimit.hit(:mailbox_ack_device, ctx.device_id),
         :ok <- Mailbox.ack(ctx.device_id, item_id) do
      json(conn, %{})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  @doc "`DELETE /api/v1/mailbox/items/:item_id`: withdraw."
  def delete(conn, %{"item_id" => item_id}) do
    ctx = ctx(conn)

    with :ok <- RateLimit.hit(:mailbox_withdraw_device, ctx.device_id),
         {:ok, pending} <- Mailbox.withdraw(ctx.account_id, item_id) do
      json(conn, %{pending: pending})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  @doc "`GET /api/v1/mailbox/sent`: the account's stored items, newest first."
  def sent(conn, params) do
    ctx = ctx(conn)

    with :ok <- RateLimit.hit(:mailbox_list_device, ctx.device_id),
         {:ok, page} <- Mailbox.sent(ctx.account_id, params["before"]) do
      json(conn, page)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  defp content_type(conn) do
    case get_req_header(conn, "content-type") do
      [value] ->
        if value |> String.split(";") |> hd() |> String.trim() |> String.downcase() ==
             @content_type,
           do: :ok,
           else: {:error, :invalid_request}

      _ ->
        {:error, :invalid_request}
    end
  end

  # 21.5: a body over the cap is refused before the rest of it is read.
  defp read_item(conn, max) do
    declared =
      case get_req_header(conn, "content-length") do
        [value] -> Integer.parse(value)
        _ -> nil
      end

    case declared do
      {n, ""} when n > max -> {:error, :item_too_large}
      _ -> read_chunks(conn, max, [], 0)
    end
  end

  defp read_chunks(conn, max, acc, size) do
    case read_body(conn, length: min(max - size + 1, 1_048_576), read_length: 1_048_576) do
      {status, chunk, conn} when status in [:ok, :more] ->
        size = size + byte_size(chunk)

        cond do
          size > max -> {:error, :item_too_large}
          status == :ok -> {:ok, IO.iodata_to_binary(Enum.reverse([chunk | acc])), conn}
          true -> read_chunks(conn, max, [chunk | acc], size)
        end

      {:error, _} ->
        {:error, :invalid_request}
    end
  end

  defp devices_message(:not_reachable, 1), do: "1 recipient cannot be addressed"
  defp devices_message(:not_reachable, n), do: "#{n} recipients cannot be addressed"
  defp devices_message(:mailbox_full, 1), do: "1 recipient has too many pending items"
  defp devices_message(:mailbox_full, n), do: "#{n} recipients have too many pending items"
end
