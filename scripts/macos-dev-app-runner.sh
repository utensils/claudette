#!/usr/bin/env bash
# Run a macOS development build from a signed "Claudette Dev.app".
#
#   scripts/macos-dev-app-runner.sh <binary> [app args...]
#
# TCC enforces speech/microphone permissions through the *responsible* process:
# run from a terminal, that is the terminal, whose Info.plist lacks the privacy
# keys, and the request is refused. So we (1) wrap the built binary in a real
# .app bundle, (2) sign it with the packaged app's entitlements and (3) launch
# it through Launch Services (`open -W`), making it its own responsible process.
if [ -z "${BASH_VERSION:-}" ]; then
  exec /usr/bin/env bash "$0" "$@"
fi

set -euo pipefail

strip_inherited_claude_auth_env() {
  # Keep Launch Services-spawned dev apps from inheriting ephemeral Claude Code
  # auth from Codex/Claude-hosted shells. The app should see only durable user
  # auth from the configured Claude config/keychain.
  if [[ "${CLAUDETTE_DEV_KEEP_CLAUDE_AUTH_ENV:-}" == "1" ]]; then
    return
  fi

  unset ANTHROPIC_API_KEY
  unset ANTHROPIC_AUTH_TOKEN
  unset ANTHROPIC_FOUNDRY_API_KEY
  unset ANTHROPIC_UNIX_SOCKET
  unset AWS_BEARER_TOKEN_BEDROCK
  unset CLAUDE_BRIDGE_OAUTH_TOKEN
  unset CLAUDE_SESSION_INGRESS_TOKEN_FILE
  unset CLAUDE_TRUSTED_DEVICE_TOKEN
  unset CLAUDECODE
  unset CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR
  unset CLAUDE_CODE_ENTRYPOINT
  unset CLAUDE_CODE_OAUTH_REFRESH_TOKEN
  unset CLAUDE_CODE_OAUTH_SCOPES
  unset CLAUDE_CODE_OAUTH_TOKEN
  unset CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR
  unset CLAUDE_CODE_SESSION_ACCESS_TOKEN
  unset CLAUDE_CODE_WEBSOCKET_AUTH_FILE_DESCRIPTOR
}

strip_inherited_claude_auth_env

if [ "$#" -lt 1 ]; then
  echo "usage: macos-dev-app-runner.sh <binary> [app args...]" >&2
  exit 64
fi

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
binary="$1"
shift
app_args=("$@")

if [ ! -f "$binary" ]; then
  echo "built binary not found: $binary" >&2
  exit 66
fi

binary_dir="$(cd "$(dirname "$binary")" && pwd)"
bundle_dir="${CLAUDETTE_DEV_APP_BUNDLE:-$binary_dir/Claudette Dev.app}"
contents_dir="$bundle_dir/Contents"
macos_dir="$contents_dir/MacOS"
resources_dir="$contents_dir/Resources"
# Not `claudette-app`: under that name the updater stages release builds.
bundle_executable="$macos_dir/claudette-egui"
managed_app_pids=()

launched_app_pids() {
  ps -axo pid=,command= | while read -r pid command; do
    if [ -z "$pid" ] || [ "$pid" = "$$" ]; then
      continue
    fi

    case "$command" in
      *"$bundle_executable"*) printf '%s\n' "$pid" ;;
    esac
  done
}

terminate_launched_app() {
  local pids=()
  local pid

  while IFS= read -r pid; do
    [ -n "$pid" ] && pids+=("$pid")
  done < <(launched_app_pids)

  if [ "${#pids[@]}" -gt 0 ]; then
    terminate_app_pids "${pids[@]}"
  fi
}

# shellcheck disable=SC2329 # Invoked by cleanup, which runs from traps.
terminate_managed_app() {
  if [ "${#managed_app_pids[@]}" -gt 0 ]; then
    terminate_app_pids "${managed_app_pids[@]}"
  else
    terminate_launched_app
  fi
}

