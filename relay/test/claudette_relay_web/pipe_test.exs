defmodule ClaudetteRelayWeb.PipeTest do
  @moduledoc "The blind pipe over real WebSockets (PROTOCOL.md 9): pairing, forwarding, caps, close codes."
  use ClaudetteRelay.RelayCase

  alias ClaudetteRelay.Pipe
  alias ClaudetteRelay.Pipe.Quota

  setup do
    features_on()
    # Enrolled devices: a ticket of a device that is not active is refused.
    %{account_id: guest_account, root: guest} = account_with_root(TestDevice.new("Guest"))
    %{account_id: host_account, root: host} = account_with_root(TestDevice.new("Host"))

    {:ok, pipe} =
      Pipe.create(%{
        request_id: Ecto.UUID.bingenerate(),
        guest_device: guest.ed_pub,
        guest_account: guest_account,
        host_device: host.ed_pub,
        host_account: host_account
      })

    %{
      port: start_listener(),
      pipe: pipe,
      guest: guest,
      host: host,
      guest_account: guest_account,
      host_account: host_account
    }
  end

  defp open(port) do
    {:ok, client, _headers} = WsClient.connect(port, "/pipe/v1")
    client
  end

  defp send_ticket(client, ticket),
    do: WsClient.send_frame(client, {:text, Jason.encode!(%{v: 1, ticket: Encoding.b64(ticket)})})

  defp expect_text(client, expected) do
    {client, {:text, text}} = WsClient.recv_data(client)
    assert Jason.decode!(text) == expected
    client
  end

  defp expect_close(client, code) do
    {client, frame} = WsClient.recv_data(client)
    assert {:close, ^code, _reason} = frame
    client
  end

  # Both ends joined and paired.
  defp paired(ctx) do
    i =
      open(ctx.port)
      |> send_ticket(ctx.pipe.initiator_ticket)
      |> expect_text(%{"status" => "waiting"})

    r = open(ctx.port) |> send_ticket(ctx.pipe.responder_ticket)
    r = expect_text(r, %{"status" => "paired", "pipe_id" => ctx.pipe.pipe_id})
    i = expect_text(i, %{"status" => "paired", "pipe_id" => ctx.pipe.pipe_id})
    {i, r}
  end

  test "forwards binary frames unchanged and in order, both ways", ctx do
    {i, r} = paired(ctx)

    frames = [
      <<>>,
      <<0>>,
      :crypto.strong_rand_bytes(48),
      :crypto.strong_rand_bytes(65_535),
      "not json {"
    ]

    i = Enum.reduce(frames, i, &WsClient.send_frame(&2, {:binary, &1}))

    r =
      Enum.reduce(frames, r, fn expected, r ->
        {r, {:binary, got}} = WsClient.recv_data(r)
        assert got == expected
        r
      end)

    r = WsClient.send_frame(r, {:binary, "reply"})
    {_i, {:binary, "reply"}} = WsClient.recv_data(i)
    WsClient.close(r)
  end

  test "a reader that never drains makes the relay stop reading the sender", ctx do
    put_keyword(:policy, pipe_inflight_bytes: 262_144)
    {i, _r} = paired(ctx)
    frame = :binary.copy(<<7>>, 65_535)

    # The sender writes 32 MiB; the responder's client never reads.
    sender =
      Task.async(fn ->
        Enum.reduce(1..512, i, fn _, i -> WsClient.send_frame(i, {:binary, frame}) end)
      end)

    :timer.sleep(1_500)
    [{server, _}] = Registry.lookup(ClaudetteRelay.Pipe.Index, {:account, ctx.guest_account})
    %{counters: counters, ends: %{responder: responder}} = :sys.get_state(server)

    # Queued in the relay for the responder: at most the limit plus one frame.
    assert :atomics.get(counters, 3) <= 262_144 + 65_535 + 64
    {:message_queue_len, queued} = Process.info(responder, :message_queue_len)
    assert queued <= 8
    # The sender is held back by TCP, not allowed to finish.
    assert Task.yield(sender, 0) == nil
    Task.shutdown(sender, :brutal_kill)
  end

  # Bound on what the relay may hold for one end: the in-flight limit plus
  # one maximum frame with its 64-byte overhead.
  @inflight 262_144
  @slack 65_535 + 64

  test "a flood of empty frames to a drip reader stays bounded", ctx do
    put_keyword(:policy, pipe_inflight_bytes: @inflight)
    {i, r} = paired(ctx)
    tasks = [flood(i, 400), drip(r, :atomics.new(1, []))]

    {max_counter, max_queue} = sample(ctx, 2_000)
    assert max_counter <= @inflight + @slack
    assert max_queue <= div(@inflight + @slack, 64) + 16
    Enum.each(tasks, &Task.shutdown(&1, :brutal_kill))
  end

  test "both ends flooding with drip readers stays bounded", ctx do
    put_keyword(:policy, pipe_inflight_bytes: @inflight)
    {i, r} = paired(ctx)
    got = :atomics.new(2, [])
    tasks = [flood(i, 400), flood(r, 400), drip(i, got, 1), drip(r, got, 2)]

    {max_counter, max_queue} = sample(ctx, 1_500)
    assert max_counter <= @inflight + @slack
    assert max_queue <= div(@inflight + @slack, 64) + 16

    # And no deadlock: frames keep arriving in both directions.
    before = {:atomics.get(got, 1), :atomics.get(got, 2)}
    Process.sleep(500)
    {to_i, to_r} = {:atomics.get(got, 1), :atomics.get(got, 2)}
    assert to_i > elem(before, 0) and to_r > elem(before, 1)
    Enum.each(tasks, &Task.shutdown(&1, :brutal_kill))
  end

  # Both directions full is hard to reach with real sockets, so this drives
  # one end's handler directly: its peer is waiting on it and it is waiting
  # on its peer.
  test "with both directions full, an end writes the peer's queued frames first", ctx do
    max = 1_000
    counters = :atomics.new(4, signed: true)
    pipe = %{role: :initiator, counters: counters, guest_account: ctx.guest_account}
    state = %{phase: :paired, pipe: pipe, peer: self(), closing?: false, inflight_max: max}

    # Ours to the peer (slot 3) over the limit; the peer's to us (slot 4)
    # over half (so the peer may be waiting), with frames queued for us.
    :atomics.put(counters, 3, max + 1)
    :atomics.put(counters, 4, div(max, 2) + 1)

    task =
      Task.async(fn ->
        send(self(), {:pipe_frame, "a"})
        send(self(), {:pipe_frame, "b"})
        result = ClaudetteRelayWeb.PipeSocket.handle_in({"x", opcode: :binary}, state)
        written = receive do: ({:pipe_written, n} -> n), after: (0 -> nil)
        {result, written}
      end)

    # The peer's frames, in order, in one push, before reading anything more;
    # waiting instead would deadlock.
    assert {:ok, {result, written}} = Task.yield(task, 1_000) || Task.shutdown(task)
    assert {:push, [{:binary, "a"}, {:binary, "b"}], _} = result
    assert written == 2 * 64 + 2
    # The new frame itself was forwarded to the peer (this test process).
    assert_received {:pipe_frame, "x"}
  end

  # Sends `batches` writes of 10_000 empty binary frames each. The batch is
  # encoded once: each frame carries its own mask key, so resending the same
  # bytes is valid.
  defp flood(client, batches) do
    Task.async(fn ->
      {_ws, batch} =
        Enum.reduce(1..10_000, {client.ws, []}, fn _, {ws, acc} ->
          {:ok, ws, bytes} = Mint.WebSocket.encode(ws, {:binary, ""})
          {ws, [acc | bytes]}
        end)

      batch = IO.iodata_to_binary(batch)

      Enum.reduce_while(1..batches, client.conn, fn _, conn ->
        case Mint.WebSocket.stream_request_body(conn, client.ref, batch) do
          {:ok, conn} -> {:cont, conn}
          {:error, _conn, _} -> {:halt, nil}
        end
      end)
    end)
  end

  # Every 20 ms, reads what has arrived, counts the frames in slot `slot`
  # of `got` and drops them.
  defp drip(client, got, slot \\ 1) do
    Task.async(fn ->
      Enum.reduce(1..1_000, client, fn _, c ->
        Process.sleep(20)

        case WsClient.recv(%{c | buffer: []}, 20) do
          {c, :timeout} ->
            c

          {c, _frame} ->
            :atomics.add(got, slot, 1 + length(c.buffer))
            c
        end
      end)
    end)
  end

  # The largest in-flight counter and mailbox seen on either end over `ms`.
  defp sample(ctx, ms) do
    [{server, _}] = Registry.lookup(ClaudetteRelay.Pipe.Index, {:account, ctx.guest_account})
    %{counters: counters, ends: ends} = :sys.get_state(server)
    pids = Map.values(ends)
    deadline = System.monotonic_time(:millisecond) + ms

    Stream.repeatedly(fn ->
      Process.sleep(10)

      queues =
        for pid <- pids do
          case Process.info(pid, :message_queue_len) do
            {:message_queue_len, n} -> n
            nil -> 0
          end
        end

      {max(:atomics.get(counters, 3), :atomics.get(counters, 4)), Enum.max(queues)}
    end)
    |> Enum.take_while(fn _ -> System.monotonic_time(:millisecond) < deadline end)
    |> Enum.reduce({0, 0}, fn {c, q}, {mc, mq} -> {max(c, mc), max(q, mq)} end)
  end

  test "pipe upgrades are limited per IP", ctx do
    put_keyword(:rate_limits, pipe_upgrade_ip: {1, 60})
    assert {:ok, _, _} = WsClient.connect(ctx.port, "/pipe/v1")
    assert {:error, 429, _} = WsClient.connect(ctx.port, "/pipe/v1")
  end

  test "unknown fields in the ticket frame are ignored", ctx do
    frame = Jason.encode!(%{v: 1, ticket: Encoding.b64(ctx.pipe.initiator_ticket), future: true})
    open(ctx.port) |> WsClient.send_frame({:text, frame}) |> expect_text(%{"status" => "waiting"})
  end

  test "a ticket is single use", ctx do
    _i =
      open(ctx.port)
      |> send_ticket(ctx.pipe.initiator_ticket)
      |> expect_text(%{"status" => "waiting"})

    open(ctx.port) |> send_ticket(ctx.pipe.initiator_ticket) |> expect_close(4001)
  end

  test "an unknown ticket or a bad first frame is 4001", ctx do
    open(ctx.port) |> send_ticket(:crypto.strong_rand_bytes(32)) |> expect_close(4001)
    open(ctx.port) |> WsClient.send_frame({:binary, "x"}) |> expect_close(4001)
    open(ctx.port) |> WsClient.send_frame({:text, ~s({"v":2,"ticket":"x"})}) |> expect_close(4001)
  end

  test "no ticket within the first-frame window is 4002", ctx do
    put_keyword(:timeouts, pipe_first_frame_ms: 50)
    open(ctx.port) |> expect_close(4002)
  end

  test "the first end waits at most the peer window: 4003", ctx do
    put_keyword(:timeouts, pipe_peer_wait_ms: 50)
    {:ok, pipe} = new_pipe(ctx)

    open(ctx.port)
    |> send_ticket(pipe.initiator_ticket)
    |> expect_text(%{"status" => "waiting"})
    |> expect_close(4003)
  end

  test "when one end leaves, the other gets 4004", ctx do
    {i, r} = paired(ctx)
    WsClient.send_frame(i, {:close, 1000, ""})
    expect_close(r, 4004)
  end

  test "the byte cap closes both ends with 4005", ctx do
    # Each frame is charged its payload plus 64 bytes: 124, then 248.
    put_limits(%{pipe_max_bytes: 200})
    {i, r} = paired(ctx)
    i = WsClient.send_frame(i, {:binary, :binary.copy(<<1>>, 60)})
    {r, {:binary, _}} = WsClient.recv_data(r)
    r = WsClient.send_frame(r, {:binary, :binary.copy(<<2>>, 60)})
    expect_close(r, 4005)
    expect_close(i, 4005)
  end

  test "the time cap closes both ends with 4006", ctx do
    put_limits(%{pipe_max_seconds: 0})
    {:ok, pipe} = new_pipe(ctx)

    i =
      open(ctx.port)
      |> send_ticket(pipe.initiator_ticket)
      |> expect_text(%{"status" => "waiting"})

    r = open(ctx.port) |> send_ticket(pipe.responder_ticket)
    r = expect_text(r, %{"status" => "paired", "pipe_id" => pipe.pipe_id})
    expect_close(r, 4006)
    i |> expect_text(%{"status" => "paired", "pipe_id" => pipe.pipe_id}) |> expect_close(4006)
  end

  test "the daily quota closes the pipe with 4007", ctx do
    put_limits(%{account_daily_pipe_bytes: 100})
    {i, r} = paired(ctx)
    i = WsClient.send_frame(i, {:binary, :binary.copy(<<1>>, 101)})
    expect_close(i, 4007)
    expect_close(r, 4007)
  end

  test "a frame over 65535 bytes is 4008; the peer gets 4004", ctx do
    {i, r} = paired(ctx)
    i = WsClient.send_frame(i, {:binary, :binary.copy(<<1>>, 65_536)})
    expect_close(i, 4008)
    expect_close(r, 4004)
  end

  test "a text frame after paired is 4009", ctx do
    {i, r} = paired(ctx)
    i = WsClient.send_frame(i, {:text, "hello"})
    expect_close(i, 4009)
    expect_close(r, 4004)
  end

  test "a second ticket frame while waiting is 4009", ctx do
    open(ctx.port)
    |> send_ticket(ctx.pipe.initiator_ticket)
    |> expect_text(%{"status" => "waiting"})
    |> send_ticket(ctx.pipe.responder_ticket)
    |> expect_close(4009)
  end

  test "revoking a device closes its pipes with 4010", ctx do
    {i, r} = paired(ctx)
    Pipe.close_device(ctx.host.ed_pub, 4010)
    expect_close(i, 4010)
    expect_close(r, 4010)
  end

  test "a revoke record in the log closes the revoked device's pipes with 4010", ctx do
    acct = Fixtures.account_with_root()
    host = TestDevice.new("Host")
    Fixtures.enrol(acct.account_id, acct.root, host)

    {:ok, pipe} =
      Pipe.create(%{
        request_id: Ecto.UUID.bingenerate(),
        guest_device: acct.root.ed_pub,
        guest_account: acct.account_id,
        host_device: host.ed_pub,
        host_account: acct.account_id
      })

    {i, r} = paired(%{ctx | pipe: pipe})

    {:ok, result} =
      ClaudetteRelay.Devices.append(
        acct.account_id,
        revoke_entry(acct.account_id, acct.root, host)
      )

    ClaudetteRelay.Devices.after_append(acct.account_id, result)
    expect_close(i, 4010)
    expect_close(r, 4010)
  end

  test "an idle pipe closes with 4011", ctx do
    put_keyword(:timeouts, pipe_idle_ms: 100, pipe_idle_check_ms: 20)
    {:ok, pipe} = new_pipe(ctx)

    i =
      open(ctx.port)
      |> send_ticket(pipe.initiator_ticket)
      |> expect_text(%{"status" => "waiting"})

    r =
      open(ctx.port)
      |> send_ticket(pipe.responder_ticket)
      |> expect_text(%{"status" => "paired", "pipe_id" => pipe.pipe_id})

    expect_close(r, 4011)
    i |> expect_text(%{"status" => "paired", "pipe_id" => pipe.pipe_id}) |> expect_close(4011)
  end

  test "a ping is answered by the relay and not forwarded", ctx do
    {i, r} = paired(ctx)
    i = WsClient.send_frame(i, {:ping, "p"})
    {_i, {:pong, "p"}} = WsClient.recv(i)
    assert {_r, result} = WsClient.recv(r, 200)
    assert result == :timeout, inspect(result)
  end

  test "bytes are charged to the guest's account only, both directions", ctx do
    {i, r} = paired(ctx)
    i = WsClient.send_frame(i, {:binary, :binary.copy(<<1>>, 10)})
    {r, _} = WsClient.recv_data(r)
    r = WsClient.send_frame(r, {:binary, :binary.copy(<<2>>, 7)})
    {_i, _} = WsClient.recv_data(i)

    # 10 + 7 payload bytes, plus 64 per frame.
    assert Quota.today(ctx.guest_account) == 17 + 2 * 64
    assert Quota.today(ctx.host_account) == 0
    assert Pipe.active_count(ctx.guest_account) == 1
    assert Pipe.active_count(ctx.host_account) == 0
    WsClient.close(r)
  end

  test "the second end is refused once the tickets have expired", ctx do
    put_keyword(:timeouts, pipe_ticket_ms: 500, pipe_peer_wait_ms: 5_000)
    {:ok, pipe} = new_pipe(ctx)

    _i =
      open(ctx.port)
      |> send_ticket(pipe.initiator_ticket)
      |> expect_text(%{"status" => "waiting"})

    :timer.sleep(700)
    open(ctx.port) |> send_ticket(pipe.responder_ticket) |> expect_close(4001)
  end

  test "an unclaimed pipe goes away when its tickets expire", ctx do
    put_keyword(:timeouts, pipe_ticket_ms: 300)
    {:ok, _pipe} = new_pipe(ctx)
    assert Pipe.active_count(ctx.guest_account) == 2
    eventually(fn -> Pipe.active_count(ctx.guest_account) == 1 end)
  end

  test "with the pipe feature off, the endpoint refuses", ctx do
    put_env(:features, %{
      Map.new(ClaudetteRelay.Capabilities.features(), &{&1, true})
      | pipe: false
    })

    assert {:error, 404, _} = WsClient.connect(ctx.port, "/pipe/v1")
  end

  defp new_pipe(ctx) do
    Pipe.create(%{
      request_id: Ecto.UUID.bingenerate(),
      guest_device: ctx.guest.ed_pub,
      guest_account: ctx.guest_account,
      host_device: ctx.host.ed_pub,
      host_account: ctx.host_account
    })
  end
end
