defmodule ClaudetteRelay.Push.TestSender do
  @moduledoc """
  A sender that sends nothing (`RELAY_PUSH_ADAPTER=test`, tests, CI and the
  end-to-end harness). It encodes each wake with Pigeon's own encoders, the
  same bytes `PigeonSender` would put on the wire, and keeps them in memory
  for `deliveries/0`. `respond_with/2` scripts a platform answer for a
  token, for example `:unregistered`.

  Never available in production: `config/runtime.exs` refuses the test
  adapter there, and the table only exists where `:push_test_sender` is set.
  """

  @behaviour ClaudetteRelay.Push.Sender

  use GenServer

  @table __MODULE__

  def start_link(_opts), do: GenServer.start_link(__MODULE__, nil, name: __MODULE__)

  @impl GenServer
  def init(nil) do
    :ets.new(@table, [:named_table, :public, :ordered_set])
    {:ok, nil}
  end

  @impl ClaudetteRelay.Push.Sender
  def child_specs(_config), do: []

  @impl ClaudetteRelay.Push.Sender
  def push(notification, reg) do
    delivery =
      encode(notification)
      |> Map.merge(%{platform: reg.platform, token: reg.token, environment: reg.environment})

    :ets.insert(@table, {{:delivery, System.unique_integer([:monotonic])}, delivery})

    case :ets.lookup(@table, {:respond, reg.token}) do
      [{_, response}] -> response
      [] -> :success
    end
  end

  @doc """
  What was sent, oldest first: `%{platform, token, environment, headers, body}`,
  `body` being the exact JSON the platform would receive.
  """
  def deliveries do
    @table
    |> :ets.match({{:delivery, :_}, :"$1"})
    |> List.flatten()
  end

  @doc "Answers the next pushes to `token` with `response` instead of `:success`."
  def respond_with(token, response), do: :ets.insert(@table, {{:respond, token}, response})

  @doc "Forgets every delivery and scripted answer."
  def reset, do: :ets.delete_all_objects(@table)

  @doc "The wire form of a notification: headers and JSON body."
  def encode(%Pigeon.APNS.Notification{} = n) do
    %{
      headers: Pigeon.APNS.Shared.push_headers(nil, n, []),
      body: IO.iodata_to_binary(Pigeon.APNS.Shared.push_payload(nil, n, []))
    }
  end

  def encode(%Pigeon.FCM.Notification{} = n) do
    %{headers: [], body: IO.iodata_to_binary(Pigeon.Encodable.binary_payload(n))}
  end
end
