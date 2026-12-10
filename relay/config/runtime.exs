import Config

# config/runtime.exs is executed for all environments, including
# during releases. It is executed after compilation and before the
# system starts, so it is typically used to load production configuration
# and secrets from environment variables or elsewhere. Do not define
# any compile-time configuration in here, as it won't be applied.
# The block below contains prod specific runtime configuration.

# ## Using releases
#
# If you use `mix release`, you need to explicitly enable the server
# by passing the PHX_SERVER=true when you start it:
#
#     PHX_SERVER=true bin/claudette_relay start
#
# Alternatively, you can use `mix phx.gen.release` to generate a `bin/server`
# script that automatically sets the env var above.
if System.get_env("PHX_SERVER") do
  config :claudette_relay, ClaudetteRelayWeb.Endpoint, server: true
  config :claudette_relay, ClaudetteRelayWeb.ContentEndpoint, server: true
end

config :claudette_relay, ClaudetteRelayWeb.Endpoint,
  http: [port: String.to_integer(System.get_env("PORT", "4000"))]

# The content host's port (PROTOCOL.md 22.2). Its public origin is
# CONTENT_HOST, below.
if config_env() != :test do
  config :claudette_relay, ClaudetteRelayWeb.ContentEndpoint,
    http: [port: String.to_integer(System.get_env("CONTENT_PORT", "4001"))]
end

