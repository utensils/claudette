defmodule ClaudetteRelayWeb.PipeSocket do
  @moduledoc """
  One end of the blind pipe, `/pipe/v1` (PROTOCOL.md 9). A plain `WebSock`
  handler, outside Channels (B10).

  Phases: `:auth` (waiting for the one text frame with the ticket, at most
  `pipe_first_frame_ms`), `:waiting` (ticket accepted, peer not here yet),
  `:paired` (binary frames only, forwarded unchanged and in order). Frames are
  sent straight to the peer's process; their bytes are counted, never read.
  """

  @behaviour WebSock

  alias ClaudetteRelay.{Config, Devices, Pipe}
  alias ClaudetteRelay.Pipe.{Quota, Server}
  alias ClaudetteRelay.Protocol.Encoding

  @frame_max 65_535

  # Charged per frame on top of its payload, to the in-flight counter, the
  # byte cap and the daily quota. A queued frame costs the relay more than
  # its payload, so empty and tiny frames must not be free.
  @frame_overhead 64

  @reasons %{
    1000 => "normal",
    4001 => "bad_ticket",
    4002 => "auth_timeout",
    4003 => "peer_timeout",
    4004 => "peer_closed",
    4005 => "byte_cap",
    4006 => "time_cap",
    4007 => "quota_exceeded",
    4008 => "frame_too_large",
    4009 => "protocol_violation",
    4010 => "revoked",
    4011 => "idle"
  }

  @impl true
  def init(_args) do
    Process.send_after(self(), :auth_timeout, Config.timeout(:pipe_first_frame_ms))
    {:ok, %{phase: :auth, pipe: nil, peer: nil, closing?: false}}
  end

  @impl true
  def handle_in({data, opcode: :text}, %{phase: :auth} = state) do
    # Unknown fields are ignored, so later versions can add some.
    with {:ok, %{"v" => 1, "ticket" => ticket}} <- Jason.decode(data),
         {:ok, raw} <- Encoding.decode_b64(ticket, 32),
         {:ok, status, pipe} <- Pipe.claim(raw) do
      Process.monitor(pipe.server)
      state = Map.put(state, :inflight_max, Config.policy(:pipe_inflight_bytes))

      # A revoke closes the device's pipes only as a side effect, which may
      # have failed, so a ticket is not enough. Checked after the claim: a
      # revoke that commits later finds this end registered and closes it. The
      # second end to arrive checks both, as the first may have waited a while.
      cond do
        not Enum.all?(pipe.devices, &Devices.active_device/1) ->
          Server.close_all(pipe.server, 4010)
          stop(4010, state)

        status == :waiting ->
          {:push, {:text, Jason.encode!(%{status: "waiting"})},
           %{state | phase: :waiting, pipe: pipe}}

        status == :paired ->
          {:push, {:text, paired(pipe)}, %{state | phase: :paired, pipe: pipe, peer: pipe.peer}}
      end
    else
      _ -> close(4001, state)
    end
  end

  def handle_in({_data, opcode: :binary}, %{phase: :auth} = state), do: close(4001, state)

  # A second ticket frame, or anything before the peer arrives.
  def handle_in(_frame, %{phase: :waiting} = state), do: close(4009, state)

  def handle_in({_data, opcode: :text}, %{phase: :paired} = state), do: close(4009, state)

  def handle_in({_data, opcode: :binary}, %{closing?: true} = state), do: {:ok, state}

  def handle_in({data, opcode: :binary}, %{phase: :paired, pipe: pipe} = state) do
    size = byte_size(data)
    charge = size + @frame_overhead

    cond do
      size > @frame_max ->
        close(4008, state)

      :atomics.add_get(pipe.counters, 1, charge) > Config.limit(:pipe_max_bytes) ->
        close_all(4005, state)

      Quota.add(pipe.guest_account, charge) > Config.limit(:account_daily_pipe_bytes) ->
        close_all(4007, state)

      true ->
        :atomics.put(pipe.counters, 2, System.monotonic_time(:millisecond))
        :atomics.add(pipe.counters, out_slot(pipe), charge)
        send(state.peer, {:pipe_frame, data})
        await_drain(state)
    end
  end

  # Flow control. Frames sent to the peer's process count as in flight
  # (payload plus `@frame_overhead`) until the peer has written them to its
  # socket. Past `pipe_inflight_bytes`, this process does not return to its
  # socket loop, so it reads nothing more and TCP pushes back on the sender.
  # It resumes once the peer has drained to half the limit.
  #
  # While waiting, the peer may be waiting on us too (both ends sending). The
  # peer waits only while more than half the limit is in flight towards us,
  # so in that case this process writes every frame the peer has queued for
  # it, in one push, without reading more input first. Returns the handler's
  # result.
  defp await_drain(%{pipe: pipe, inflight_max: max} = state) do
    if :atomics.get(pipe.counters, out_slot(pipe)) > max,
      do: wait_drained(state),
      else: {:ok, state}
  end

  defp wait_drained(%{pipe: pipe, inflight_max: max} = state) do
    cond do
      :atomics.get(pipe.counters, out_slot(pipe)) <= div(max, 2) ->
        {:ok, state}

      :atomics.get(pipe.counters, in_slot(pipe)) > div(max, 2) ->
        yield_to_peer(state)

      true ->
        receive do
          :pipe_drained ->
            wait_drained(state)

          # Closes are handled once we return.
          {:pipe_close, _} = message ->
            send(self(), message)
            {:ok, state}

          {:DOWN, _, :process, _, _} = message ->
            send(self(), message)
            {:ok, state}
        after
          100 -> wait_drained(state)
        end
    end
  end

  defp yield_to_peer(state) do
    # Writes already done but not yet counted come off first.
    case collect_written(0) do
      0 ->
        case collect_frames([]) do
          # Counted as in flight to us, but not arrived yet.
          [] ->
            receive do
              {:pipe_frame, data} -> push_frames(collect_frames([data]), state)
            after
              10 -> wait_drained(state)
            end

          frames ->
            push_frames(frames, state)
        end

      written ->
        handle_written(written, state)
        wait_drained(state)
    end
  end

  # Mailbox order is kept: these are the oldest frames from the peer.
  defp push_frames(frames, state) do
    send(self(), {:pipe_written, Enum.reduce(frames, 0, &(charge(&1) + &2))})
    {:push, Enum.map(frames, &{:binary, &1}), state}
  end

  defp collect_written(acc) do
    receive do
      {:pipe_written, n} -> collect_written(acc + n)
    after
      0 -> acc
    end
  end

  defp collect_frames(acc) do
    receive do
      {:pipe_frame, data} -> collect_frames([data | acc])
    after
      0 -> Enum.reverse(acc)
    end
  end

  defp charge(data), do: byte_size(data) + @frame_overhead

  # Slots 3 and 4 of the pipe's counters: bytes in flight from the initiator
  # and from the responder.
  defp out_slot(%{role: :initiator}), do: 3
  defp out_slot(%{role: :responder}), do: 4
  defp in_slot(%{role: :initiator}), do: 4
  defp in_slot(%{role: :responder}), do: 3

  @impl true
  def handle_info({:pipe_frame, data}, state) do
    # Runs after the push below has been written to the socket.
    send(self(), {:pipe_written, charge(data)})
    {:push, {:binary, data}, state}
  end

  def handle_info({:pipe_written, size}, state) do
    handle_written(size, state)
    {:ok, state}
  end

  def handle_info({:pipe_paired, peer}, %{phase: :waiting} = state),
    do: {:push, {:text, paired(state.pipe)}, %{state | phase: :paired, peer: peer}}

  def handle_info({:pipe_close, code}, state), do: stop(code, state)

  def handle_info(:auth_timeout, %{phase: :auth} = state), do: close(4002, state)
  def handle_info(:auth_timeout, state), do: {:ok, state}

  # The pipe's coordinator is gone without telling us: treat it as the peer.
  def handle_info({:DOWN, _ref, :process, _pid, _reason}, state), do: stop(4004, state)

  def handle_info(_message, state), do: {:ok, state}

  @impl true
  def terminate(_reason, _state), do: :ok

  defp handle_written(size, %{pipe: pipe} = state) do
    left = :atomics.sub_get(pipe.counters, in_slot(pipe), size)
    half = div(state.inflight_max, 2)

    # Only on crossing half, so the peer's mailbox gets one message per
    # drain, not one per frame. A waiting peer also re-checks every 100 ms.
    if left <= half and left + size > half and state.peer,
      do: send(state.peer, :pipe_drained)
  end

  defp paired(pipe), do: Jason.encode!(%{status: "paired", pipe_id: pipe.pipe_id})

  # A cap applies to the whole pipe: both ends get the code. Further frames
  # from this end are dropped until the close arrives.
  defp close_all(code, state) do
    Server.close_all(state.pipe.server, code)
    {:ok, %{state | closing?: true}}
  end

  # This end broke the rules. Tell the coordinator now rather than when this
  # process exits: the close handshake can keep it alive for a while, and the
  # peer should not wait on the offender.
  defp close(code, %{pipe: %{server: server}} = state) do
    Server.leave(server, self())
    stop(code, state)
  end

  defp close(code, state), do: stop(code, state)

  defp stop(code, state), do: {:stop, :normal, {code, @reasons[code]}, state}
end
