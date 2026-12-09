defmodule ClaudetteRelay.Application do
  # See https://elixir.hexdocs.pm/Application.html
  # for more information on OTP Applications
  @moduledoc false

  use Application

  @impl true
  def start(_type, _args) do
    children = [
      ClaudetteRelayWeb.Telemetry,
      ClaudetteRelay.Repo,
      {DNSCluster, query: Application.get_env(:claudette_relay, :dns_cluster_query) || :ignore},
      {Phoenix.PubSub, name: ClaudetteRelay.PubSub},
      # Start a worker by calling: ClaudetteRelay.Worker.start_link(arg)
      # {ClaudetteRelay.Worker, arg},
      # Start to serve requests, typically the last entry
      ClaudetteRelayWeb.Endpoint
    ]

    # See https://elixir.hexdocs.pm/Supervisor.html
    # for other strategies and supported options
    opts = [strategy: :one_for_one, name: ClaudetteRelay.Supervisor]
    Supervisor.start_link(children, opts)
  end

  # Tell Phoenix to update the endpoint configuration
  # whenever the application is updated.
  @impl true
  def config_change(changed, _new, removed) do
    ClaudetteRelayWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
