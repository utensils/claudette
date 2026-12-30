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

# No query log, in any environment: Ecto logs bound parameters verbatim, and
# the relay writes signatures, signed records and OIDC nonces and verifiers.
# Query timings stay available through telemetry.
config :claudette_relay, ClaudetteRelay.Repo, log: false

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
  invite_codes: false,
  mailbox: false,
  # Phase 3 pages (PROTOCOL.md 22): also needs a valid CONTENT_HOST.
  pages: false
}

config :claudette_relay, :limits, %{
  pipe_max_bytes: 1_073_741_824,
  pipe_max_seconds: 14_400,
  pipe_frame_max_bytes: 65_535,
  account_daily_pipe_bytes: 10_737_418_240,
  # Mailbox (PROTOCOL.md 21.10). The item cap must be a body bucket (a power
  # of two from 64 KiB to 8 MiB) and the expiry at most 30 days; runtime.exs
  # refuses anything else.
  mailbox_item_max_bytes: 8_388_608,
  mailbox_max_recipients: 256,
  mailbox_max_expiry_seconds: 2_592_000,
  mailbox_account_stored_bytes: 268_435_456,
  mailbox_pending_per_device: 500,
  # Pages (PROTOCOL.md 22.7). page_max_expiry_seconds may be lowered, never
  # raised above 30 days.
  page_max_bytes: 8_388_608,
  page_max_expiry_seconds: 2_592_000,
  account_live_pages: 100,
  account_page_bytes: 268_435_456
}

# The relay's canonical origin (PROTOCOL.md 2.4), signed into every device
# structure. nil derives it from the endpoint URL; set RELAY_ORIGIN when the
# public origin differs (for example behind a proxy on a non-default port).
config :claudette_relay, :relay_origin, nil

# Lifetimes and timeouts (PROTOCOL.md section 15). Seconds unless the key ends
# in _ms. Tests shorten some of these.
config :claudette_relay, :timeouts,
  access_ttl_s: 3_600,
  refresh_ttl_s: 5_184_000,
  socket_nonce_ttl_s: 60,
  token_nonce_ttl_s: 60,
  login_ttl_s: 600,
  login_interval_s: 2,
  ticket_device_ttl_s: 600,
  ticket_server_ttl_s: 3_600,
  enrolment_ttl_s: 600,
  clock_skew_s: 120,
  oidc_iat_window_s: 300,
  recent_connect_s: 86_400,
  connect_answer_ms: 30_000,
  pipe_ticket_ms: 60_000,
  pipe_first_frame_ms: 10_000,
  pipe_peer_wait_ms: 30_000,
  pipe_idle_ms: 120_000,
  pipe_idle_check_ms: 5_000,
  # Team invites (12.3): at most this far ahead, and kept this long past
  # expiry so a late redeem still gets invite_expired.
  team_invite_max_ttl_s: 604_800,
  team_invite_grace_s: 86_400,
  # How often an open control socket re-checks that its device is active, give
  # or take a fifth; nil never does (5.1).
  socket_recheck_ms: 300_000,
  # How often expired rows are deleted; nil runs no sweeper.
  sweep_interval_ms: 600_000

# Counts the relay enforces (PROTOCOL.md 6.4, 8.2, 9.2, 15).
config :claudette_relay, :policy,
  account_max_pipes: 8,
  # Bytes one pipe end may have queued for the other before the relay stops
  # reading its socket (flow control).
  pipe_inflight_bytes: 1_048_576,
  open_tickets_per_account: 5,
  open_signin_enrolments_per_account: 3,
  token_nonces_per_device: 4,
  pending_per_guest_device: 5,
  pending_per_host_device: 20,
  log_page_entries: 1_000,
  # Teams (12): teams an account may belong to, members per team, and open
  # (unused, undeclined, unexpired) invites per team.
  teams_per_account: 50,
  members_per_team: 100,
  open_invites_per_team: 50,
  # Open targeted invites addressed to one account, across all teams.
  open_invites_per_target: 20,
  # Mailbox (21.6, 21.10): pending deliveries per (sender account, recipient
  # device), fetches per (item, device), and items per sent-list reply.
  mailbox_pending_per_sender_device: 50,
  mailbox_fetches_per_item: 3,
  mailbox_sent_page_items: 1_000

