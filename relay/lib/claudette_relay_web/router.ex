defmodule ClaudetteRelayWeb.Router do
  use ClaudetteRelayWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
  end

  # Unversioned, well-known paths: clients find these without knowing the
  # protocol version.
  scope "/", ClaudetteRelayWeb do
    pipe_through :api

    get "/.well-known/claudette-relay", CapabilityController, :show
  end

  # Outside :api so probes that send no or any Accept header still get an answer.
  scope "/", ClaudetteRelayWeb do
    get "/healthz", HealthController, :show
  end
end
