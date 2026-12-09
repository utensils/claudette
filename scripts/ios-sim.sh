#!/usr/bin/env bash
# Build and run the iOS app (src-mobile) in the simulator, from a clean
# checkout, with no signing identity. The Makefile's ios-* targets call this.
#
# Usage:
#   scripts/ios-sim.sh setup   # iOS Rust targets + src/ui-mobile deps; checks Apple tools
#   scripts/ios-sim.sh init    # regenerate src-mobile/gen/apple from tauri.conf.json
#   scripts/ios-sim.sh build   # debug simulator build (runs init first if gen/apple is missing)
#   scripts/ios-sim.sh run     # install and launch the last build on a simulator
#
# Environment:
#   IOS_SIM_DEVICE   simulator name for `run`, e.g. "iPhone SE (3rd generation)";
#                    the newest runtime with that name is used. Default: the
#                    first iPhone on the newest installed iOS runtime.
#
# src-mobile/gen/ is generated and gitignored. Everything the project needs
# lives in tracked files: tauri.conf.json (bundle.iOS) and Info.ios.plist,
# which the Tauri CLI merges into the generated Info.plist.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
mobile="$repo_root/src-mobile"
apple="$mobile/gen/apple"

die() { echo "ios-sim: $*" >&2; exit 1; }
usage() { sed -n '2,17p' "$0" >&2; }

[ "$(uname -s)" = Darwin ] || die "iOS builds need macOS with Xcode"

# mise's toolchain exposes `tauri` (npm CLI); the Nix devshell exposes
# `cargo tauri` / `cargo-tauri`. Same resolution order as scripts/dev.sh.
#
# `tauri ios init` writes the command that started it into the Xcode
# project's "Build Rust Code" phase, which Xcode runs from gen/apple. The
# npm CLI started bare records `node <path relative to cwd>`, which does not
# resolve from there; started as a package script (`bun run tauri`) it
# records `bun tauri`, which bun resolves from any directory under
# src-mobile/ through src-mobile/package.json. Callers must run this from
# src-mobile/.
run_tauri() {
  if command -v tauri >/dev/null 2>&1; then
    bun run --silent tauri "$@"
  elif cargo tauri --version >/dev/null 2>&1; then
    cargo tauri "$@"
  elif command -v cargo-tauri >/dev/null 2>&1; then
    cargo-tauri "$@"
  else
    die "no Tauri CLI found; run \`make setup\` (mise) or enter the Nix devshell"
  fi
}

# `tauri ios init` installs missing Apple tools itself with brew (and gem
# with sudo for CocoaPods), which changes the machine behind your back:
# installing libimobiledevice pulls in a new openssl and relinks it. Check
# first and tell the developer what to install instead.
check_apple_tools() {
  local missing=()
  xcodebuild -version >/dev/null 2>&1 || die "Xcode is not installed or not selected (xcode-select -p)"
  command -v xcodegen >/dev/null 2>&1 || missing+=(xcodegen)
  command -v pod >/dev/null 2>&1 || missing+=(cocoapods)
  command -v idevicesyslog >/dev/null 2>&1 || missing+=(libimobiledevice)
  if [ "${#missing[@]}" -gt 0 ]; then
    die "missing ${missing[*]}; install with: brew install ${missing[*]}"
  fi
}

# Xcode 15 and later ship the iOS platform separately. Without the simulator
# runtime that matches the SDK, xcodebuild fails with "Found no destinations
# for the scheme". `run` only needs some iOS runtime.
check_sim_runtime() {
  local want="${1:-}" runtimes
  runtimes="$(xcrun simctl list runtimes available 2>/dev/null | grep -E '^iOS ' || true)"
  if [ -n "$want" ]; then
    grep -qE "^iOS ${want//./\\.} " <<<"$runtimes" \
      || die "no iOS $want simulator runtime (the iphonesimulator SDK's version); install it with: xcodebuild -downloadPlatform iOS"
  else
    [ -n "$runtimes" ] || die "no iOS simulator runtime installed; install one with: xcodebuild -downloadPlatform iOS"
  fi
}

