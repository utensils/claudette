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
#   IOS_SIM_DEVICE   simulator name for `run` (default "iPhone 16"; the newest
#                    available runtime with that name is used)
#
# src-mobile/gen/ is generated and gitignored. Everything the project needs
# lives in tracked files: tauri.conf.json (bundle.iOS) and Info.ios.plist,
# which the Tauri CLI merges into the generated Info.plist.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
mobile="$repo_root/src-mobile"
apple="$mobile/gen/apple"

die() { echo "ios-sim: $*" >&2; exit 1; }
usage() { sed -n '2,15p' "$0" >&2; }

[ "$(uname -s)" = Darwin ] || die "iOS builds need macOS with Xcode"

# mise's toolchain exposes `tauri` (npm CLI); the Nix devshell exposes
# `cargo tauri` / `cargo-tauri`. Same resolution order as scripts/dev.sh.
tauri() {
  if command -v tauri >/dev/null 2>&1; then
    command tauri "$@"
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
  (cd "$mobile" && tauri ios init --ci --skip-targets-install)
}

cmd_build() {
  [ -f "$apple/project.yml" ] || cmd_init
  # --debug: a simulator build is for development, and debug skips the
  # archive and IPA export, which a simulator build cannot sign anyway.
  (cd "$mobile" && tauri ios build --ci --debug --target aarch64-sim)
}

# Newest .app the simulator build produced.
built_app() {
  find "$apple/build" -type d -name '*.app' -path '*iphonesimulator*' -prune 2>/dev/null \
    | xargs -I{} stat -f '%m %N' {} 2>/dev/null | sort -rn | head -1 | cut -d' ' -f2-
}

cmd_run() {
  local name="${IOS_SIM_DEVICE:-iPhone 16}" app udid state bundle_id
  app="$(built_app)"
  [ -n "$app" ] || die "no simulator build under $apple/build; run \`make ios-sim-build\` first"
  bundle_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")"

  # `simctl list` prints runtimes oldest first; take the last exact name match.
  udid="$(xcrun simctl list devices available \
    | awk -v n="$name" 'index($0, "    " n " (") == 1' \
    | tail -1 | sed -E 's/.*\(([0-9A-F-]{36})\).*/\1/')"
  [ -n "$udid" ] || die "no available simulator named \"$name\" (xcrun simctl list devices available)"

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
