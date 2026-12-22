#!/usr/bin/env bash
# End-to-end test of the relay (relay/) with the Rust client and a headless
# host (#1123). Run it as `make relay-e2e`.
#
# 1. builds the client suite (src-server/tests/relay_e2e/);
# 2. creates a throwaway Postgres database with a unique name, migrates it
#    and mints an invite code;
# 3. starts the relay (MIX_ENV=dev) on a free loopback port, in its own
#    process group, and waits for /healthz;
# 4. runs the suite against it, which prints its timings;
# 5. always stops the relay's process group and drops the database, even
#    on failure or Ctrl-C. Logs are kept only when something failed.
#
# Environment:
#   RELAY_DIR     relay source to run (default: relay/ in this checkout). The
#                 CI "Relay skew" job points it at the last released relay.
#   RELAY_E2E_TESTS
#                 Extra arguments for the test binary, e.g. a test name.
#   RELAY_FEATURE_TEAMS
#                 Whether the relay offers teams (default: true). Set it to
#                 false to check the client against a relay without them.
#   RELAY_FEATURE_PUSH
#                 Whether the relay offers push wakes (default: true), always
#                 on the in-memory test adapter: no push leaves the machine.
#                 When this checkout's relay runs with push on, the script
#                 sets RELAY_E2E_EXPECT_PUSH=1, so the push test fails rather
#                 than skips if the relay does not offer it.
#   RELAY_FEATURE_PAGES
#                 Whether the relay offers pages (default: true). Its content
#                 host runs as a second origin on another free port and
#                 another host name, http://localhost:<port>, while the relay
#                 is http://127.0.0.1:<port> (PROTOCOL.md 22.2). The suite
#                 gets it as RELAY_E2E_CONTENT_URL. When this checkout's relay
#                 runs with pages on, the script sets RELAY_E2E_EXPECT_PAGES=1,
#                 so the pages test fails rather than skips without them.
#   RELAY_FEATURE_MAILBOX
#                 Whether the relay offers the mailbox (default: true). Its
#                 item bodies go under this run's throwaway directory. When
#                 this checkout's relay runs with the mailbox and teams on,
#                 the script sets RELAY_E2E_EXPECT_MAILBOX=1, so the sharing
#                 test fails rather than skips without them.
#
# The phase 3 tests (#1285) also get, from this script:
#   RELAY_E2E_MAILBOX_DIR   the relay's mailbox storage, to rewrite a stored
#                           body as a compromised relay could;
#   RELAY_E2E_TAKEDOWN      a wrapper that runs the operator's
#                           `mix relay.pages.takedown PAGE_ID` on this run's
#                           database (no server, no port);
#   RELAY_E2E_SECRETS, RELAY_E2E_PAGE_SECRETS
#                           files the tests append the item ids, page ids,
#                           links, keys and plaintext markers they make to.
#                           After the run the script fails if any of them is
#                           in the test output, or a page secret is in the
#                           relay's log (PROTOCOL.md 22.1), without printing
#                           it.
#
# Needs: Postgres on localhost:5432, user and password postgres (as
# relay/config/dev.exs), mix (Elixir from relay/mise.toml), cargo, curl,
# python3 (free port), lsof (port ownership) and psql (the key-substitution
# tests write to the relay's database; cleanup drops it by name).

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
relay_dir="$(cd "${RELAY_DIR:-$root/relay}" && pwd)"
# This checkout's relay supports push, so with push on the push test must run
# (an older relay under RELAY_DIR may not have it).
case "${RELAY_FEATURE_PUSH:-true}" in
  false|0) ;;
  *) if [ -z "${RELAY_DIR:-}" ]; then export RELAY_E2E_EXPECT_PUSH=1; fi ;;
esac
# Likewise pages: with them on, this checkout's relay must offer them.
case "${RELAY_FEATURE_PAGES:-true}" in
  false|0) ;;
  *) if [ -z "${RELAY_DIR:-}" ]; then export RELAY_E2E_EXPECT_PAGES=1; fi ;;
esac
# And sharing, which goes through a team: with the mailbox and teams on.
case "${RELAY_FEATURE_MAILBOX:-true}/${RELAY_FEATURE_TEAMS:-true}" in
  false/*|0/*|*/false|*/0) ;;
  *) if [ -z "${RELAY_DIR:-}" ]; then export RELAY_E2E_EXPECT_MAILBOX=1; fi ;;
esac
# Fixed by relay/config/dev.exs.
pg_url_base="postgres://postgres:postgres@localhost:5432"

log() { printf '[relay-e2e] %s\n' "$*"; }
die() { printf '[relay-e2e] error: %s\n' "$*" >&2; exit 1; }

