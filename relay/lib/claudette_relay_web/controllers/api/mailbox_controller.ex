defmodule ClaudetteRelayWeb.API.MailboxController do
  @moduledoc """
  The mailbox endpoints (PROTOCOL.md 21.6). While `mailbox` is off each
  answers `404 feature_disabled`, before any token check (D88; the router's
  `Plugs.Feature`). Otherwise each needs a device-bound token of an active
  device. Items travel as
  `application/vnd.claudette.mailbox-item` bodies, never as JSON.

  Nothing here logs an item's bytes, header fields or the recipients.
  """
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Mailbox, RateLimit}
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelayWeb.Errors

  @content_type "application/vnd.claudette.mailbox-item"

  plug :device_bound
  # A post checks its device in the order of 21.6, inside Mailbox.post/3.
  plug :active_device when action != :create
  plug :no_head when action == :show

  # The feature was checked by the router (Plugs.Feature), then the token.
  defp device_bound(conn, _opts) do
    if is_binary(conn.assigns.token.device_id),
      do: conn,
      else: Errors.send_error(conn, :pre_enrolment_only)
  end

  defp active_device(conn, _opts) do
    token = conn.assigns.token

    if Mailbox.active_in?(token.device_id, token.account_id),
      do: conn,
      else: Errors.send_error(conn, :device_revoked)
  end

  # HEAD would run a counted fetch (Plug.Head makes it a GET); refuse it.
  defp no_head(conn, _opts) do
    if conn.private[:claudette_request_method] == "HEAD",
      do: conn |> put_resp_header("allow", "GET") |> Errors.send_error(:invalid_request, 405),
      else: conn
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

    with :ok <- declared_length(conn, Mailbox.max_upload_bytes()),
         :ok <- content_type(conn),
         :ok <- RateLimit.hit(:mailbox_post_account, post_limit_key(ctx)),
         {:ok, body, conn} <- read_chunks(conn, Mailbox.max_upload_bytes(), [], 0),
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

  # 21.6 puts the limit before the device check, which needs the body. A
  # device no longer active counts against itself, not against the account,
  # so it cannot use up the account's posts; it still has a limit, as each
  # post costs an upload.
  defp post_limit_key(ctx) do
    if Mailbox.active_in?(ctx.device_id, ctx.account_id),
      do: ctx.account_id,
      else: {:inactive, ctx.device_id}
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

  # 21.5: a body over the cap is refused before any of it is read, and
  # first of all (21.6 checks the body length first).
  defp declared_length(conn, max) do
    case get_req_header(conn, "content-length") do
      [value] ->
        case Integer.parse(value) do
          {n, ""} when n > max -> {:error, :item_too_large}
          _ -> :ok
        end

      _ ->
        :ok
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