cmd_setup() {
  check_apple_tools
  rustup target add aarch64-apple-ios aarch64-apple-ios-sim
  (cd "$repo_root/src/ui-mobile" && bun install --frozen-lockfile)
}

# Regenerate from scratch so the project only ever reflects tracked config.
# --ci never prompts; with no signing certificate the CLI warns and leaves
# the development team empty, which a simulator build does not need.
cmd_init() {
  check_apple_tools
  rm -rf "$apple"
  (cd "$mobile" && run_tauri ios init --ci --skip-targets-install)
}

cmd_build() {
  check_apple_tools
  check_sim_runtime "$(xcrun --sdk iphonesimulator --show-sdk-version)"
  [ -f "$apple/project.yml" ] || cmd_init
  # The CLI hands xcodebuild only PATH, TMPDIR, CARGO_*, RUST_* and TAURI_*
  # (tauri-cli src/mobile/mod.rs `env_vars`), so RUSTUP_HOME and
  # RUSTUP_TOOLCHAIN (how mise selects its pinned Rust) never reach the
  # "Build Rust Code" phase, and the rustup proxy there falls back to
  # ~/.rustup. Put the selected toolchain's real binaries first on PATH.
  if command -v rustup >/dev/null 2>&1; then
    PATH="$(dirname "$(rustup which cargo)"):$PATH"
    export PATH
  fi
  # --debug: a simulator build is for development, and debug skips the
  # archive and IPA export, which a simulator build cannot sign anyway.
  (cd "$mobile" && run_tauri ios build --ci --debug --target aarch64-sim)
}

# Where `tauri ios build --target aarch64-sim` leaves the app.
built_app() {
  local app
  app="$(find "$apple/build/arm64-sim" -maxdepth 1 -type d -name '*.app' 2>/dev/null | head -1)"
  if [ -n "$app" ]; then echo "$app"; fi
}

cmd_run() {
  local name="${IOS_SIM_DEVICE:-}" app line udid state bundle_id
  check_sim_runtime
  app="$(built_app)"
  [ -n "$app" ] || die "no simulator build; run \`make ios-sim-build\` first"
  bundle_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")"

  # `simctl list` prints runtimes oldest first, so the last match is on the
  # newest runtime. Without IOS_SIM_DEVICE, take that runtime's first iPhone.
  line="$(xcrun simctl list devices available | awk -v n="$name" '
    /^-- / { ios = ($2 == "iOS"); first = 1; next }
    !ios { next }
    n != "" && index($0, "    " n " (") == 1 { hit = $0 }
    n == "" && first && /^    iPhone / { hit = $0; first = 0 }
    END { print hit }')"
  [ -n "$line" ] || die "no available iOS simulator${name:+ named \"$name\"} (xcrun simctl list devices available)"
  udid="$(sed -E 's/.*\(([0-9A-F-]{36})\).*/\1/' <<<"$line")"
  name="$(sed -E 's/^ +(.*) \([0-9A-F-]{36}\).*/\1/' <<<"$line")"

  state="$(xcrun simctl list devices | awk -v u="$udid" 'index($0, u) {print}' | sed -E 's/.*\((Booted|Shutdown|[A-Za-z ]+)\) *$/\1/')"
  if [ "$state" != Booted ]; then
    xcrun simctl boot "$udid"
    echo "ios-sim: booted $name ($udid); stop it with: xcrun simctl shutdown $udid"
  else
    echo "ios-sim: $name ($udid) was already booted; leaving it running"
  fi
  xcrun simctl bootstatus "$udid" -b >/dev/null
  open -a Simulator --args -CurrentDeviceUDID "$udid" || true
  xcrun simctl install "$udid" "$app"
  xcrun simctl launch "$udid" "$bundle_id"
}

case "${1:-}" in
  setup) cmd_setup ;;
  init) cmd_init ;;
  build) cmd_build ;;
  run) cmd_run ;;
  *) usage; exit 2 ;;
esac
