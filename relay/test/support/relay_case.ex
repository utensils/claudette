defmodule ClaudetteRelay.RelayCase do
  @moduledoc """
  Integration tests against the relay's contexts, channels and endpoint.

  Not async: the SQL sandbox runs in shared mode so the processes the relay
  starts (channels, pipe ends, the signalling server) see the test's data.
  In-process limiters and quotas are cleared before each test. Tests that
  need a real listener call `start_listener/0`.
  """

  use ExUnit.CaseTemplate

  using do
    quote do
      import Plug.Conn, except: [push: 3]
      import Phoenix.ConnTest, except: [connect: 2, connect: 3]
      import Phoenix.ChannelTest
      import ClaudetteRelay.RelayCase
      import ClaudetteRelay.Fixtures

      alias ClaudetteRelay.{Fixtures, TestDevice, WsClient}
      alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}

      @endpoint ClaudetteRelayWeb.Endpoint
    end
  end

  setup tags do
    ClaudetteRelay.DataCase.setup_sandbox(Map.put(tags, :async, false))
    ClaudetteRelay.RateLimit.reset()
    ClaudetteRelay.Pipe.Quota.reset()
    :ok
  end

  @doc "Starts a Bandit listener for the endpoint on a free loopback port."
  def start_listener do
    pid =
      ExUnit.Callbacks.start_supervised!(
        {Bandit,
         plug: ClaudetteRelayWeb.Endpoint,
         scheme: :http,
         ip: :loopback,
         port: 0,
         startup_log: false},
        id: make_ref()
      )

    {:ok, {_ip, port}} = ThousandIsland.listener_info(pid)
    port
  end

  @doc "Sets an application env key for this test and restores it afterwards."
  def put_env(key, value) do
    previous = Application.get_env(:claudette_relay, key)
    Application.put_env(:claudette_relay, key, value)
    ExUnit.Callbacks.on_exit(fn -> Application.put_env(:claudette_relay, key, previous) end)
  end

  @doc "Overrides some entries of a keyword config (`:timeouts`, `:policy`, `:rate_limits`)."
  def put_keyword(key, overrides) do
    current = Application.fetch_env!(:claudette_relay, key)
    put_env(key, Keyword.merge(current, overrides))
  end

  @doc "Overrides some pipe limits."
  def put_limits(overrides) do
    current = Application.fetch_env!(:claudette_relay, :limits)
    put_env(:limits, Map.merge(current, overrides))
  end

  @doc "Switches every implemented feature on."
  def features_on do
    put_env(:features, Map.new(ClaudetteRelay.Capabilities.features(), &{&1, true}))
  end

  @doc "Waits until `fun` returns truthy, polling every 10 ms, up to `timeout` ms."
  def eventually(fun, timeout \\ 2_000) do
    deadline = System.monotonic_time(:millisecond) + timeout
    do_eventually(fun, deadline)
  end

  defp do_eventually(fun, deadline) do
    cond do
      fun.() ->
        :ok

      System.monotonic_time(:millisecond) > deadline ->
        ExUnit.Assertions.flunk("condition not met in time")

      true ->
        :timer.sleep(10)
        do_eventually(fun, deadline)
    end
  end
end
