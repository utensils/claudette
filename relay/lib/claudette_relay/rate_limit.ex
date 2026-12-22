defmodule ClaudetteRelay.RateLimit do
  @moduledoc """
  In-process fixed-window rate limiter (PROTOCOL.md section 15).

  Counters live in a public ETS table on this node, so the limits are per
  node: a cluster of N relays allows up to N times each limit. Limits come
  from the `:rate_limits` config as `{count, window_seconds}`.
  """

  use GenServer

  alias ClaudetteRelay.Config

  @table __MODULE__
  @sweep_ms 60_000

  def start_link(_opts), do: GenServer.start_link(__MODULE__, nil, name: __MODULE__)

  @doc """
  Counts one call against limit `name` for `key`. Returns `:ok`, or
  `{:error, {:rate_limited, retry_after_seconds}}` when over the limit.
  """
  def hit(name, key) do
    {limit, window} = Config.rate_limit(name)
    now = System.system_time(:second)
    window_start = now - rem(now, window)

    count =
      :ets.update_counter(
        @table,
        {name, key, window_start},
        1,
        {{name, key, window_start}, 0, window_start + window}
      )

    if count > limit,
      do: {:error, {:rate_limited, max(window_start + window - now, 1)}},
      else: :ok
  end

  @doc "Checks several limits in order, counting each until one fails."
  def hit_all(pairs) do
    Enum.reduce_while(pairs, :ok, fn {name, key}, :ok ->
      case hit(name, key) do
        :ok -> {:cont, :ok}
        error -> {:halt, error}
      end
    end)
  end

  @doc """
  Failed invite or enrolment codes (15): after the limit, the IP is blocked
  for `failed_code_block_s`.
  """
  def code_failed(ip) do
    case hit(:failed_codes_ip, ip) do
      :ok ->
        :ok

      {:error, _} ->
        until = System.system_time(:second) + Config.failed_code_block_s()
        :ets.insert(@table, {{:blocked, ip}, 0, until})
        :ok
    end
  end

  @doc "Whether `ip` is blocked for failed codes. Returns `:ok` or a rate-limit error."
  def code_block(ip) do
    now = System.system_time(:second)

    case :ets.lookup(@table, {:blocked, ip}) do
      [{_, _, until}] when until > now -> {:error, {:rate_limited, until - now}}
      _ -> :ok
    end
  end

  @doc "Clears every counter. Tests only."
  def reset, do: :ets.delete_all_objects(@table)

  @impl true
  def init(nil) do
    :ets.new(@table, [:named_table, :public, :set, write_concurrency: true])
    Process.send_after(self(), :sweep, @sweep_ms)
    {:ok, nil}
  end

  @impl true
  def handle_info(:sweep, state) do
    now = System.system_time(:second)
    :ets.select_delete(@table, [{{:_, :_, :"$1"}, [{:"=<", :"$1", now}], [true]}])
    Process.send_after(self(), :sweep, @sweep_ms)
    {:noreply, state}
  end
end
