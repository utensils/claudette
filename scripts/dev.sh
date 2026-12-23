#!/usr/bin/env bash
# Claudette dev launcher: builds the desktop app (src-egui/), the claudette CLI
# and the voice worker in debug, probes a free port for the app's automation
# server (--debug-port, used by /claudette-debug) and runs it. On macOS the app
# runs from a signed "Claudette Dev.app" (macos-dev-app-runner.sh), so privacy
# permissions attach to Claudette rather than the terminal.
#
# A discovery file, ${TMPDIR:-/tmp}/claudette-dev/<pid>.json, records each
# running instance for tools that need to find it; it is removed on exit.
set -euo pipefail

print_usage() {
  cat <<EOF
Usage: scripts/dev.sh [FLAGS] [-- APP_ARGS...]

Flags:
  --new       Run as a fresh user: CLAUDETTE_HOME, CLAUDETTE_DATA_DIR and
              CLAUDE_CONFIG_DIR point into a per-PID tmp tree, removed on exit.
  --clone     Run on an rsync'd copy of your existing state (the same three
              variables, at \${TMPDIR:-/tmp}/claudette-dev/clone/). Kept on
              exit, so the next --clone syncs only what changed. claudette.db is
              copied raw: quit the release app first for a consistent snapshot.
              Cloned workspaces' .git pointers still name the real repository,
              so git writes there land in it.
  --clean     Delete everything under \${TMPDIR:-/tmp}/claudette-dev/ and exit.
              Running dev sessions lose their sandbox too.
  -h, --help  Print this and exit.
  --          Pass everything after this to the app (e.g. --no-ipc).

Env vars:
  CLAUDETTE_DEBUG_PORT_BASE  First port to probe for --debug-port (default 19432)
  CLAUDETTE_DEV_NO_VOICE=1   Skip building the voice worker (dictation is then
                             unavailable)
  CLAUDETTE_HOME, CLAUDETTE_DATA_DIR, CLAUDE_CONFIG_DIR, CLAUDETTE_LOG_DIR
                             Where state, the database, the Claude CLI's config
                             and logs live
  CLAUDETTE_DEV_KEEP_CLAUDE_AUTH_ENV=1
                             Keep inherited Claude auth variables; they are
                             stripped by default so chat and Settings exercise
                             your configured Claude Code credentials
  CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS
                             Defaults to 1 (0 under --new)
EOF
}

original_args=("$@")
new_session=0 clone_session=0 clean_action=0
app_args=()
while (($#)); do
  case "$1" in
    --new) new_session=1 ;;
    --clone) clone_session=1 ;;
    --clean) clean_action=1 ;;
    -h | --help) print_usage; exit 0 ;;
    --) shift; app_args+=("$@"); break ;;
    *) app_args+=("$1") ;;
  esac
  shift
done

if ((new_session && clone_session)); then
  echo "[dev.sh] --new and --clone are mutually exclusive" >&2
  exit 2
fi
if ((clean_action && (new_session || clone_session))); then
  echo "[dev.sh] --clean runs on its own" >&2
  exit 2
fi

discovery_dir="${TMPDIR:-/tmp}/claudette-dev"
if ((clean_action)); then
  if [[ -d "$discovery_dir" ]]; then
    rm -rf "$discovery_dir"
    echo "[dev.sh] removed $discovery_dir"
  else
    echo "[dev.sh] nothing at $discovery_dir"
  fi
  exit 0
fi

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

# Outside a shell with a toolchain, run under mise (mise.toml pins it).
if ! command -v cargo >/dev/null 2>&1 && [[ -z "${CLAUDETTE_DEV_MISE_REEXEC:-}" ]] \
  && command -v mise >/dev/null 2>&1; then
  export CLAUDETTE_DEV_MISE_REEXEC=1
  exec mise exec -- "$0" ${original_args[@]+"${original_args[@]}"}
fi

find_free_port() {
  local p=$1
  while (exec 3<>"/dev/tcp/127.0.0.1/$p") 2>/dev/null; do
    p=$((p + 1))
  done
  echo "$p"
}
debug_port=$(find_free_port "${CLAUDETTE_DEBUG_PORT_BASE:-19432}")
export CLAUDETTE_EGUI_DEBUG_PORT="$debug_port"

# Shells hosted by Claude Code or Codex can carry short-lived credentials that
# would hide sign-in bugs.
if [[ "${CLAUDETTE_DEV_KEEP_CLAUDE_AUTH_ENV:-}" != 1 ]]; then
  unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN ANTHROPIC_FOUNDRY_API_KEY \
    ANTHROPIC_UNIX_SOCKET AWS_BEARER_TOKEN_BEDROCK CLAUDE_BRIDGE_OAUTH_TOKEN \
    CLAUDE_SESSION_INGRESS_TOKEN_FILE CLAUDE_TRUSTED_DEVICE_TOKEN CLAUDECODE \
    CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR CLAUDE_CODE_ENTRYPOINT \
    CLAUDE_CODE_OAUTH_REFRESH_TOKEN CLAUDE_CODE_OAUTH_SCOPES CLAUDE_CODE_OAUTH_TOKEN \
    CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR CLAUDE_CODE_SESSION_ACCESS_TOKEN \
    CLAUDE_CODE_WEBSOCKET_AUTH_FILE_DESCRIPTOR
fi

# Upstream agent teams are opt-in; --new shows what a new user sees.
if ((new_session)); then
  export CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS="${CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS:-0}"
else
  export CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS="${CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS:-1}"
fi

