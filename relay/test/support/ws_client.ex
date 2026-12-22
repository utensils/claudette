defmodule ClaudetteRelay.WsClient do
  @moduledoc """
  A minimal blocking WebSocket client for tests (Mint.WebSocket, passive
  mode). One client per process; frames are buffered in the struct.
  """

  defstruct [:conn, :ref, :ws, buffer: []]

  @doc """
  Connects to `path` on the test listener. Returns `{:ok, client, headers}`
  on 101, or `{:error, status, body}`.
  """
  def connect(port, path, headers \\ []) do
    {:ok, conn} = Mint.HTTP.connect(:http, "127.0.0.1", port, mode: :passive, protocols: [:http1])
    {:ok, conn, ref} = Mint.WebSocket.upgrade(:ws, conn, path, headers)
    {conn, responses} = recv_response(conn, ref, [])

    status =
      Enum.find_value(responses, fn
        {:status, ^ref, s} -> s
        _ -> nil
      end)

    resp_headers =
      Enum.find_value(responses, [], fn
        {:headers, ^ref, h} -> h
        _ -> nil
      end)

    if status == 101 do
      {:ok, conn, ws} = Mint.WebSocket.new(conn, ref, status, resp_headers, mode: :passive)
      {:ok, %__MODULE__{conn: conn, ref: ref, ws: ws}, resp_headers}
    else
      body = for {:data, ^ref, d} <- responses, into: "", do: d
      Mint.HTTP.close(conn)
      {:error, status, body}
    end
  end

  defp recv_response(conn, ref, acc) do
    {:ok, conn, responses} = Mint.HTTP.recv(conn, 0, 5_000)
    acc = acc ++ responses

    if Enum.any?(acc, &match?({:done, ^ref}, &1)),
      do: {conn, acc},
      else: recv_response(conn, ref, acc)
  end

  @doc "Sends one frame: `{:text, s}`, `{:binary, b}`, `{:ping, b}` or `{:close, code, reason}`."
  def send_frame(%__MODULE__{} = c, frame) do
    {:ok, ws, data} = Mint.WebSocket.encode(c.ws, frame)

    case Mint.WebSocket.stream_request_body(c.conn, c.ref, data) do
      {:ok, conn} -> %{c | conn: conn, ws: ws}
      {:error, conn, _reason} -> %{c | conn: conn, ws: ws}
    end
  end

  @doc """
  Receives the next frame within `timeout` ms. Returns `{client, frame}`,
  `{client, :closed}` when the TCP connection closed, or `{client, :timeout}`.
  """
  def recv(c, timeout \\ 5_000)

  def recv(%__MODULE__{buffer: [frame | rest]} = c, _timeout), do: {%{c | buffer: rest}, frame}

  def recv(%__MODULE__{} = c, timeout) do
    case Mint.WebSocket.recv(c.conn, 0, timeout) do
      {:ok, conn, responses} ->
        {ws, frames} = decode(c.ws, responses)
        recv(%{c | conn: conn, ws: ws, buffer: frames}, timeout)

      {:error, conn, error, []}
      when error == :timeout or error == %Mint.TransportError{reason: :timeout} ->
        {%{c | conn: conn}, :timeout}

      # The close frame and the TCP close can arrive in one read: keep the
      # frames that came with the error, then report the close.
      {:error, conn, _error, responses} ->
        case decode(c.ws, responses) do
          {ws, []} -> {%{c | conn: conn, ws: ws}, :closed}
          {ws, [frame | rest]} -> {%{c | conn: conn, ws: ws, buffer: rest ++ [:closed]}, frame}
        end
    end
  end

  defp decode(ws, responses) do
    Enum.reduce(responses, {ws, []}, fn
      {:data, _ref, data}, {ws, acc} ->
        {:ok, ws, frames} = Mint.WebSocket.decode(ws, data)
        {ws, acc ++ frames}

      _, acc ->
        acc
    end)
  end

  @doc "Receives frames until one that is not a ping or pong."
  def recv_data(c, timeout \\ 5_000) do
    case recv(c, timeout) do
      {c, {:ping, _}} -> recv_data(c, timeout)
      {c, {:pong, _}} -> recv_data(c, timeout)
      other -> other
    end
  end

  @doc "Closes the TCP connection."
  def close(%__MODULE__{conn: conn}), do: Mint.HTTP.close(conn)
end
