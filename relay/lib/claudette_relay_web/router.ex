defmodule ClaudetteRelayWeb.Router do
  use ClaudetteRelayWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
    plug ClaudetteRelayWeb.Plugs.ClientIp
  end

  pipeline :bearer do
    plug ClaudetteRelayWeb.Plugs.Bearer
  end

  # The mailbox (21.6) answers JSON and binary items, so it does not use
  # :api's JSON-only Accept check. The feature is checked before the token
  # (D88), so a disabled mailbox answers feature_disabled with or without one.
  # MailboxController checks the device itself, on every action.
  pipeline :mailbox do
    plug ClaudetteRelayWeb.Plugs.ClientIp
    plug ClaudetteRelayWeb.Plugs.Feature, :mailbox
    plug ClaudetteRelayWeb.Plugs.Bearer, device_check: :action
  end

  pipeline :browser do
    plug :accepts, ["html"]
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

  # Protocol version 1 (relay/PROTOCOL.md). No token.
  scope "/api/v1", ClaudetteRelayWeb.API do
    pipe_through :api

    post "/login/invite", LoginController, :invite
    post "/login/oidc", LoginController, :oidc_start
    post "/login/poll", LoginController, :poll
    post "/tokens/refresh", TokenController, :refresh
    post "/tokens/nonce", TokenController, :nonce
    post "/tokens/device", TokenController, :device
    post "/enrolments/redeem", EnrolmentController, :redeem
    post "/enrolments/poll", EnrolmentController, :poll
  end

  # Version 1, bearer token (pre-enrolment or device-bound; each action checks).
  scope "/api/v1", ClaudetteRelayWeb.API do
    pipe_through [:api, :bearer]

    get "/account", AccountController, :show
    post "/devices/root", DeviceController, :root
    post "/enrolments", EnrolmentController, :create
    post "/tokens/revoke", TokenController, :revoke
    post "/socket/nonce", SocketController, :nonce
  end

  # Phase 3 mailbox (21.6): `mailbox` on, then a device-bound token.
  scope "/api/v1/mailbox", ClaudetteRelayWeb.API do
    pipe_through :mailbox

    post "/items", MailboxController, :create
    get "/items", MailboxController, :index
    get "/items/:item_id", MailboxController, :show
    post "/items/:item_id/ack", MailboxController, :ack
    delete "/items/:item_id", MailboxController, :delete
    get "/sent", MailboxController, :sent
  end

  # Pages (22.5, D88): feature_disabled first, before the Accept and token
  # checks, so it is the answer whatever the request sends.
  pipeline :pages do
    plug ClaudetteRelayWeb.Plugs.Feature, :pages
  end

  scope "/api/v1", ClaudetteRelayWeb.API do
    pipe_through [:pages, :api, :bearer]

    get "/pages", PageController, :index
    post "/pages", PageController, :publish
  end

  scope "/api", ClaudetteRelayWeb.API do
    pipe_through :api

    match :*, "/*path", FallbackController, :not_found
  end

  # The blind pipe: a plain binary WebSocket, outside Channels (9.1).
  scope "/pipe", ClaudetteRelayWeb do
    get "/v1", PipeController, :upgrade
  end

  # Development only (never compiled into a release): what the push test
  # sender recorded, for the end-to-end harness (scripts/relay-e2e.sh).
  if Application.compile_env(:claudette_relay, :dev_routes) do
    scope "/dev", ClaudetteRelayWeb do
      pipe_through :api

      get "/push/deliveries", DevPushController, :index
    end
  end

  # Browser pages: OIDC sign-in (5.3), the enrolment QR landing page (6.4)
  # and team invite links (12.3).
  scope "/", ClaudetteRelayWeb do
    pipe_through :browser

    get "/login/oidc/callback", OidcController, :callback
    get "/login/oidc/:login_id", OidcController, :open
    post "/login/oidc/:login_id/approve", OidcController, :approve
    post "/login/oidc/:login_id/cancel", OidcController, :cancel
    get "/enrol", EnrolPageController, :show
    get "/i/:invite_id", InvitePageController, :show
  end
end