mkdir -p "$discovery_dir"
if [[ "$(uname -s)" == Darwin ]]; then
  default_data_dir="$HOME/Library/Application Support/claudette"
else
  default_data_dir="${XDG_DATA_HOME:-$HOME/.local/share}/claudette"
fi

sandbox_root=""
if ((new_session)); then
  # All three: the app also reads and writes the Claude CLI's ~/.claude
  # (settings, credentials, plugins).
  sandbox_root="$discovery_dir/new-$$"
  export CLAUDETTE_HOME="$sandbox_root/home"
  export CLAUDETTE_DATA_DIR="$sandbox_root/data"
  export CLAUDE_CONFIG_DIR="$sandbox_root/claude-config"
  mkdir -p "$CLAUDETTE_HOME" "$CLAUDETTE_DATA_DIR" "$CLAUDE_CONFIG_DIR"
fi

if ((clone_session)); then
  command -v rsync >/dev/null 2>&1 || { echo "[dev.sh] --clone needs rsync" >&2; exit 127; }
  src_home="${CLAUDETTE_HOME:-$HOME/.claudette}"
  src_data="${CLAUDETTE_DATA_DIR:-$default_data_dir}"
  src_claude="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
  sandbox_root="$discovery_dir/clone"
  export CLAUDETTE_HOME="$sandbox_root/home"
  export CLAUDETTE_DATA_DIR="$sandbox_root/data"
  export CLAUDE_CONFIG_DIR="$sandbox_root/claude-config"
  mkdir -p "$sandbox_root"

  # Caches, dependencies and build output: the clone exercises Claudette, it
  # does not mirror projects. Names match at any depth.
  excludes=()
  for name in plugins/cache image-cache paste-cache cache .cache logs updates \
    target node_modules bower_components .npm .pnpm-store .yarn/cache .parcel-cache \
    .turbo .swc .vite .next .nuxt .astro .docusaurus .vuepress .vitepress .vercel \
    .netlify .firebase .serverless .nx .rollup.cache .esbuild .nyc_output dist build \
    '*.tsbuildinfo' .venv venv virtualenv __pycache__ .pytest_cache .mypy_cache \
    .ruff_cache .tox .nox .ipynb_checkpoints '*.pyc' '*.pyo' '*.egg-info' .gradle \
    '*.class' obj .stack-work dist-newstyle _build deps _opam .build DerivedData \
    Pods Carthage .bundle .terraform coverage htmlcov .coverage playwright-report \
    test-results '*.o' '*.obj' '*.a' '*.swp' '*.swo' '*~' .DS_Store '._*'; do
    excludes+=("--exclude=$name")
  done

  rsync_clone() {
    local src="$1" dst="$2"
    if [[ ! -d "$src" ]]; then
      echo "[dev.sh] $src is missing; clearing $dst" >&2
      rm -rf "$dst"
    fi
    mkdir -p "$dst"
    [[ -d "$src" ]] || return 0
    rsync -a --delete "${excludes[@]}" "$src/" "$dst/" \
      || echo "[dev.sh] some files under $src were skipped" >&2
  }
  echo "▸ Cloning $src_home, $src_data and $src_claude into $sandbox_root"
  rsync_clone "$src_home" "$sandbox_root/home"
  rsync_clone "$src_data" "$sandbox_root/data"
  rsync_clone "$src_claude" "$sandbox_root/claude-config"
fi

data_dir="${CLAUDETTE_DATA_DIR:-$default_data_dir}"
branch="$(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo unknown)"
discovery_file="$discovery_dir/$$.json"

cleanup() {
  rm -f "$discovery_file"
  # --clone is kept for the next run.
  if ((new_session)) && [[ -n "$sandbox_root" ]]; then
    rm -rf "$sandbox_root"
  fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Paths and branch names can hold quotes: let a JSON encoder write them.
python3 -c '
import json, sys
out, pid, port, started, cwd, branch, data_dir = sys.argv[1:8]
with open(out, "w") as f:
    json.dump({"pid": int(pid), "debug_port": int(port), "cwd": cwd, "branch": branch,
               "started_at": int(started), "claudette_data_dir": data_dir}, f)
' "$discovery_file" "$$" "$debug_port" "$(date +%s)" "$repo_root" "$branch" "$data_dir"

# The documents' block kit and Mermaid, which a debug build reads from kit/.
if [[ ! -s kit/dist/blocks.js || ! -d kit/node_modules/mermaid ]]; then
  if command -v bun >/dev/null 2>&1; then
    (cd kit && bun install --frozen-lockfile && bun run build)
  else
    echo "[dev.sh] bun not found: document blocks and diagrams will not draw" >&2
  fi
fi

# Separate builds: one invocation would unify dependency features.
cargo build -p claudette-cli
cargo build -p claudette-egui
if [[ "${CLAUDETTE_DEV_NO_VOICE:-}" != 1 ]]; then
  cargo build -p claudette-egui --bin claudette-voice --features voice-worker
fi

target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
[[ "$target_dir" == /* ]] || target_dir="$repo_root/$target_dir"
binary="$target_dir/debug/claudette-egui"

echo "▸ Branch:      $branch"
echo "▸ Data dir:    $data_dir"
echo "▸ Debug port:  $debug_port"

# Not `exec`: the trap above has to run when the app quits.
if [[ "$(uname -s)" == Darwin ]]; then
  "$repo_root/scripts/macos-dev-app-runner.sh" "$binary" ${app_args[@]+"${app_args[@]}"}
else
  "$binary" ${app_args[@]+"${app_args[@]}"}
fi
