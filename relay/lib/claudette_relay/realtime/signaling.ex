defmodule ClaudetteRelay.Realtime.Signaling do
  @moduledoc """
  Pending connect requests (PROTOCOL.md 8.2 to 8.5), held in one process so
  that each request is answered, cancelled or timed out exactly once.

  Signature and identity checks run in the caller's channel process before it
  calls in; this process only applies the stateful checks (duplicate ids,
  pending and pipe limits, presence) and the lifecycle. State is in-process,
  so a pending request belongs to one relay node.
  """

  use GenServer

  alias ClaudetteRelay.{Config, Pipe}
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelay.Realtime.{DeviceRegistry, Notify}

  def start_link(_opts), do: GenServer.start_link(__MODULE__, nil, name: __MODULE__)

  @doc """
  Registers a checked request. `req` has `request_id` (16 bytes),
  `guest_device`, `guest_account`, `host_device`, `host_account`. Returns
  `:ok` or `{:error, code}`.
  """
  def request(req), do: GenServer.call(__MODULE__, {:request, req})

  @doc """
  Applies a host's verified answer. Returns `{:accepted, req, pipe}`,
  `{:denied, req}` or `{:error, code}`.
  """
  def respond(request_id, host_device, guest_device, decision),
    do: GenServer.call(__MODULE__, {:respond, request_id, host_device, guest_device, decision})

  @doc "The guest withdraws a request. Returns `{:ok, req}` or `{:error, code}`."
  def cancel(request_id, guest_device),
    do: GenServer.call(__MODULE__, {:cancel, request_id, guest_device})

  @impl true
  def init(nil), do: {:ok, %{pending: %{}, monitors: %{}}}

  @impl true
  def handle_call({:request, req}, _from, state) do
    pending = Map.values(state.pending)

    cond do
      Map.has_key?(state.pending, req.request_id) ->
        {:reply, {:error, :invalid_request}, state}

      count(pending, :guest_device, req.guest_device) >= Config.policy(:pending_per_guest_device) or
          count(pending, :host_device, req.host_device) >= Config.policy(:pending_per_host_device) ->
        {:reply, {:error, :too_many_pending}, state}

      not DeviceRegistry.connectable?(req.host_device) ->
        {:reply, {:error, :device_offline}, state}

      Pipe.active_count(req.guest_account) + count(pending, :guest_account, req.guest_account) >=
          Config.policy(:account_max_pipes) ->
        {:reply, {:error, :too_many_pipes}, state}

      true ->
        timer =
          Process.send_after(
            self(),
            {:answer_timeout, req.request_id},
            Config.timeout(:connect_answer_ms)
          )

        refs =
          for device <- [req.guest_device, req.host_device],
              pid <- DeviceRegistry.pids(device),
              do: Process.monitor(pid)

        req = Map.merge(req, %{timer: timer, refs: refs})
        monitors = Map.new(refs, &{&1, req.request_id}) |> Map.merge(state.monitors)

        {:reply, :ok,
         %{state | pending: Map.put(state.pending, req.request_id, req), monitors: monitors}}
    end
  end

  def handle_call({:respond, id, host, guest, decision}, _from, state) do
    case Map.get(state.pending, id) do
      %{host_device: ^host, guest_device: ^guest} = req ->
        state = drop(state, id)

        case decision do
          :accept ->
            {:ok, pipe} =
              Pipe.create(%{
                request_id: id,
                guest_device: req.guest_device,
                guest_account: req.guest_account,
                host_device: req.host_device,
                host_account: req.host_account
              })

            {:reply, {:accepted, req, pipe}, state}

          :deny ->
            {:reply, {:denied, req}, state}
        end

      %{} ->
        {:reply, {:error, :invalid_request}, state}

      nil ->
        {:reply, {:error, :invalid_request}, state}
    end
  end

  def handle_call({:cancel, id, guest}, _from, state) do
    case Map.get(state.pending, id) do
      %{guest_device: ^guest} = req -> {:reply, {:ok, req}, drop(state, id)}
      _ -> {:reply, {:error, :invalid_request}, state}
    end
  end

  @impl true
  def handle_info({:answer_timeout, id}, state) do
    case Map.get(state.pending, id) do
      nil ->
        {:noreply, state}

      req ->
        cancelled(req, "timeout", [req.guest_device, req.host_device])
        {:noreply, drop(state, id)}
    end
  end

  def handle_info({:DOWN, ref, :process, pid, _reason}, state) do
    with {id, monitors} when not is_nil(id) <- Map.pop(state.monitors, ref),
         %{} = req <- Map.get(state.pending, id) do
      state = %{state | monitors: monitors}

      gone =
        Enum.reject([req.guest_device, req.host_device], &DeviceRegistry.online_besides?(&1, pid))

      if gone == [] do
        {:noreply, state}
      else
        others = [req.guest_device, req.host_device] -- gone
        cancelled(req, "peer_offline", others)
        {:noreply, drop(state, id)}
      end
    else
      _ -> {:noreply, %{state | monitors: Map.delete(state.monitors, ref)}}
    end
  end

  defp cancelled(req, reason, devices) do
    payload = %{request_id: Encoding.bin_to_uuid(req.request_id), reason: reason}
    Enum.each(Enum.uniq(devices), &Notify.device(&1, "connect_cancelled", payload))
  end

  defp drop(state, id) do
    case Map.pop(state.pending, id) do
      {nil, _} ->
        state

      {req, pending} ->
        Process.cancel_timer(req.timer)
        Enum.each(req.refs, &Process.demonitor(&1, [:flush]))
        %{state | pending: pending, monitors: Map.drop(state.monitors, req.refs)}
    end
  end

  defp count(pending, key, value), do: Enum.count(pending, &(Map.fetch!(&1, key) == value))
end
