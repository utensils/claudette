defmodule ClaudetteRelay.Realtime do
  @moduledoc """
  Control-channel operations (PROTOCOL.md 7, 8): connect signalling and log
  reads. `ClaudetteRelayWeb.DeviceChannel` calls these with the socket's
  identity `ctx = %{account_id, account_bin, device_id}`; every function
  returns `{:ok, reply}` or `{:error, code}`.

  The relay checks signatures to keep junk out and routes; it never decides
  what a guest may do (B12). Hosts verify everything again.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Accounts, Capabilities, Config, Devices, Pipe, RateLimit, Repo, Teams}
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Realtime.{Notify, Signaling}
  alias ClaudetteRelay.Schemas.RecentConnect

  @doc "8.2: a guest's signed connect request."
  def connect_request(ctx, %{
        "to_device_id" => to,
        "request" => request_b64,
        "signature" => sig_b64
      }) do
    with :ok <- if(Capabilities.enabled?(:pipe), do: :ok, else: {:error, :feature_disabled}),
         {:ok, to_bin} <- Encoding.decode_b64(to, 32) |> ok_or(:invalid_request),
         {:ok, request} <- Encoding.decode_b64(request_b64) |> ok_or(:invalid_request),
         {:ok, sig} <- Encoding.decode_b64(sig_b64, 64) |> ok_or(:invalid_request),
         {:ok, req} <- Layouts.parse_connect_request(request) |> ok_or(:invalid_request),
         :ok <- RateLimit.hit(:connect_request_device, ctx.device_id),
         :ok <-
           check(
             req.guest_device_id == ctx.device_id and req.guest_account_id == ctx.account_bin,
             :invalid_request
           ),
         :ok <-
           check(req.host_device_id == to_bin and req.origin == Config.origin(), :invalid_request),
         :ok <- check(Keys.verify(request, sig, ctx.device_id), :signature_invalid),
         {:ok, host} <- Devices.active_device(to_bin) |> found(:device_offline),
         :ok <- check(reachable?(ctx.account_id, host), :not_reachable),
         :ok <- check(not Pipe.quota_exceeded?(ctx.account_id), :quota_exceeded),
         {:ok, record} <- record_request(req, ctx, host),
         :ok <- register(record, req, ctx, host) do
      request_id = record.request_id
      guest = Accounts.get(ctx.account_id)

      Notify.device(host.device_id, "connect_offer", %{
        request: request_b64,
        signature: sig_b64,
        guest: %{
          account_id: guest.id,
          display_name: guest.display_name,
          head: Devices.head(guest.id)
        }
      })

      {:ok, %{request_id: request_id}}
    end
  end

  def connect_request(_ctx, _payload), do: {:error, :invalid_request}

  # A request id is used once, ever: the record goes in first, and a reused
  # id is refused before anything is registered.
  defp record_request(req, ctx, host) do
    %RecentConnect{
      id: Encoding.new_id(),
      request_id: Encoding.bin_to_uuid(req.request_id),
      guest_account_id: ctx.account_id,
      guest_device_id: ctx.device_id,
      host_account_id: host.account_id,
      host_device_id: host.device_id,
      offered_at: DateTime.utc_now()
    }
    |> Ecto.Changeset.change()
    |> Ecto.Changeset.unique_constraint(:request_id)
    |> Repo.insert()
    |> case do
      {:ok, record} -> {:ok, record}
      {:error, _changeset} -> {:error, :invalid_request}
    end
  end

  # A request signalling refuses (device offline, too many pipes) leaves no
  # record, so it grants no log access (6.6).
  defp register(record, req, ctx, host) do
    result =
      Signaling.request(%{
        request_id: req.request_id,
        guest_device: ctx.device_id,
        guest_account: ctx.account_id,
        host_device: host.device_id,
        host_account: host.account_id
      })

    if result != :ok, do: Repo.delete(record)
    result
  end

  # Devices of the same account reach each other; a member of a team reaches
  # the devices shared with that team (12).
  defp reachable?(guest_account, host),
    do: guest_account == host.account_id or Teams.reachable?(guest_account, host.device_id)

  @doc "8.3, 8.5: a host's signed answer; on accept, the pipe and its tickets."
  def connect_response(ctx, %{
        "request_id" => request_id,
        "response" => response_b64,
        "signature" => sig_b64
      }) do
    with {:ok, id_bin} <- Encoding.uuid_to_bin(request_id) |> ok_or(:invalid_request),
         {:ok, response} <- Encoding.decode_b64(response_b64) |> ok_or(:invalid_request),
         {:ok, sig} <- Encoding.decode_b64(sig_b64, 64) |> ok_or(:invalid_request),
         {:ok, resp} <- Layouts.parse_connect_response(response) |> ok_or(:invalid_request),
         :ok <-
           check(
             resp.request_id == id_bin and resp.host_device_id == ctx.device_id,
             :invalid_request
           ),
         :ok <- check(resp.origin == Config.origin(), :invalid_request),
         :ok <- check(Keys.verify(response, sig, ctx.device_id), :signature_invalid) do
      answer = %{request_id: request_id, response: response_b64, signature: sig_b64}

      case Signaling.respond(id_bin, ctx.device_id, resp.guest_device_id, resp.decision) do
        {:accepted, req, pipe} ->
          Repo.update_all(from(r in RecentConnect, where: r.request_id == ^request_id),
            set: [accepted_at: DateTime.utc_now()]
          )

          Notify.device(req.guest_device, "connect_answer", answer)

          ready = %{
            request_id: request_id,
            pipe_id: pipe.pipe_id,
            url: pipe_url(),
            expires_in: div(Config.timeout(:pipe_ticket_ms), 1000)
          }

          Notify.device(
            req.guest_device,
            "pipe_ready",
            Map.merge(ready, %{ticket: Encoding.b64(pipe.initiator_ticket), role: "initiator"})
          )

          Notify.device(
            req.host_device,
            "pipe_ready",
            Map.merge(ready, %{ticket: Encoding.b64(pipe.responder_ticket), role: "responder"})
          )

          {:ok, %{}}

        {:denied, req} ->
          Notify.device(req.guest_device, "connect_answer", answer)
          {:ok, %{}}

        {:error, _} = error ->
          error
      end
    end
  end

  def connect_response(_ctx, _payload), do: {:error, :invalid_request}

  @doc "The pipe URL clients open (9.1)."
  def pipe_url do
    origin = Config.origin()

    String.replace_prefix(origin, "https://", "wss://")
    |> String.replace_prefix("http://", "ws://")
    |> Kernel.<>("/pipe/v1")
  end

  @doc "8.4: the guest withdraws its request."
  def connect_cancel(ctx, %{"request_id" => request_id}) do
    with {:ok, id_bin} <- Encoding.uuid_to_bin(request_id) |> ok_or(:invalid_request),
         {:ok, req} <- Signaling.cancel(id_bin, ctx.device_id) do
      Notify.device(req.host_device, "connect_cancelled", %{
        request_id: request_id,
        reason: "guest_cancelled"
      })

      {:ok, %{}}
    end
  end

  def connect_cancel(_ctx, _payload), do: {:error, :invalid_request}

  @doc "6.6: reads a log the device may read, paged by `since_seq`."
  def device_log_get(ctx, %{"account_id" => account_id} = payload) do
    since = Map.get(payload, "since_seq", 0)

    with :ok <- check(is_integer(since) and since >= 0, :invalid_request),
         {:ok, _} <- Ecto.UUID.cast(account_id) |> ok_or(:invalid_request),
         :ok <- RateLimit.hit(:device_log_get_device, ctx.device_id),
         :ok <-
           check(Devices.can_read_log?(ctx.account_id, ctx.device_id, account_id), :unauthorized) do
      {:ok,
       %{
         account_id: account_id,
         entries: Devices.entries(account_id, since, Config.policy(:log_page_entries)),
         head: Devices.head(account_id)
       }}
    end
  end

  def device_log_get(_ctx, _payload), do: {:error, :invalid_request}

  defp check(true, _code), do: :ok
  defp check(_, code), do: {:error, code}

  defp found(nil, code), do: {:error, code}
  defp found(value, _code), do: {:ok, value}

  defp ok_or({:ok, _} = ok, _code), do: ok
  defp ok_or(:error, code), do: {:error, code}
end