terminate_app_pids() {
  if [ "$#" -eq 0 ]; then
    return 0
  fi

  local pids=("$@")
  local remaining=()
  local pid
  local _

  kill "${pids[@]}" 2>/dev/null || true

  for _ in {1..50}; do
    remaining=()
    for pid in "${pids[@]}"; do
      if kill -0 "$pid" 2>/dev/null; then
        remaining+=("$pid")
      fi
    done

    if [ "${#remaining[@]}" -eq 0 ]; then
      return 0
    fi

    sleep 0.1
  done

  if [ "${#remaining[@]}" -gt 0 ]; then
    kill -9 "${remaining[@]}" 2>/dev/null || true
  fi
}

# If a prior runner was killed, `open -W` may have
# died while the launched app kept running. Clear that stale copy before the
# next launch so only one dev instance runs.
terminate_launched_app

mkdir -p "$macos_dir" "$resources_dir"
rm -f "$bundle_executable"
cp "$binary" "$bundle_executable"
chmod +x "$bundle_executable"

# The CLI and voice worker, which the app looks for next to its own binary.
for companion in claudette claudette-voice; do
  rm -f "$macos_dir/$companion"
  if [ -x "$binary_dir/$companion" ]; then
    cp "$binary_dir/$companion" "$macos_dir/$companion"
  fi
done

# Claudette app icon for Finder, Dock, and Cmd-Tab (rebuilt only when logo.png changes).
icon_src="$repo_root/assets/logo.png"
icon_icns="$resources_dir/icon.icns"
if [ -f "$icon_src" ] && { [ ! -f "$icon_icns" ] || [ "$icon_src" -nt "$icon_icns" ]; }; then
  icon_work="$(mktemp -d)"
  mkdir -p "$icon_work/icon.iconset"
  for size in 16 32 128 256 512; do
    /usr/bin/sips -z "$size" "$size" "$icon_src" \
      --out "$icon_work/icon.iconset/icon_${size}x$size.png" >/dev/null
    /usr/bin/sips -z "$((size * 2))" "$((size * 2))" "$icon_src" \
      --out "$icon_work/icon.iconset/icon_${size}x$size@2x.png" >/dev/null
  done
  /usr/bin/iconutil -c icns -o "$icon_icns" "$icon_work/icon.iconset"
  rm -rf "$icon_work"
fi

xml_escape() {
  local s="$1"
  s="${s//&/&amp;}"
  s="${s//</&lt;}"
  s="${s//>/&gt;}"
  printf '%s' "$s"
}

usage_plist="$repo_root/src-egui/native/Info.plist"
mic_usage="$(xml_escape "$(/usr/bin/plutil -extract NSMicrophoneUsageDescription raw -o - "$usage_plist")")"
speech_usage="$(xml_escape "$(/usr/bin/plutil -extract NSSpeechRecognitionUsageDescription raw -o - "$usage_plist")")"
local_net_usage="$(xml_escape "$(/usr/bin/plutil -extract NSLocalNetworkUsageDescription raw -o - "$usage_plist")")"

cat >"$contents_dir/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>claudette-egui</string>
  <key>CFBundleIconFile</key>
  <string>icon</string>
  <key>CFBundleIdentifier</key>
  <string>com.claudette.app.dev</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Claudette Dev</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.0.0-dev</string>
  <key>CFBundleVersion</key>
  <string>0</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>$mic_usage</string>
  <key>NSSpeechRecognitionUsageDescription</key>
  <string>$speech_usage</string>
  <key>NSLocalNetworkUsageDescription</key>
  <string>$local_net_usage</string>
  <key>NSBonjourServices</key>
  <array>
    <string>_claudette._tcp</string>
  </array>
</dict>
</plist>
PLIST

if command -v xattr >/dev/null 2>&1; then
  xattr -dr com.apple.quarantine "$bundle_dir" 2>/dev/null || true
fi

if command -v codesign >/dev/null 2>&1; then
  echo "▸ Signing $bundle_dir with src-egui/native/Entitlements.plist"
  codesign --force --deep --sign - \
    --entitlements "$repo_root/src-egui/native/Entitlements.plist" \
    "$bundle_dir"
