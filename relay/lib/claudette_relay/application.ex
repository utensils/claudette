defmodule ClaudetteRelay.Application do
  # See https://elixir.hexdocs.pm/Application.html
  # for more information on OTP Applications
  @moduledoc false

  use Application

  @impl true
  def start(_type, _args) do
    # Before anything that could log the push credentials starts.
    ClaudetteRelay.Push.LogRedaction.install(ClaudetteRelay.Push.Config.secret_fragments())
    ClaudetteRelay.Push.warn_if_unconfigured()
    # With the mailbox on, its storage must be writable before serving.
    ClaudetteRelay.Mailbox.check_storage!()

    children =
      [
        ClaudetteRelayWeb.Telemetry,
        ClaudetteRelay.Repo,
        {Phoenix.PubSub, name: ClaudetteRelay.PubSub},
        ClaudetteRelay.RateLimit,
        ClaudetteRelay.Realtime.DeviceRegistry,
        ClaudetteRelayWeb.Presence
      ] ++
        ClaudetteRelay.Pipe.child_specs() ++
        [ClaudetteRelay.Realtime.Signaling] ++
        ClaudetteRelay.Oidc.child_specs() ++
        ClaudetteRelay.Sweeper.child_specs() ++
        ClaudetteRelay.Push.child_specs() ++
        [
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