# Feature switches and pipe limits for the capability document. Unset
# variables keep the defaults from config/config.exs. Tests use those defaults
# so a developer's shell cannot change test results.
if config_env() != :test do
  parse_switch = fn name, default ->
    case System.get_env(name) do
      nil -> default
      value when value in ["true", "1"] -> true
      value when value in ["false", "0"] -> false
      value -> raise "#{name} must be true, false, 1 or 0, got: #{inspect(value)}"
    end
  end

  parse_limit = fn name, default ->
    case System.get_env(name) do
      nil ->
        default

      value ->
        case Integer.parse(value) do
          {n, ""} when n > 0 -> n
          _ -> raise "#{name} must be a positive integer, got: #{inspect(value)}"
        end
    end
  end

  features =
    Map.new(Application.get_env(:claudette_relay, :features), fn {feature, default} ->
      {feature, parse_switch.("RELAY_FEATURE_#{String.upcase(to_string(feature))}", default)}
    end)

  # The pipe frame size is fixed by the protocol (9.2), not configurable.
  if System.get_env("RELAY_PIPE_FRAME_MAX_BYTES") do
    raise "RELAY_PIPE_FRAME_MAX_BYTES is not supported: pipe frames are fixed at 65535 bytes"
  end

  limits =
    Map.new(Application.get_env(:claudette_relay, :limits), fn
      {:pipe_frame_max_bytes, value} ->
        {:pipe_frame_max_bytes, value}

      {key, default} ->
        {key, parse_limit.("RELAY_#{String.upcase(to_string(key))}", default)}
    end)

  # Mailbox caps (PROTOCOL.md 21.10): the item cap is a body bucket, and the
  # operator may lower the expiry but never raise it past 30 days.
  item_max = limits.mailbox_item_max_bytes

  unless item_max in Enum.map(16..23, &Bitwise.bsl(1, &1)) do
    raise "RELAY_MAILBOX_ITEM_MAX_BYTES must be a power of two from 65536 to 8388608"
  end

  if limits.mailbox_max_recipients > 256 do
    raise "RELAY_MAILBOX_MAX_RECIPIENTS must be at most 256"
  end

  if limits.mailbox_max_expiry_seconds > 2_592_000 do
    raise "RELAY_MAILBOX_MAX_EXPIRY_SECONDS must be at most 2592000 (30 days)"
  end

  # 22.7: the operator may lower the page expiry, never raise it.
  if limits.page_max_expiry_seconds > 2_592_000 do
    raise "RELAY_PAGE_MAX_EXPIRY_SECONDS may not exceed 2592000 (30 days)"
  end

  config :claudette_relay, :features, features
  config :claudette_relay, :limits, limits

  # Where mailbox bodies are stored. Needed only with the mailbox on; dev
  # keeps its default under relay/tmp.
  case System.get_env("RELAY_MAILBOX_DIR") do
    dir when is_binary(dir) and dir != "" ->
      config :claudette_relay, :mailbox_dir, dir

    _ ->
      if config_env() == :prod and features.mailbox do
        raise "RELAY_MAILBOX_DIR is required when RELAY_FEATURE_MAILBOX is on"
      end
  end

  # Pages (PROTOCOL.md 22). CONTENT_HOST is the content host's hostname
  # (served as https://<host>) or its origin; it must not be the relay's
  # host. Without it pages stay off. PAGES_CDN_HOSTS (comma-separated) are
  # the hosts a page may load scripts, styles, fonts and images from.
  pages = Application.get_env(:claudette_relay, :pages, [])

  pages =
    case System.get_env("CONTENT_HOST") do
      nil -> pages
      "" -> Keyword.put(pages, :content_host, nil)
      host -> Keyword.put(pages, :content_host, String.trim(host))
    end

  pages =
    case System.get_env("PAGES_CDN_HOSTS") do
      nil ->
        pages

      value ->
        hosts = value |> String.split(",", trim: true) |> Enum.map(&String.trim/1)

        if bad = Enum.find(hosts, &(not ClaudetteRelay.Pages.ContentHost.valid_cdn_host?(&1))) do
          raise "PAGES_CDN_HOSTS must list lowercase hostnames only, got: #{inspect(bad)}"
        end

        Keyword.put(pages, :cdn_hosts, hosts)
    end

  config :claudette_relay, :pages, pages

  if origin = System.get_env("RELAY_ORIGIN") do
    config :claudette_relay, :relay_origin, origin
  end

  # D18: self-hosters can lift the concurrent pipe cap.
  config :claudette_relay, :policy,
    account_max_pipes:
      parse_limit.(
        "RELAY_ACCOUNT_MAX_PIPES",
        Keyword.fetch!(Application.get_env(:claudette_relay, :policy), :account_max_pipes)
      )

  trusted_proxies =
    "RELAY_TRUSTED_PROXIES"
    |> System.get_env("")
    |> String.split(",", trim: true)
    |> Enum.map(fn address ->
      case address |> String.trim() |> String.to_charlist() |> :inet.parse_address() do
        {:ok, ip} -> ip
        _ -> raise "RELAY_TRUSTED_PROXIES must be a comma-separated list of IP addresses"
      end
    end)

  config :claudette_relay, :trusted_proxies, trusted_proxies

  # Push wake (PROTOCOL.md 13). Credentials come only from the environment,
  # as a file path (*_FILE) or base64 (*_BASE64), never from the repo. No
  # credentials: push is reported off. Error messages never include a value.
  # An empty value counts as unset, so `RELAY_APNS_KEY_ID=` in an env file
  # does not half-configure a platform.
  env = fn name ->
    case System.get_env(name) do
      nil -> nil
      value -> if String.trim(value) == "", do: nil, else: value
    end
  end

  read_secret = fn name ->
    file = env.(name <> "_FILE")
    b64 = env.(name <> "_BASE64")

    cond do
      file && b64 ->
        raise "set only one of #{name}_FILE and #{name}_BASE64"

      file ->
        case File.read(file) do
          {:ok, contents} ->
            contents

          {:error, reason} ->
            raise "#{name}_FILE could not be read: #{:file.format_error(reason)}"
        end

      b64 ->
        case Base.decode64(String.trim(b64), ignore: :whitespace) do
          {:ok, contents} -> contents
          :error -> raise "#{name}_BASE64 is not valid base64"
        end

      true ->
        nil
    end
  end

  require_all = fn group, values ->
    missing = for {name, nil} <- values, do: name

    cond do
      missing == [] -> :all
      length(missing) == length(values) -> :none
      true -> raise "#{group} is partly configured; also set #{Enum.join(missing, ", ")}"
    end
  end

  push_adapter = env.("RELAY_PUSH_ADAPTER") || "pigeon"

  push =
    case push_adapter do
      "pigeon" ->
        apns_key = read_secret.("RELAY_APNS_KEY")

        apns_values = [
          {"RELAY_APNS_KEY_FILE or RELAY_APNS_KEY_BASE64", apns_key},
          {"RELAY_APNS_KEY_ID", env.("RELAY_APNS_KEY_ID")},
          {"RELAY_APNS_TEAM_ID", env.("RELAY_APNS_TEAM_ID")},
          {"RELAY_APNS_TOPIC", env.("RELAY_APNS_TOPIC")}
        ]

        apns =
          case require_all.("APNs", apns_values) do
            :none ->
              nil

            :all ->
              # Exactly one P-256 key block that signs ES256, re-encoded:
              # Pigeon only ever sees a key that works (Push.ApnsKey).
              %{
                key: ClaudetteRelay.Push.ApnsKey.validate!(apns_key),
                key_identifier: env.("RELAY_APNS_KEY_ID"),
                team_id: env.("RELAY_APNS_TEAM_ID"),
                topic: env.("RELAY_APNS_TOPIC")
              }
          end

        fcm =
          case read_secret.("RELAY_FCM_SERVICE_ACCOUNT") do
            nil ->
              if env.("RELAY_FCM_PROJECT_ID"),
                do:
                  raise(
                    "FCM is partly configured; also set RELAY_FCM_SERVICE_ACCOUNT_FILE or RELAY_FCM_SERVICE_ACCOUNT_BASE64"
                  )

              nil

            json ->
              service_account =
                case Jason.decode(json) do
                  {:ok, %{"private_key" => key, "client_email" => email} = sa}
                  when is_binary(key) and is_binary(email) ->
                    sa

                  _ ->
                    raise "the FCM service account is not a service account JSON key"
                end

              project_id =
                env.("RELAY_FCM_PROJECT_ID") || service_account["project_id"] ||
                  raise "set RELAY_FCM_PROJECT_ID (the service account names no project)"

              %{service_account: service_account, project_id: project_id}
          end

        if apns || fcm, do: %{adapter: :pigeon, apns: apns, fcm: fcm}

      "test" ->
        if config_env() == :prod,
          do: raise("RELAY_PUSH_ADAPTER=test is for development and CI only")

        # Sends nothing; records each wake in memory (ClaudetteRelay.Push.TestSender).
        # No credentials are read.
        %{adapter: :test, apns: %{topic: "dev.claudette.mobile"}, fcm: %{project_id: "test"}}

      other ->
        raise "RELAY_PUSH_ADAPTER must be pigeon or test, got: #{inspect(other)}"
    end

  config :claudette_relay, :push, push

  oidc_issuer = System.get_env("RELAY_OIDC_ISSUER")

  if features.oidc and is_nil(oidc_issuer) do
    raise "RELAY_FEATURE_OIDC is on but RELAY_OIDC_ISSUER is not set"
  end

  if oidc_issuer do
    config :claudette_relay, :oidc, %{
      issuer: oidc_issuer,
      client_id:
        System.get_env("RELAY_OIDC_CLIENT_ID") ||
          raise("RELAY_OIDC_CLIENT_ID is required with RELAY_OIDC_ISSUER"),
      client_secret:
        System.get_env("RELAY_OIDC_CLIENT_SECRET") ||
          raise("RELAY_OIDC_CLIENT_SECRET is required with RELAY_OIDC_ISSUER"),
      display_name: System.get_env("RELAY_OIDC_DISPLAY_NAME", "SSO"),
      # Only for a local test IdP; production issuers are https.
      allow_insecure_http: config_env() == :dev and String.starts_with?(oidc_issuer, "http://")
    }
  end
