# This file is responsible for configuring your application
# and its dependencies with the aid of the Config module.
#
# This configuration file is loaded before any dependency and
# is restricted to this project.

# General application configuration
import Config

config :claudette_relay,
  ecto_repos: [ClaudetteRelay.Repo],
  generators: [timestamp_type: :utc_datetime]

# Defaults for the capability document. config/runtime.exs overrides them
# from the environment (RELAY_FEATURE_*, RELAY_*_LIMIT); see relay/README.md.
# A feature switched on here is still reported off until the code implements
# it (ClaudetteRelay.Capabilities).
config :claudette_relay, :features, %{
  pipe: false,
  direct_wss: false,
  iroh: false,
  push: false,
  teams: false,
  oidc: false,
  invite_codes: false
}

config :claudette_relay, :limits, %{
  pipe_max_bytes: 1_073_741_824,
  pipe_max_seconds: 14_400,
  pipe_frame_max_bytes: 65_535,
  account_daily_pipe_bytes: 10_737_418_240
}

# Configure the endpoint
config :claudette_relay, ClaudetteRelayWeb.Endpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [json: ClaudetteRelayWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: ClaudetteRelay.PubSub

# Configure Elixir's Logger
config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id]

# Use Jason for JSON parsing in Phoenix
config :phoenix, :json_library, Jason

# Import environment specific config. This must remain at the bottom
# of this file so it overrides the configuration defined above.
import_config "#{config_env()}.exs"