fi

# Launch via Launch Services so the .app is the responsible process for TCC.
# A FIFO pair forwards the launched app's stdout/stderr back to this runner so
# the terminal shows the app's logs.
log_dir="$(mktemp -d)"
stdout_fifo="$log_dir/stdout"
stderr_fifo="$log_dir/stderr"
mkfifo "$stdout_fifo" "$stderr_fifo"

# shellcheck disable=SC2329 # Invoked by the EXIT/INT/TERM traps below.
cleanup() {
  terminate_managed_app
  rm -rf "$log_dir"
  if [ -n "${open_pid:-}" ] && kill -0 "$open_pid" 2>/dev/null; then
    kill "$open_pid" 2>/dev/null || true
  fi
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT TERM

cat "$stdout_fifo" &
cat_stdout_pid=$!
cat "$stderr_fifo" >&2 &
cat_stderr_pid=$!

env_args=()
# CLAUDETTE_HOME / CLAUDETTE_DATA_DIR / CLAUDE_CONFIG_DIR carry the
# per-instance sandbox path layout that `dev.sh --new` / `--clone`
# write before invoking this runner. Without forwarding them through
# `open --env`, the launched .app reads the OS default paths and
# mutates the user's real ~/.claudette/ + ~/.claude/ even though the
# user explicitly asked for isolation. The rest of the list is the
# normal dev-time wiring (debug port, sandbox switches, tracing knobs).
for var in \
  CLAUDETTE_EGUI_DEBUG_PORT CLAUDETTE_EGUI_NO_BACKGROUND CLAUDETTE_LOOPBACK_SHARE \
  CLAUDETTE_HOME CLAUDETTE_DATA_DIR CLAUDE_CONFIG_DIR CLAUDETTE_LOG_DIR \
  CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS \
  RUST_LOG RUST_BACKTRACE; do
  if [ -n "${!var:-}" ]; then
    env_args+=(--env "$var=${!var}")
  fi
done

echo "▸ Launching $bundle_dir via Launch Services"
# `-n` matters for dev loops: the bundle identifier is stable, so Launch
# Services may otherwise activate an already-running Claudette Dev instance
# and return immediately.
#
# Build the open(1) argv incrementally rather than relying on
# `${arr[@]+"${arr[@]}"}` parameter-substitution tricks. Two reasons:
# (1) `set -u` makes naked `"${empty[@]}"` an "unbound variable" error
#     on bash 3 (still the default /bin/bash on macOS without nix/brew),
#     so we can't just leave the arrays inline.
# (2) Building the array explicitly is unambiguous to the next reader —
#     each element is properly quoted, no mental model of expansion
#     required, and adding a future flag is just an `+=` append.
open_argv=(open -n -W -a "$bundle_dir" --stdout "$stdout_fifo" --stderr "$stderr_fifo")
if [ "${#env_args[@]}" -gt 0 ]; then
  open_argv+=("${env_args[@]}")
fi
open_argv+=(--args)
if [ "${#app_args[@]}" -gt 0 ]; then
  open_argv+=("${app_args[@]}")
fi
"${open_argv[@]}" &
open_pid=$!

for _ in {1..50}; do
  while IFS= read -r pid; do
    already_managed=false
    if [ "${#managed_app_pids[@]}" -gt 0 ]; then
      for managed_pid in "${managed_app_pids[@]}"; do
        if [ "$managed_pid" = "$pid" ]; then
          already_managed=true
          break
        fi
      done
    fi

    if [ "$already_managed" = false ]; then
      managed_app_pids+=("$pid")
    fi
  done < <(launched_app_pids)

  if [ "${#managed_app_pids[@]}" -gt 0 ] || ! kill -0 "$open_pid" 2>/dev/null; then
    break
  fi

  sleep 0.1
done

wait "$open_pid"
exit_code=$?

# Drain any remaining log output before the FIFOs are removed
wait "$cat_stdout_pid" "$cat_stderr_pid" 2>/dev/null || true

exit "$exit_code"
