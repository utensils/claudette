defmodule ClaudetteRelay.Pipe.Quota do
  @moduledoc """
  Per-account pipe bytes per UTC day (PROTOCOL.md 9.2), in a public ETS
  table on this node. Old days are swept hourly.
  """

  use GenServer

  @table __MODULE__
  @sweep_ms 3_600_000

  def start_link(_opts), do: GenServer.start_link(__MODULE__, nil, name: __MODULE__)

  @doc "Adds `bytes` to the account's total for today and returns the new total."
  def add(account_id, bytes) do
    key = {account_id, Date.utc_today()}
    :ets.update_counter(@table, key, bytes, {key, 0})
  end

  @doc "The account's total for today."
  def today(account_id) do
    case :ets.lookup(@table, {account_id, Date.utc_today()}) do
      [{_, total}] -> total
      [] -> 0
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
    today = Date.utc_today()
    :ets.select_delete(@table, [{{{:_, :"$1"}, :_}, [{:"/=", :"$1", {:const, today}}], [true]}])
    Process.send_after(self(), :sweep, @sweep_ms)
    {:noreply, state}
  end
end
