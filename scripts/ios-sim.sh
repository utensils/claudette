#!/usr/bin/env bash
# Build and run the iOS app (src-mobile) in the simulator, from a clean
# checkout, with no signing identity; and build a signed App Store archive
# when the developer has signing set up. The Makefile's ios-* targets call this.
#
# Usage:
#   scripts/ios-sim.sh setup    # iOS Rust targets + src/ui-mobile deps; checks Apple tools
#   scripts/ios-sim.sh init     # regenerate src-mobile/gen/apple from tracked config
#   scripts/ios-sim.sh build    # debug simulator build (runs init first if gen/apple is missing)
#   scripts/ios-sim.sh run      # install and launch the last build on a simulator
#   scripts/ios-sim.sh archive  # signed release IPA for App Store Connect (device, arm64)
#   scripts/ios-sim.sh verify [PATH]   # check an .ipa or .app's version, build number,
#                                      # bundle ID and export-compliance key; an .ipa's
#                                      # profile must be an App Store one. Default: the
#                                      # IPA `archive` left.
#   scripts/ios-sim.sh upload [IPA]    # verify, then upload to App Store Connect / TestFlight
#   scripts/ios-sim.sh redact-log FILE # replace signing values in a build log with ***
#                                      # and fail if any remains (CI, before attaching it)
#
# Environment:
#   IOS_SIM_DEVICE          simulator name for `run`, e.g. "iPhone SE (3rd generation)";
#                           the newest runtime with that name is used. Default: the
#                           first iPhone on the newest installed iOS runtime.
#   IOS_BUILD_NUMBER        CFBundleVersion, an integer unique per upload (CI passes
#                           its run number). Required by `archive`; optional for
#                           `build`, which otherwise uses the marketing version.
#   APPLE_DEVELOPMENT_TEAM  the Apple team ID to sign with. Required by `archive`,
#                           never stored in the repo.
#   APPLE_API_KEY, APPLE_API_ISSUER, APPLE_API_KEY_PATH
#                           an App Store Connect API key: its key ID, issuer ID and
#                           the path of its .p8 file (any name with Xcode 26's
#                           altool; AuthKey_<key ID>.p8 for an older one).
#                           Required by `upload`. For `archive` they are optional
#                           and all-or-nothing: set, the Tauri CLI signs with the key
#                           (how CI signs, .github/workflows/testflight.yml); unset,
#                           with the Apple account signed in to Xcode.
#
# Nothing here prints the value of any of these variables.
#
# The marketing version (CFBundleShortVersionString) is src-mobile/Cargo.toml's
# `version`, which release-please and the nightly stamp keep equal to the
# workspace version. tauri.conf.json has no `version`: the CLI would otherwise
# use 1.0.0 for the Xcode project, so this script passes it with --config.
#
# src-mobile/gen/ is generated and gitignored. Everything the project needs
# lives in tracked files: tauri.conf.json (bundle.iOS) and Info.ios.plist,
# which the Tauri CLI merges into the generated Info.plist; assets/logo.png,
# from which init generates the app icons; and ios/LaunchScreen.storyboard,
# which init copies over the generated one.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
mobile="$repo_root/src-mobile"
apple="$mobile/gen/apple"

# The app's dark background, --app-bg in src/ui-mobile/src/design/theme.css.
# The icon is drawn on it, and ios/LaunchScreen.storyboard uses it too.
app_bg="#1c1815"
icon_source="$repo_root/assets/logo.png"

die() { echo "ios-sim: $*" >&2; exit 1; }
usage() { sed -n '2,38p' "$0" >&2; }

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

# The marketing version: src-mobile/Cargo.toml's `version` line, the line
# nightly.yml stamps and scripts/check-cargo-version-sync.sh checks.
mobile_version() {
  local v
  v="$(sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$mobile/Cargo.toml" | head -1)"
  [[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]] \
    || die "no semver \`version\` in src-mobile/Cargo.toml (found \"$v\")"
  echo "$v"
}

