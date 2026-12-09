# Claudette relay

An optional, self-hosted service that lets you reach your own Claudette machines, and machines your teammates share with you, from anywhere. Clients sign in to the relay, see which of their devices are online, and open sessions through it. Session traffic is end-to-end encrypted between devices; the relay forwards bytes it cannot read. Claudette works exactly as before when no relay is configured.

**Status: experimental.** This is the scaffold. It serves the capability document and a health check; every feature reports `false` until it is implemented. There is no hosted relay; you run your own.

- Wire protocol: [`PROTOCOL.md`](PROTOCOL.md)
- Working on the relay: [`AGENTS.md`](AGENTS.md)
- User docs: [Relay](https://utensils.github.io/claudette/features/relay/) on the docs site

## Endpoints

| Path | What it returns |
| --- | --- |
| `GET /.well-known/claudette-relay` | Capability document: protocol name, supported protocol versions, relay version, feature flags and pipe limits. Clients hide what the relay lacks. |
| `GET /healthz` | `200 {"status":"ok"}` when the app is up and can reach Postgres, `503` otherwise. Served over plain HTTP for load balancers. |

## Development

From the repository root, with the toolchain from `relay/mise.toml` (or the Nix devshell) and a local Postgres on `localhost:5432` (user `postgres`):

```bash
make relay-setup   # fetch deps, create and migrate claudette_relay_dev
make relay-dev     # http://localhost:4000
make relay-check   # format, warnings-as-errors compile, tests
```

## Self-hosting

The relay ships as one Docker image backed by Postgres. Images are not published yet; build your own:

```bash
docker build -t claudette-relay relay/
```

Run it behind a TLS-terminating reverse proxy that sets `X-Forwarded-Proto` (the relay redirects plain HTTP to HTTPS, except `/healthz` and requests to `localhost`). Run migrations once per upgrade, then start the server:

```bash
docker run --rm --env-file relay.env claudette-relay /app/bin/migrate
docker run -d --env-file relay.env -p 4000:4000 claudette-relay
```

### Environment

| Variable | Required | Default | Meaning |
| --- | --- | --- | --- |
| `DATABASE_URL` | yes | | Postgres URL, e.g. `ecto://relay:PASSWORD@db/claudette_relay` |
| `SECRET_KEY_BASE` | yes | | At least 64 characters (Phoenix refuses shorter), e.g. `openssl rand -base64 48` (64 characters). Keep it secret and stable across restarts. |
| `PHX_HOST` | yes | | Public hostname clients use, e.g. `relay.example.com` |
| `PORT` | no | `4000` | HTTP port inside the container |
| `POOL_SIZE` | no | `10` | Postgres connections |
| `ECTO_IPV6` | no | | `true` to reach Postgres over IPv6 |
| `DNS_CLUSTER_QUERY` | no | | DNS name for clustering several relay nodes |
| `RELAY_FEATURE_PIPE`, `RELAY_FEATURE_DIRECT_WSS`, `RELAY_FEATURE_IROH`, `RELAY_FEATURE_PUSH`, `RELAY_FEATURE_TEAMS`, `RELAY_FEATURE_OIDC`, `RELAY_FEATURE_INVITE_CODES` | no | `false` | Feature switches (`true`/`false`/`1`/`0`). A feature is advertised only when it is switched on **and** this relay version implements it. |
| `RELAY_PIPE_MAX_BYTES` | no | `1073741824` | Bytes one pipe may carry before it is closed |
| `RELAY_PIPE_MAX_SECONDS` | no | `14400` | Seconds one pipe may stay open |
| `RELAY_PIPE_FRAME_MAX_BYTES` | no | `65535` | Largest pipe frame |
| `RELAY_ACCOUNT_DAILY_PIPE_BYTES` | no | `10737418240` | Pipe bytes per account per day |

The relay refuses to start if a required variable is missing or a switch or limit has an invalid value. It never logs session content, tokens or these secrets.

### Releases

The relay has its own version and changelog (`relay/CHANGELOG.md`), released by release-please as `relay-vX.Y.Z` tags, separate from the app's `vX.Y.Z`. Relay releases before 1.0 are GitHub prereleases, so they never become the repository's "latest" release that the app updater reads.
