# Claudette relay

An optional, self-hosted service that lets you reach your own Claudette machines, and machines your teammates share with you, from anywhere. Clients sign in to the relay, see which of their devices are online, and open sessions through it. Session traffic is end-to-end encrypted between devices; the relay forwards bytes it cannot read. Claudette works exactly as before when no relay is configured.

**Status: experimental.** Phases 1 and 2 are implemented: accounts (invite codes and OIDC sign-in), opaque tokens, the signed device log, device enrolment, the control socket with presence, connect signalling, the blind pipe, and teams (membership, per-team presence of shared devices, signed invites). Phase 4 adds content-free push wakes, reported only when you supply APNs or FCM credentials; real delivery to Apple and Google is untested. Iroh reports `false`. There is no hosted relay; you run your own.

- Wire protocol: [`PROTOCOL.md`](PROTOCOL.md)
- Working on the relay: [`AGENTS.md`](AGENTS.md)
- User docs: [Relay](https://utensils.github.io/claudette/features/relay/) on the docs site

## Endpoints

| Path | What it returns |
| --- | --- |
| `GET /.well-known/claudette-relay` | Capability document: protocol name, supported protocol versions, relay version, feature flags and pipe limits. Clients hide what the relay lacks. |
| `GET /healthz` | `200 {"status":"ok"}` when the app is up and can reach Postgres, `503` otherwise. Served over plain HTTP for load balancers. |
| `/api/v1/...` | The JSON API: sign-in, tokens, account, device log root, enrolment, socket nonces ([`PROTOCOL.md`](PROTOCOL.md) 5 and 6). |
| `/api/v1/mailbox/...` | The mailbox: end-to-end encrypted document items held for a set of desktops until each acknowledges its copy, the sender withdraws the item, or it expires (21). Off unless `RELAY_FEATURE_MAILBOX` is on. |
| `/socket/v1/websocket` | The control socket (Phoenix Channels, serializer `2.0.0`): presence, events, signalling, teams (7, 8, 12). |
| `/pipe/v1` | The blind pipe: a plain WebSocket that pairs two ends by ticket and forwards binary frames unchanged (9). |
| `/login/oidc/...`, `/enrol`, `/i/<invite_id>` | Small browser pages for OIDC sign-in, enrolment links and team invite links. The invite page only says to open the link in Claudette. |
| `GET /dev/push/deliveries` | Development builds only, with `RELAY_PUSH_ADAPTER=test`: the wakes the test adapter recorded. Not in release images. |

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
| `RELAY_FEATURE_PIPE`, `RELAY_FEATURE_DIRECT_WSS`, `RELAY_FEATURE_IROH`, `RELAY_FEATURE_PUSH`, `RELAY_FEATURE_TEAMS`, `RELAY_FEATURE_OIDC`, `RELAY_FEATURE_INVITE_CODES`, `RELAY_FEATURE_MAILBOX` | no | `false` | Feature switches (`true`/`false`/`1`/`0`). A feature is advertised only when it is switched on **and** this relay version implements it. |
| `RELAY_PIPE_MAX_BYTES` | no | `1073741824` | Bytes one pipe may carry before it is closed |
| `RELAY_PIPE_MAX_SECONDS` | no | `14400` | Seconds one pipe may stay open |
| `RELAY_ACCOUNT_DAILY_PIPE_BYTES` | no | `10737418240` | Pipe bytes per account per day, charged to the account that opened the connection |
| `RELAY_ACCOUNT_MAX_PIPES` | no | `8` | Concurrent pipes (and pending connects) per account |
| `RELAY_MAILBOX_DIR` | with the mailbox | | Directory for mailbox item bodies (ciphertext only, up to 8 MiB each). It must be writable by the release user (`nobody` in the image) and kept across restarts, for example a mounted volume. Required when `RELAY_FEATURE_MAILBOX` is on. |
| `RELAY_MAILBOX_ITEM_MAX_BYTES` | no | `8388608` | Largest item body. A power of two from `65536` to `8388608`. |
| `RELAY_MAILBOX_MAX_RECIPIENTS` | no | `256` | Recipient devices per item |
| `RELAY_MAILBOX_MAX_EXPIRY_SECONDS` | no | `2592000` | Longest item lifetime; at most 30 days |
| `RELAY_MAILBOX_ACCOUNT_STORED_BYTES` | no | `268435456` | Item bytes one sender account may have stored at once |
| `RELAY_MAILBOX_PENDING_PER_DEVICE` | no | `500` | Unacknowledged items one device may hold |
| `RELAY_ORIGIN` | no | `https://PHX_HOST` | The origin clients sign over (`https://host[:port]`). Set it when the public URL differs from `PHX_HOST`. |
| `RELAY_TRUSTED_PROXIES` | no | | Comma-separated proxy IPs whose `X-Forwarded-For` is trusted for per-IP rate limits. Unset: the peer address is used. |
| `RELAY_OIDC_ISSUER` | with OIDC | | Issuer URL (discovery at `/.well-known/openid-configuration`). Required when `RELAY_FEATURE_OIDC` is on. |
| `RELAY_OIDC_CLIENT_ID`, `RELAY_OIDC_CLIENT_SECRET` | with OIDC | | The relay's confidential client. Register `https://<origin>/login/oidc/callback` as its redirect URI. |
| `RELAY_OIDC_DISPLAY_NAME` | no | `SSO` | Name of the sign-in button clients show |
| `RELAY_APNS_KEY_FILE` or `RELAY_APNS_KEY_BASE64` | with APNs | | Your APNs token-auth key (the `.p8` file from Apple), as a path inside the container or base64 of the file. Set one, not both. |
| `RELAY_APNS_KEY_ID`, `RELAY_APNS_TEAM_ID` | with APNs | | The key's 10-character key id and your Apple team id |
| `RELAY_APNS_TOPIC` | with APNs | | The app's bundle id, e.g. `dev.claudette.mobile` |
| `RELAY_FCM_SERVICE_ACCOUNT_FILE` or `RELAY_FCM_SERVICE_ACCOUNT_BASE64` | with FCM | | A Firebase service account JSON key allowed to send messages, as a path or base64. Set one, not both. |
| `RELAY_FCM_PROJECT_ID` | no | the key's `project_id` | Firebase project to send through |
| `RELAY_PUSH_ADAPTER` | no | `pigeon` | `test` records wakes in memory and sends nothing (development and CI only; refused in production) |

The relay refuses to start if a required variable is missing or a switch or limit has an invalid value. It never logs session content, tokens or these secrets.

Rate limiters, pipe quotas, presence and signalling live in the relay's memory, so run one relay node; the relay refuses to start if `DNS_CLUSTER_QUERY` is set. Counters reset on restart.

Every ten minutes the relay deletes expired nonces, sign-in requests and enrolments, connect records older than the 24-hour window, and push tokens of devices that are no longer active. Expired enrolment tickets and team invites are kept a day longer and expired tokens 60 days longer, so a late request still gets `ticket_expired`, `invite_expired` or `token_expired` and a reused refresh token is still detected.

### Push wake

Phones in an account can be woken when an agent on one of the account's machines needs the user ([`PROTOCOL.md`](PROTOCOL.md) 13). The push carries no content, only a wake marker, and a machine can wake only its own account's devices. Push is off unless you supply credentials:

1. Set `RELAY_FEATURE_PUSH=true`.
2. For iPhones, create an APNs key (Certificates, Identifiers & Profiles → Keys, with Apple Push Notifications service) for the team that signs the app, and set the four `RELAY_APNS_*` variables. The relay keeps one connection per APNs environment (production and sandbox); each phone says which one its token belongs to.
3. For Android, create a Firebase service account that may send messages for the app's project and set `RELAY_FCM_SERVICE_ACCOUNT_*` (and `RELAY_FCM_PROJECT_ID` if the key names another project).

A multi-line `.p8` or JSON key does not fit in a `docker --env-file` line: mount it and use the `_FILE` variable, or base64 it (`base64 -w0 AuthKey.p8`) into the `_BASE64` one. An empty variable counts as unset.

The relay checks the credentials at start and refuses to start, naming what is wrong and never a value, when:

- APNs or FCM is partly configured (for example `RELAY_FCM_PROJECT_ID` without a service account);
- the APNs key is not exactly one unencrypted EC P-256 private key that can sign a test token. A file with a second block (an `EC PARAMETERS` block from `openssl ecparam -genkey` without `-noout`, or a certificate appended), an RSA key or a key on another curve is refused. Use the `.p8` file as Apple gives it.

With `RELAY_FEATURE_PUSH` on and no credentials, the relay starts, logs a warning and reports push off. To turn push off, set `RELAY_FEATURE_PUSH=false` or remove the credentials and restart; registered tokens stay stored, unused, until their devices are revoked.

**A failing provider does not take the relay down.** The push connections (Pigeon's APNs and FCM dispatchers, and Goth, which fetches FCM's OAuth tokens) run under their own supervisor. Bad credentials, Apple or Google unreachable, or an OAuth outage restart them there; a wake that cannot be sent is logged as `push wake not delivered (<platform>): :auth` (or `:unavailable`) and the rest of the relay keeps running. If they keep failing past that supervisor's limit (100 restarts a minute), push stops until the relay is restarted, and every wake is logged as not delivered.

The relay stores each registered device's push token and deletes it when the device is revoked or the account recovered. At most 10 devices per account can register; a token another account's active device holds is refused rather than moved. It logs no token and no credential: any log entry that would contain part of a configured key, and any crash report from the push connections (Pigeon, Goth), is replaced by a fixed line.

For development and CI, `RELAY_PUSH_ADAPTER=test` (with `RELAY_FEATURE_PUSH=true`, no credentials needed) offers both platforms but sends nothing: it records each wake, encoded exactly as it would be sent, and `GET /dev/push/deliveries` lists them in development builds. `make relay-e2e` runs this way. Real delivery through APNs and FCM is **unverified**: no test talks to Apple or Google.

### Invite codes

With `RELAY_FEATURE_INVITE_CODES` on, create codes from the running container:

```bash
docker exec <container> /app/bin/invite --uses 1 --expires-in 7d
docker exec <container> /app/bin/invite --recover <account_id>   # a user lost every device
```

In development, `mix relay.invite.create` takes the same options.

### Releases

The relay has its own version and changelog (`relay/CHANGELOG.md`), released by release-please as `relay-vX.Y.Z` tags, separate from the app's `vX.Y.Z`. Relay releases before 1.0 are GitHub prereleases, so they never become the repository's "latest" release that the app updater reads.