for tool in mix cargo curl python3 psql lsof; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool not found on PATH"
done

work="$(mktemp -d "${TMPDIR:-/tmp}/relay-e2e.XXXXXX")"
db="claudette_relay_e2e_$(date +%s)_$$_${RANDOM}"
relay_log="$work/relay.log"
mailbox_dir="$work/mailbox"
secrets="$work/secrets"
page_secrets="$work/page-secrets"
takedown="$work/takedown"
# Set when a secret leaked: the logs are then kept but not printed.
leaked=false
relay_pid=""
test_pid=""
db_created=false

# Stop the relay's process group (job control below gives it its own), wait
# for it to exit, escalate to KILL, then drop the database.
stop_relay() {
  [ -n "$relay_pid" ] || return 0
  if kill -0 "$relay_pid" 2>/dev/null; then
    kill -TERM -- "-$relay_pid" 2>/dev/null || kill -TERM "$relay_pid" 2>/dev/null || true
    for _ in $(seq 1 100); do
      kill -0 "$relay_pid" 2>/dev/null || break
      sleep 0.1
    done
    if kill -0 "$relay_pid" 2>/dev/null; then
      log "relay did not stop on TERM; killing process group $relay_pid"
      kill -KILL -- "-$relay_pid" 2>/dev/null || kill -KILL "$relay_pid" 2>/dev/null || true
    fi
  fi
  wait "$relay_pid" 2>/dev/null || true
  relay_pid=""
}

