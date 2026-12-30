defmodule ClaudetteRelay.Pipe.Server do
  @moduledoc """
  One pipe (PROTOCOL.md 9.1 to 9.3): holds the two ticket hashes, pairs the
  two ends, and enforces the timers. Frames flow directly between the two end
  processes; this process only coordinates.

  Lifecycle: tickets expire after `pipe_ticket_ms`; the first end waits at
  most `pipe_peer_wait_ms` for the second (`4003`); once paired, the pipe
  lives at most `pipe_max_seconds` (`4006`) and closes after `pipe_idle_ms`
  without a binary frame (`4011`). When one end goes away, the other gets
  `4004`. The process exits when the pipe is done, so nothing outlives it.
  """

  use GenServer, restart: :temporary

  alias ClaudetteRelay.Config

  @index ClaudetteRelay.Pipe.Index

  def start_link(args), do: GenServer.start_link(__MODULE__, args)

  @doc false
  def claim(pid, hash, end_pid) do
    GenServer.call(pid, {:claim, hash, end_pid})
  catch
    :exit, _ -> :error
  end

  @doc "Closes both ends with `code`."
  def close_all(pid, code), do: GenServer.cast(pid, {:close_all, code})

  @doc "This end is closing: the other end gets `4004` and the pipe ends."
  def leave(pid, end_pid), do: GenServer.cast(pid, {:leave, end_pid})

  @impl true
  def init(args) do
    Registry.register(@index, {:account, args.guest_account}, nil)
    Registry.register(@index, {:device, args.guest_device}, nil)
    Registry.register(@index, {:device, args.host_device}, nil)
    for hash <- Map.keys(args.tickets), do: Registry.register(@index, {:ticket, hash}, nil)

    ticket_ms = Config.timeout(:pipe_ticket_ms)
    Process.send_after(self(), :tickets_expired, ticket_ms)

    {:ok,
     %{
       pipe_id: args.pipe_id,
       guest_account: args.guest_account,
       tickets: args.tickets,
       devices: %{initiator: args.guest_device, responder: args.host_device},
       tickets_expire_at: now_ms() + ticket_ms,
       ends: %{},
       counters: :atomics.new(4, signed: true),
       paired?: false
     }}
  end

  @impl true
  def handle_call({:claim, hash, end_pid}, _from, state) do
    case Map.pop(state.tickets, hash) do
      {nil, _} ->
        {:reply, :error, state}

      {{role, _device}, tickets} ->
        Registry.unregister(@index, {:ticket, hash})
        state = %{state | tickets: tickets}

        if now_ms() >= state.tickets_expire_at do
          {:reply, :error, state}
        else
          Process.monitor(end_pid)
          ends = Map.put(state.ends, role, end_pid)
          state = %{state | ends: ends}
          pipe = pipe_info(state, role)

          case ends do
            %{initiator: i, responder: r} ->
              peer = if role == :initiator, do: r, else: i
              send(peer, {:pipe_paired, end_pid})
              :atomics.put(state.counters, 2, now_ms())
              Process.send_after(self(), :time_cap, Config.limit(:pipe_max_seconds) * 1000)
              Process.send_after(self(), :idle_check, Config.timeout(:pipe_idle_check_ms))
              {:reply, {:ok, :paired, Map.put(pipe, :peer, peer)}, %{state | paired?: true}}

            _ ->
              Process.send_after(self(), :peer_timeout, Config.timeout(:pipe_peer_wait_ms))
              {:reply, {:ok, :waiting, pipe}, state}
          end
        end
    end
  end

  @impl true
  def handle_cast({:close_all, code}, state), do: close_and_stop(state, code)
  def handle_cast({:leave, pid}, state), do: peer_gone(state, pid)

  @impl true
  def handle_info(:tickets_expired, %{ends: ends} = state) when map_size(ends) == 0,
    do: {:stop, :normal, state}

  def handle_info(:tickets_expired, state) do
    # Unclaimed tickets are dead now; an end already waiting keeps its timer.
    for hash <- Map.keys(state.tickets), do: Registry.unregister(@index, {:ticket, hash})
    {:noreply, %{state | tickets: %{}}}
  end

  def handle_info(:peer_timeout, %{paired?: false} = state), do: close_and_stop(state, 4003)
  def handle_info(:peer_timeout, state), do: {:noreply, state}

  def handle_info(:time_cap, state), do: close_and_stop(state, 4006)

  def handle_info(:idle_check, state) do
    if now_ms() - :atomics.get(state.counters, 2) >= Config.timeout(:pipe_idle_ms) do
      close_and_stop(state, 4011)
    else
      Process.send_after(self(), :idle_check, Config.timeout(:pipe_idle_check_ms))
      {:noreply, state}
    end
  end

  # One end went away, for any reason: the other end gets peer_closed.
  def handle_info({:DOWN, _ref, :process, pid, _reason}, state), do: peer_gone(state, pid)

  defp peer_gone(state, pid) do
    for {_role, p} <- state.ends, p != pid, do: send(p, {:pipe_close, 4004})
    {:stop, :normal, state}
  end

  defp close_and_stop(state, code) do
    Enum.each(state.ends, fn {_role, pid} -> send(pid, {:pipe_close, code}) end)
    {:stop, :normal, state}
  end

  defp pipe_info(state, role),
    do: %{
      pipe_id: state.pipe_id,
      role: role,
      # The devices of the ends here so far, this one included.
      devices: state.devices |> Map.take(Map.keys(state.ends)) |> Map.values(),
      server: self(),
      counters: state.counters,
      guest_account: state.guest_account
    }

  defp now_ms, do: System.monotonic_time(:millisecond)
end