end

if config_env() == :prod do
  database_url =
    System.get_env("DATABASE_URL") ||
      raise """
      environment variable DATABASE_URL is missing.
      For example: ecto://USER:PASS@HOST/DATABASE
      """

  maybe_ipv6 = if System.get_env("ECTO_IPV6") in ~w(true 1), do: [:inet6], else: []

  config :claudette_relay, ClaudetteRelay.Repo,
    # ssl: true,
    url: database_url,
    pool_size: String.to_integer(System.get_env("POOL_SIZE") || "10"),
    # For machines with several cores, consider starting multiple pools of `pool_size`
    # pool_count: 4,
    socket_options: maybe_ipv6

  # The secret key base is used to sign/encrypt cookies and other secrets.
  # A default value is used in config/dev.exs and config/test.exs but you
  # want to use a different value for prod and you most likely don't want
  # to check this value into version control, so we use an environment
  # variable instead.
  secret_key_base =
    System.get_env("SECRET_KEY_BASE") ||
      raise """
      environment variable SECRET_KEY_BASE is missing.
      You can generate one by calling: mix phx.gen.secret
      """

  host =
    System.get_env("PHX_HOST") ||
      raise """
      environment variable PHX_HOST is missing.
      Set it to the public hostname of this relay, for example: relay.example.com
      """

  # The relay keeps rate limits, quotas, presence, signalling and pipes in
  # memory: it runs as one node (D37). Refuse a clustering setup rather than
  # run several nodes that each think they are alone.
  if System.get_env("DNS_CLUSTER_QUERY") do
    raise "DNS_CLUSTER_QUERY is set, but the relay runs as a single node; unset it"
  end

  # The content host listens on every interface too (CONTENT_PORT); its
  # public origin is CONTENT_HOST, behind the same TLS-terminating proxy.
  config :claudette_relay, ClaudetteRelayWeb.ContentEndpoint, http: [ip: {0, 0, 0, 0, 0, 0, 0, 0}]

  config :claudette_relay, ClaudetteRelayWeb.Endpoint,
    url: [host: host, port: 443, scheme: "https"],
    http: [
      # Enable IPv6 and bind on all interfaces.
      # Set it to  {0, 0, 0, 0, 0, 0, 0, 1} for local network only access.
      # See the documentation on https://bandit.hexdocs.pm/Bandit.html#t:options/0
      # for details about using IPv6 vs IPv4 and loopback vs public addresses.
      ip: {0, 0, 0, 0, 0, 0, 0, 0}
    ],
    secret_key_base: secret_key_base

  # ## SSL Support
  #
  # To get SSL working, you will need to add the `https` key
  # to your endpoint configuration:
  #
  #     config :claudette_relay, ClaudetteRelayWeb.Endpoint,
  #       https: [
  #         ...,
  #         port: 443,
  #         cipher_suite: :strong,
  #         keyfile: System.get_env("SOME_APP_SSL_KEY_PATH"),
  #         certfile: System.get_env("SOME_APP_SSL_CERT_PATH")
  #       ]
  #
  # The `cipher_suite` is set to `:strong` to support only the
  # latest and more secure SSL ciphers. This means old browsers
  # and clients may not be supported. You can set it to
  # `:compatible` for wider support.
  #
  # `:keyfile` and `:certfile` expect an absolute path to the key
  # and cert in disk or a relative path inside priv, for example
  # "priv/ssl/server.key". For all supported SSL configuration
  # options, see https://plug.hexdocs.pm/Plug.SSL.html#configure/1
  #
  # We also recommend setting `force_ssl` in your config/prod.exs,
  # ensuring no data is ever sent via http, always redirecting to https:
  #
  #     config :claudette_relay, ClaudetteRelayWeb.Endpoint,
  #       force_ssl: [hsts: true]
  #
  # Check `Plug.SSL` for all available options in `force_ssl`.
end