# Rate limits (PROTOCOL.md section 15): {count, window in seconds}. Enforced
# in-process per node (ClaudetteRelay.RateLimit).
config :claudette_relay, :rate_limits,
  root_post_account: {10, 3_600},
  refresh_ip: {60, 60},
  enrolment_poll_ip: {120, 60},
  pipe_upgrade_ip: {60, 60},
  login_ip_minute: {10, 60},
  login_ip_hour: {100, 3_600},
  failed_codes_ip: {20, 3_600},
  socket_nonce_device: {30, 60},
  connect_request_device: {30, 60},
  enrol_ticket_create_account: {10, 3_600},
  signin_enrolment_account: {10, 3_600},
  token_nonce_ip: {30, 3_600},
  token_device_ip: {30, 3_600},
  token_device_device: {10, 3_600},
  device_log_get_device: {60, 60},
  team_create_account: {10, 3_600},
  team_invite_create_account: {30, 3_600},
  team_invite_redeem_device: {30, 3_600},
  # Every other team_* event (list, share, leave, rename, remove, decline).
  team_action_device: {60, 60},
  # Push (13): registrations per device, wake requests per waking account,
  # and wakes delivered per target device.
  push_register_device: {30, 3_600},
  push_wake_account: {30, 3_600},
  push_wake_device: {1, 60},
  # Mailbox (21.6): posts per sender account; list (pending and sent
  # together), fetch, ack and withdraw per device.
  mailbox_post_account: {60, 3_600},
  mailbox_list_device: {60, 60},
  mailbox_fetch_device: {600, 60},
  mailbox_ack_device: {600, 60},
  mailbox_withdraw_device: {60, 60},
  # Pages (22): publish, republish and unpublish together per account; the
  # listing per device; content-host page loads and reports per IP.
  pages_post_account: {30, 3_600},
  pages_list_device: {60, 60},
  content_load_ip: {300, 60},
  page_report_ip: {10, 3_600}

# Seconds an IP stays blocked after too many failed invite or enrolment codes.
config :claudette_relay, :failed_code_block_s, 3_600

# Reverse proxies whose X-Forwarded-For the relay trusts for per-IP limits
# (RELAY_TRUSTED_PROXIES). Empty: the socket peer address is the client.
config :claudette_relay, :trusted_proxies, []

# OIDC relying party (PROTOCOL.md 5.3). nil until configured; runtime.exs
# reads RELAY_OIDC_*. Keys: issuer, client_id, client_secret, display_name,
# allow_insecure_http (dev and tests only).
config :claudette_relay, :oidc, nil

# Push wake (PROTOCOL.md 13). nil until configured; runtime.exs reads
# RELAY_APNS_* and RELAY_FCM_* (see relay/README.md and ClaudetteRelay.Push.Config).
config :claudette_relay, :push, nil

# Whether the in-memory test sender (ClaudetteRelay.Push.TestSender) runs.
# Dev and test only; production never starts it.
config :claudette_relay, :push_test_sender, false

# How many devices of one account may hold a push registration (PROTOCOL.md
# 13.1). Also bounds how many pushes one wake sends.
config :claudette_relay, :push_max_registrations_per_account, 10

# Mailbox body storage (PROTOCOL.md 21; ClaudetteRelay.Mailbox.Storage).
# Production reads the directory from RELAY_MAILBOX_DIR.
config :claudette_relay, :mailbox_storage, ClaudetteRelay.Mailbox.DiskStorage
config :claudette_relay, :mailbox_dir, nil

# Pages (PROTOCOL.md 22). content_host: CONTENT_HOST, a hostname or an
# origin (ClaudetteRelay.Pages.ContentHost); nil keeps pages off. cdn_hosts:
# PAGES_CDN_HOSTS, the hosts a page's scripts and styles may load from (the
# app's default allowlist, D5).
config :claudette_relay, :pages,
  content_host: nil,
  cdn_hosts: ["cdn.jsdelivr.net", "cdnjs.cloudflare.com", "unpkg.com"]

# The content host (22.2): a second endpoint with no session, no cookies and
# no request logging (page ids are secrets and travel in its paths).
config :claudette_relay, ClaudetteRelayWeb.ContentEndpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  # Content.Router answers its own crashes (a fixed 500 with the 22.2
  # headers); this is the last resort for a crash before it.
  render_errors: [formats: [json: ClaudetteRelayWeb.ErrorJSON], layout: false, log: false],
  debug_errors: false

# Configure the endpoint
config :claudette_relay, ClaudetteRelayWeb.Endpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [json: ClaudetteRelayWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: ClaudetteRelay.PubSub

# Never log credentials (relay/AGENTS.md "No secrets in logs"). Phoenix
# filters these keys in request, socket and channel parameter logs.
config :phoenix, :filter_parameters, [
  "token",
  "access_token",
  "refresh_token",
  "poll_secret",
  "secret",
  "code",
  "nonce",
  "sig",
  "signature",
  "ticket",
  "state",
  "csrf_token",
  "request",
  "response",
  "record",
  "entry",
  "invite",
  "binding_sig",
  "password",
  # Mailbox (21.6): item ids and the sent-list cursor, like invite ids
  # (12.3). Request paths still carry the id, as they do for invites.
  "item_id",
  "before"
]

# Configure Elixir's Logger
config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id]

# Use Jason for JSON parsing in Phoenix
config :phoenix, :json_library, Jason

# Import environment specific config. This must remain at the bottom
# of this file so it overrides the configuration defined above.
import_config "#{config_env()}.exs"
