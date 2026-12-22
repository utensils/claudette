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

    # The content host (PROTOCOL.md 22.2), on its own port and origin:
    # only when pages is switched on with a CONTENT_HOST.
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
        ] ++
        ClaudetteRelayWeb.ContentEndpoint.child_specs()

    # See https://elixir.hexdocs.pm/Supervisor.html
    # for other strategies and supported options
    opts = [strategy: :one_for_one, name: ClaudetteRelay.Supervisor]

    with {:ok, pid} <- Supervisor.start_link(children, opts) do
      # 22.2: why pages stays off although switched on, or a shared domain.
      # After the endpoint has started: the relay origin may come from it.
      ClaudetteRelay.Pages.ContentHost.log_config_problems(
        Map.get(Application.get_env(:claudette_relay, :features, %{}), :pages, false)
      )

      {:ok, pid}
    end
  end

  # Tell Phoenix to update the endpoint configuration
  # whenever the application is updated.
  @impl true
  def config_change(changed, _new, removed) do
    ClaudetteRelayWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