# Configuration merged over tauri.conf.json for init and build. A pre-release
# suffix (a nightly's 0.31.0-dev.5.gabc1234) is dropped by the CLI from
# CFBundleShortVersionString, which Apple wants as three integers.
# CFBundleVersion is IOS_BUILD_NUMBER when set; otherwise the CLI uses the
# version. Not `--build-number`: that appends to the version (0.30.0.7), and
# App Store Connect takes at most three integers.
tauri_config() {
  # Captured on its own line: inside a larger $(...) or string, a failed
  # lookup would not stop the script (errexit is off in command
  # substitutions) and the CLI would get an empty version.
  local json v
  v="$(mobile_version)" || exit 1
  json="{\"version\":\"$v\""
  if [ -n "${IOS_BUILD_NUMBER:-}" ]; then
    [[ "$IOS_BUILD_NUMBER" =~ ^[1-9][0-9]{0,17}$ ]] \
      || die "IOS_BUILD_NUMBER must be a positive integer (got \"$IOS_BUILD_NUMBER\")"
    json+=",\"bundle\":{\"iOS\":{\"bundleVersion\":\"$IOS_BUILD_NUMBER\"}}"
  fi
  echo "$json}"
}

# Icons and launch screen. `tauri ios init` writes Tauri's own logo into the
# asset catalog and a white launch screen, and no setting changes either.
# `tauri icon -o` writes the iOS set under <out>/ios with the asset catalog's
# file names; its desktop and Android output stays in gen/, unused. Both
# steps overwrite, so running them again changes nothing.
apply_branding() {
  local out="$mobile/gen/icons" iconset="$apple/Assets.xcassets/AppIcon.appiconset"
  [ -d "$iconset" ] || die "$iconset is missing; run \`make ios-init\`"
  rm -rf "$out"
  local log
  log="$(cd "$mobile" && run_tauri icon "$icon_source" --ios-color "$app_bg" -o "$out" 2>&1)" \
    || { echo "$log" >&2; die "tauri icon failed"; }
  # The CLI must write exactly the PNG file names the generated catalog
  # holds (its Contents.json refers to those), or some sizes would keep
  # Tauri's logo. Compares the two directory listings, so a CLI bump that
  # renames them fails here.
  diff <(cd "$iconset" && ls -1 ./*.png) <(cd "$out/ios" && ls -1 ./*.png) >/dev/null \
    || die "tauri icon's iOS file names no longer match $iconset; update apply_branding"
  # `tauri icon` draws on --ios-color but still writes an alpha channel, and
  # App Store Connect rejects an icon with one.
  xcrun swift "$repo_root/scripts/ios-flatten-png.swift" "$app_bg" "$out/ios/"*.png
  [ "$(sips -g hasAlpha "$out/ios/AppIcon-512@2x.png" | awk '/hasAlpha/ {print $2}')" = no ] \
    || die "the generated App Store icon still has an alpha channel"
  cp "$out/ios/"*.png "$iconset/"
  echo "ios-sim: app icons generated from ${icon_source#"$repo_root"/} on $app_bg"
  cp "$mobile/ios/LaunchScreen.storyboard" "$apple/LaunchScreen.storyboard"
}

# Regenerate from scratch so the project only ever reflects tracked config.
# --ci never prompts. Without APPLE_DEVELOPMENT_TEAM the CLI warns and leaves
# the development team empty, which a simulator build does not need; with it
# set (only `archive` sets it) the team is written into the project.
cmd_init() {
  check_apple_tools
  local config
  config="$(tauri_config)" || exit 1
  rm -rf "$apple"
  (cd "$mobile" && run_tauri ios init --ci --skip-targets-install --config "$config")
  apply_branding
}

# The CLI hands xcodebuild only PATH, TMPDIR, CARGO_*, RUST_* and TAURI_*
# (tauri-cli src/mobile/mod.rs `env_vars`), so RUSTUP_HOME and
# RUSTUP_TOOLCHAIN (how mise selects its pinned Rust) never reach the
# "Build Rust Code" phase, and the rustup proxy there falls back to
# ~/.rustup. Put the selected toolchain's real binaries first on PATH.
use_selected_rust() {
  if command -v rustup >/dev/null 2>&1; then
    PATH="$(dirname "$(rustup which cargo)"):$PATH"
    export PATH
  fi
}

cmd_build() {
  check_apple_tools
  check_sim_runtime "$(xcrun --sdk iphonesimulator --show-sdk-version)"
  local config
  config="$(tauri_config)" || exit 1
  # A project left signed for a team by `archive` would make this unsigned
  # simulator build try that team's signing; regenerate it without one.
  if [ ! -f "$apple/project.yml" ] || grep -q 'DEVELOPMENT_TEAM' "$apple/project.yml"; then
    (unset APPLE_DEVELOPMENT_TEAM; cmd_init)
  fi
  use_selected_rust
  # --debug: a simulator build is for development, and debug skips the
  # archive and IPA export, which a simulator build cannot sign anyway.
  (cd "$mobile" && unset APPLE_DEVELOPMENT_TEAM && run_tauri ios build --ci --debug --target aarch64-sim --config "$config")
}

# A signed release build for App Store Connect / TestFlight. Needs an Apple
# account signed in to Xcode (Settings > Accounts) with access to the team,
# which lets Xcode's automatic signing create the certificate and profile.
# The team comes only from the environment and is never written to a tracked
# file; gen/apple, which holds it afterwards, is gitignored.
cmd_archive() {
  [ -n "${APPLE_DEVELOPMENT_TEAM:-}" ] \
    || die "set APPLE_DEVELOPMENT_TEAM to your Apple team ID (developer.apple.com > Membership); it is never stored in the repo"
  [[ "$APPLE_DEVELOPMENT_TEAM" =~ ^[A-Z0-9]{10}$ ]] \
    || die "APPLE_DEVELOPMENT_TEAM must be a 10-character team ID of capital letters and digits (value not shown)"
  [ -n "${IOS_BUILD_NUMBER:-}" ] \
    || die "set IOS_BUILD_NUMBER to a build number higher than any already uploaded for this version"
  check_apple_tools
  local config
  config="$(tauri_config)" || exit 1
  # Regenerate so the team is in the whole project, not only the build
  # settings `ios build` refreshes from the environment.
  cmd_init
  use_selected_rust
  # The CLI merges --export-method into a temporary copy of
  # gen/apple/ExportOptions.plist for `xcodebuild -exportArchive`, so the
  # generated file keeps saying `debugging`; `verify` checks the exported IPA.
  (cd "$mobile" && run_tauri ios build --ci --target aarch64 --export-method app-store-connect --config "$config")
  cmd_verify "$(built_ipa)"
  echo "ios-sim: upload it with \`make ios-upload\` (an App Store Connect API key), xcrun altool or Transporter"
}

# Where `archive` leaves the IPA: exactly one, or nothing.
built_ipa() {
  local ipas=()
  if [ -d "$apple/build/arm64" ]; then
    while IFS= read -r f; do ipas+=("$f"); done \
      < <(find "$apple/build/arm64" -maxdepth 1 -type f -name '*.ipa')
  fi
  [ "${#ipas[@]}" -le 1 ] || die "more than one IPA in $apple/build/arm64; remove the stale ones"
  if [ "${#ipas[@]}" -eq 1 ]; then echo "${ipas[0]}"; fi
}

plist_get() { /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null; }

# Checks a built .app or .ipa against tracked config: the marketing version
# (src-mobile/Cargo.toml without a pre-release suffix), the build number
# (IOS_BUILD_NUMBER, when set), the bundle ID (tauri.conf.json) and
# ITSAppUsesNonExemptEncryption = false. For an .ipa, also that it was
# exported for App Store Connect: its embedded profile provisions no
# devices and does not allow debugging (a development or ad hoc export
# would). Prints only these non-secret values; never the profile.
cmd_verify() {
  local path="${1:-}" app work="" plist expect_version expect_id got failed=0
  [ -n "$path" ] || path="$(built_ipa)"
  [ -n "$path" ] || die "nothing to verify: pass an .ipa or .app, or run \`make ios-archive\` first"
  [ -e "$path" ] || die "$path does not exist"
  case "$path" in
    *.ipa)
      work="$(mktemp -d)"
      # shellcheck disable=SC2064 # expand now: $work is local to this function
      trap "rm -rf '$work'" EXIT
      unzip -q "$path" -d "$work" || die "$path is not a readable IPA"
      app="$(find "$work/Payload" -maxdepth 1 -type d -name '*.app' | head -1)"
      [ -n "$app" ] || die "$path has no Payload/*.app"
      ;;
    *.app) app="$path" ;;
    *) die "verify takes an .ipa or an .app (got $path)" ;;
  esac
  plist="$app/Info.plist"
  [ -f "$plist" ] || die "$app has no Info.plist"

  expect_version="$(mobile_version)" || exit 1
  expect_version="${expect_version%%[-+]*}"
  expect_id="$(plutil -extract identifier raw -o - "$mobile/tauri.conf.json")" \
    || die "no identifier in src-mobile/tauri.conf.json"

  check() { # name, expected, actual
    if [ "$2" = "$3" ]; then
      echo "ios-sim: $1 = $3"
    else
      echo "ios-sim: $1 is \"$3\", expected \"$2\"" >&2
      failed=1
    fi
  }
  check CFBundleShortVersionString "$expect_version" "$(plist_get "$plist" CFBundleShortVersionString)"
  got="$(plist_get "$plist" CFBundleVersion || true)"
  if [ -n "${IOS_BUILD_NUMBER:-}" ]; then
    check CFBundleVersion "$IOS_BUILD_NUMBER" "$got"
  else
    echo "ios-sim: CFBundleVersion = $got (IOS_BUILD_NUMBER unset, not checked)"
  fi
  check CFBundleIdentifier "$expect_id" "$(plist_get "$plist" CFBundleIdentifier)"
  check ITSAppUsesNonExemptEncryption false "$(plist_get "$plist" ITSAppUsesNonExemptEncryption)"
  if codesign --verify --strict --deep "$app" 2>/dev/null; then
    echo "ios-sim: code signature = valid (codesign --verify --strict)"
  else
    echo "ios-sim: the code signature does not verify (codesign --verify --strict --deep)" >&2
    failed=1
  fi

  if [ -n "$work" ]; then
    local profile="$app/embedded.mobileprovision" decoded="$work/profile.plist"
    if [ ! -f "$profile" ]; then
      echo "ios-sim: the IPA has no embedded provisioning profile, so it is not signed for distribution" >&2
      failed=1
    elif ! security cms -D -i "$profile" -o "$decoded" 2>/dev/null; then
      echo "ios-sim: could not decode the IPA's provisioning profile" >&2
      failed=1
    elif plist_get "$decoded" ProvisionedDevices >/dev/null \
      || [ "$(plist_get "$decoded" ProvisionsAllDevices)" = true ] \
      || [ "$(plist_get "$decoded" Entitlements:get-task-allow)" = true ]; then
      echo "ios-sim: the IPA's profile is a development, ad hoc or enterprise one, not App Store Connect" >&2
      failed=1
    else
      echo "ios-sim: provisioning profile = App Store distribution (no devices, get-task-allow false)"
      # The team is compared, never printed: APPLE_DEVELOPMENT_TEAM when
      # set, otherwise the profile's own team.
      local team signed_team
      team="${APPLE_DEVELOPMENT_TEAM:-$(plist_get "$decoded" TeamIdentifier:0 || true)}"
      # An unsigned app makes codesign -d fail; the check below then reports it.
      signed_team="$(codesign -d --verbose=2 "$app" 2>&1 | sed -n 's/^TeamIdentifier=//p' || true)"
      if [ -z "$team" ] || [ "$(plist_get "$decoded" Entitlements:application-identifier || true)" != "$team.$expect_id" ]; then
        echo "ios-sim: the profile's application-identifier is not <team>.$expect_id" >&2
        failed=1
      elif [ "$signed_team" != "$team" ]; then
        echo "ios-sim: the app is signed by another team than the profile's or APPLE_DEVELOPMENT_TEAM's" >&2
        failed=1
      else
        echo "ios-sim: application-identifier = <team>.$expect_id, signed by the same team"
      fi
    fi
  fi
  [ "$failed" -eq 0 ] || die "$path does not match the tracked configuration"
  echo "ios-sim: verified ${path#"$repo_root"/}"
}

# The API key variables Tauri reads, checked without printing their values.
require_api_key() {
  local v missing=()
  for v in APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH; do
    [ -n "${!v:-}" ] || missing+=("$v")
  done
  [ "${#missing[@]}" -eq 0 ] || die "set ${missing[*]} (an App Store Connect API key; see src-mobile/README.md)"
  [ -f "$APPLE_API_KEY_PATH" ] || die "APPLE_API_KEY_PATH does not name a file"
}

# altool's arguments for the key file. Xcode 26's altool takes the path
# (--p8-file-path); an older one only searches $API_PRIVATE_KEYS_DIR for
# AuthKey_<key ID>.p8.
altool_key_args() {
  if xcrun altool --help 2>&1 | grep -q -- '--p8-file-path'; then
    echo "--p8-file-path"
  elif [ "$(basename "$APPLE_API_KEY_PATH")" = "AuthKey_${APPLE_API_KEY}.p8" ]; then
    echo "--dir"
  else
    die "this altool has no --p8-file-path; name the key file AuthKey_<APPLE_API_KEY>.p8"
  fi
}

# Uploads to App Store Connect, where it appears in TestFlight once Apple
# has processed it. The build number must be higher than any already
# uploaded for this version.
cmd_upload() {
  local ipa="${1:-}"
  require_api_key
  [ -n "$ipa" ] || ipa="$(built_ipa)"
  [ -n "$ipa" ] || die "no IPA to upload; run \`make ios-archive\` first"
  cmd_verify "$ipa"
  local how key_args=()
  how="$(altool_key_args)" || exit 1
  if [ "$how" = --p8-file-path ]; then key_args=(--p8-file-path "$APPLE_API_KEY_PATH"); fi
  API_PRIVATE_KEYS_DIR="$(dirname "$APPLE_API_KEY_PATH")" xcrun altool --upload-app \
    -f "$ipa" -t ios --apiKey "$APPLE_API_KEY" --apiIssuer "$APPLE_API_ISSUER" ${key_args[@]+"${key_args[@]}"} \
    || die "altool could not upload ${ipa#"$repo_root"/} (its errors are above)"
  echo "ios-sim: uploaded ${ipa#"$repo_root"/} to App Store Connect"
}

# A signed build's log holds the team ID (DEVELOPMENT_TEAM in every
# xcodebuild invocation), the key ID and issuer (xcodebuild's
# -authenticationKey* arguments) and the key's path. GitHub masks secrets in
# its own log view but not in an uploaded file, so CI runs this before
# attaching the log. Replaces each value with *** in place, then fails if any
# value, or any line of the key file's body, is still there. Never prints a
# value. Variables that are unset are skipped.
cmd_redact_log() {
  local log="${1:-}" v found=0
  [ -n "$log" ] && [ -f "$log" ] || die "redact-log needs the path of a log file"
  # The path first: it contains the key ID.
  for v in APPLE_API_KEY_PATH APPLE_DEVELOPMENT_TEAM APPLE_API_KEY APPLE_API_ISSUER; do
    [ -n "${!v:-}" ] || continue
    REDACT="${!v}" perl -pi -e 's/\Q$ENV{REDACT}\E/***/g' "$log"
  done
  for v in APPLE_DEVELOPMENT_TEAM APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH; do
    [ -n "${!v:-}" ] || continue
    if grep -qF -- "${!v}" "$log"; then echo "ios-sim: $v is still in the log" >&2; found=1; fi
  done
  if [ -n "${APPLE_API_KEY_PATH:-}" ] && [ -f "$APPLE_API_KEY_PATH" ]; then
    # The key body: every line but the BEGIN/END armour, ignoring blanks.
    if tr -d '\r' <"$APPLE_API_KEY_PATH" | grep -vE '^-----|^[[:space:]]*$' | grep -qF -f - "$log"; then
      echo "ios-sim: part of the private key is in the log" >&2
      found=1
    fi
  fi
  [ "$found" -eq 0 ] || die "$log still holds a signing value; do not attach it"
  echo "ios-sim: ${log#"$repo_root"/} holds no signing values"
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
  archive) cmd_archive ;;
  verify) cmd_verify "${2:-}" ;;
  upload) cmd_upload "${2:-}" ;;
  redact-log) cmd_redact_log "${2:-}" ;;
  *) usage; exit 2 ;;
esac
