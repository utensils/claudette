defmodule ClaudetteRelay.Push.Supervisor do
  @moduledoc """
  Supervises the push senders (Pigeon's dispatchers, Goth) apart from the
  rest of the relay.

  A sender fails for reasons outside the relay: bad credentials, Apple or
  Google unreachable, an OAuth outage. Those children restart here, with a
  high tolerance, and never count against the application supervisor's
  restart limit. If they still fail past it, this supervisor stops for good
  (`restart: :temporary`): push wakes stop (each is then logged as not
  delivered) and pairing, sessions and pipes keep running. Restarting the
  relay starts push again.
  """

  use Supervisor

  @max_restarts 100
  @max_seconds 60

  def start_link(children),
    do: Supervisor.start_link(__MODULE__, children, name: __MODULE__)

  def child_spec(children) do
    %{
      id: __MODULE__,
      start: {__MODULE__, :start_link, [children]},
      type: :supervisor,
      restart: :temporary
    }
  end

  @impl true
  def init(children) do
    Supervisor.init(children,
      strategy: :one_for_one,
      max_restarts: @max_restarts,
      max_seconds: @max_seconds
    )
  end
end
