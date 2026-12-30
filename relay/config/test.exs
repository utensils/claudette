import Config

# Configure your database
#
# The MIX_TEST_PARTITION environment variable can be used
# to provide built-in test partitioning in CI environment.
# Run `mix help test` for more information.
config :claudette_relay, ClaudetteRelay.Repo,
  username: "postgres",
  password: "postgres",
  hostname: "localhost",
  database: "claudette_relay_test#{System.get_env("MIX_TEST_PARTITION")}",
  pool: Ecto.Adapters.SQL.Sandbox,
  pool_size: System.schedulers_online() * 2

# We don't run a server during test. If one is required,
# you can enable the server option below.
config :claudette_relay, ClaudetteRelayWeb.Endpoint,
  http: [ip: {127, 0, 0, 1}, port: 4002],
  # Not a secret: a fixed test-only value. Production reads SECRET_KEY_BASE.
  secret_key_base: String.duplicate("test-only-not-a-secret-", 4),
  server: false

# The content host (22.2) is called directly by tests, never served.
config :claudette_relay, ClaudetteRelayWeb.ContentEndpoint,
  http: [ip: {127, 0, 0, 1}, port: 4003],
  server: false

# Pages are off (the feature flag) until a test switches them on; the
# content host is a separate origin from the test relay_origin below.
config :claudette_relay, :pages,
  content_host: "https://pages.example.net",
  cdn_hosts: ["cdn.jsdelivr.net", "cdnjs.cloudflare.com", "unpkg.com"]

# Print only warnings and errors during test
config :logger, level: :warning

# Initialize plugs at runtime for faster test compilation
config :phoenix, :plug_init_mode, :runtime

# Sort query params output of verified routes for robust url comparisons
config :phoenix,
  sort_verified_routes_query_params: true

# The in-memory push sender (ClaudetteRelay.Push.TestSender); push itself
# stays unconfigured until a test configures it.
config :claudette_relay, :push_test_sender, true

# Compiles the dev-only routes so their tests run (DevPushController).
config :claudette_relay, dev_routes: true

# Signed structures in tests use the origin of the protocol test vectors.
config :claudette_relay, :relay_origin, "https://relay.example.com"

# Polling as fast as tests like; the slow_down test sets its own interval.
# No background sweeper: tests call ClaudetteRelay.Sweeper.sweep/1 directly.
# No periodic socket re-check either; its tests switch it on.
config :claudette_relay, :timeouts,
  login_interval_s: 0,
  sweep_interval_ms: nil,
  socket_recheck_ms: nil

# Mailbox bodies go under relay/tmp (gitignored), one directory per test
# partition.
config :claudette_relay,
       :mailbox_dir,
       Path.expand("../tmp/mailbox_test#{System.get_env("MIX_TEST_PARTITION")}", __DIR__)