cleanup() {
  local status=$?
  set +e
  if [ -n "$test_pid" ]; then
    kill -TERM -- "-$test_pid" 2>/dev/null || kill -TERM "$test_pid" 2>/dev/null
    wait "$test_pid" 2>/dev/null
  fi
  stop_relay
  if [ "$db_created" = true ]; then
    # By its exact, unique name: never whatever the relay config resolves.
    psql "$pg_url_base/postgres" -v ON_ERROR_STOP=1 -q \
      -c "DROP DATABASE IF EXISTS \"$db\" WITH (FORCE)" >/dev/null 2>&1 \
      || log "could not drop database $db; drop it by hand"
  fi
  if [ "$status" -ne 0 ]; then
    if [ -s "$relay_log" ] && [ "$leaked" = false ]; then
      log "relay log (last 80 lines; full log in $relay_log):"
      tail -n 80 "$relay_log" >&2
    fi
    log "FAILED (exit $status); logs kept in $work"
  else
    rm -rf "$work"
  fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# The relay's environment: the throwaway database plus the given variables.
relay_env() {
  env MIX_ENV=dev RELAY_DEV_DATABASE="$db" RELAY_E2E=1 "$@"
}

# True if a listener on $1 belongs to the relay's process group.
owns_port() {
  local pid
  for pid in $(lsof -nP -t -iTCP:"$1" -sTCP:LISTEN 2>/dev/null); do
    [ "$(ps -o pgid= -p "$pid" | tr -d ' ')" = "$relay_pid" ] && return 0
  done
  return 1
}

free_port() {
  python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()'
}

# 1. Build first, so the relay is not waiting on a long compile.
log "building the client suite"
(cd "$root" && cargo test -p claudette-server --test relay_e2e --no-run)

# 2. Database and invite.
log "relay source: $relay_dir"
log "database: $db"
cd "$relay_dir"
relay_env mix deps.get >/dev/null
# A relay checkout whose config ignores RELAY_DEV_DATABASE (an older
# release under RELAY_DIR) would create, migrate and serve the shared dev
# database. Refuse unless the repo resolves to our throwaway name.
resolved="$(relay_env mix run --no-start -e 'IO.puts("db=" <> to_string(ClaudetteRelay.Repo.config()[:database]))' | sed -n 's/^db=//p' | tail -n 1)"
[ "$resolved" = "$db" ] \
  || die "$relay_dir resolves its database to '$resolved', not $db (no RELAY_DEV_DATABASE support); refusing to touch it"
db_created=true
relay_env mix ecto.create
relay_env mix ecto.migrate
invite="$(relay_env mix relay.invite.create --uses 100 --expires-in 1h | sed -n 's/^Invite code: \([^ ]*\).*/\1/p')"
[ -n "$invite" ] || die "could not mint an invite code"

# The operator's takedown, as the tests run it: the relay's code and this
# run's database, without the server (no PHX_SERVER) and with every optional
# feature off, so it binds no port and touches no storage.
{
  printf '#!/usr/bin/env bash\nset -euo pipefail\ncd %q\n' "$relay_dir"
  printf 'exec env -u PHX_SERVER MIX_ENV=dev RELAY_DEV_DATABASE=%q RELAY_FEATURE_PAGES=false RELAY_FEATURE_MAILBOX=false RELAY_FEATURE_PUSH=false mix relay.pages.takedown "$1"\n' "$db"
} >"$takedown"
chmod 700 "$takedown"
: >"$secrets"
: >"$page_secrets"

# 3. Start the relay. Job control puts it in its own process group, so the
#    whole group (mix, the BEAM and its helpers) stops together, and only
#    what this script started. A free port can be taken between the probe
#    and the bind, so retry a few times.
set -m
url=""
content_url=""
for attempt in 1 2 3; do
  port="$(free_port)"
  url="http://127.0.0.1:$port"
  # The content host: a second origin, on another port and host name.
  content_port="$(free_port)"
  content_url="http://localhost:$content_port"
  log "starting relay on $url, content host on $content_url (attempt $attempt)"
  relay_env PORT="$port" RELAY_ORIGIN="$url" \
    CONTENT_PORT="$content_port" CONTENT_HOST="$content_url" RELAY_FEATURE_PAGES="${RELAY_FEATURE_PAGES:-true}" \
    RELAY_FEATURE_PIPE=true RELAY_FEATURE_DIRECT_WSS=true RELAY_FEATURE_INVITE_CODES=true RELAY_FEATURE_TEAMS="${RELAY_FEATURE_TEAMS:-true}" \
    RELAY_FEATURE_PUSH="${RELAY_FEATURE_PUSH:-true}" RELAY_PUSH_ADAPTER=test \
    RELAY_FEATURE_MAILBOX="${RELAY_FEATURE_MAILBOX:-true}" RELAY_MAILBOX_DIR="$mailbox_dir" \
    mix phx.server </dev/null >>"$relay_log" 2>&1 &
  relay_pid=$!
  healthy=false
  for _ in $(seq 1 600); do
    kill -0 "$relay_pid" 2>/dev/null || break
    if curl -fsS "$url/healthz" >/dev/null 2>&1; then
      # Healthy, still running, and the listener is ours: another process
      # that took the port between the probe and the bind would also answer.
      if kill -0 "$relay_pid" 2>/dev/null && owns_port "$port"; then
        healthy=true
      fi
      break
    fi
    sleep 0.2
  done
  if [ "$healthy" = true ]; then break; fi
  stop_relay
  url=""
done
set +m
[ -n "$url" ] || die "relay did not become healthy"
log "relay healthy (pid $relay_pid): $(curl -fsS "$url/.well-known/claudette-relay")"

# 4. The suite. Run the tests one at a time (they share the relay's rate
#    limits) and refuse a run that executed nothing.
cd "$root"
test_log="$work/tests.log"
# In the background with `wait`, in its own process group: bash runs a trap
# only between foreground commands, so this keeps Ctrl-C and TERM prompt, and
# cleanup can stop the whole test run.
set -m
(
  RELAY_E2E_URL="$url" \
  RELAY_E2E_CONTENT_URL="$content_url" \
  RELAY_E2E_INVITE="$invite" \
  RELAY_E2E_DATABASE_URL="$pg_url_base/$db" \
  RELAY_E2E_PSQL="$(command -v psql)" \
  RELAY_E2E_MAILBOX_DIR="$mailbox_dir" \
  RELAY_E2E_TAKEDOWN="$takedown" \
  RELAY_E2E_SECRETS="$secrets" \
  RELAY_E2E_PAGE_SECRETS="$page_secrets" \
    cargo test -p claudette-server --test relay_e2e -- \
      --ignored --nocapture --test-threads=1 ${RELAY_E2E_TESTS:-} 2>&1 | tee "$test_log"
) </dev/null &
test_pid=$!
set +m
status=0
wait "$test_pid" || status=$?
test_pid=""
# No secret the tests recorded may be in their output, and no page secret
# in the relay's log, whether or not the tests passed. Fixed strings, never
# printed.
if [ -s "$secrets" ] && grep -qF -f "$secrets" "$test_log"; then
  leaked=true
  die "a secret the tests recorded (an item id, page id, link, key or marker) is in the test output; see $test_log"
fi
if [ -s "$page_secrets" ] && grep -qF -f "$page_secrets" "$relay_log"; then
  leaked=true
  die "a page id, link, key or page text is in the relay's log; see $relay_log"
fi
[ "$status" -eq 0 ] || exit "$status"
log "no recorded secret in the test output or page secret in the relay log ($(wc -l <"$secrets" | tr -d ' ') checked)"
passed="$(sed -n 's/^test result: ok\. \([0-9]*\) passed.*/\1/p' "$test_log" | tail -n 1)"
[ "${passed:-0}" -gt 0 ] || die "no test ran"
log "passed: $passed tests against $url"
