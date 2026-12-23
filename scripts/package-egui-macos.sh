#!/usr/bin/env bash
# Build and package the native egui desktop shell as a macOS .app, .dmg and
# updater archive.
#
# The names are the ones installed Tauri apps, build-updater-manifest.sh and the
# Homebrew cask expect: Claudette.app, Contents/MacOS/claudette-app,
# Claudette_<version>_<arch>.dmg and Claudette_<arch>.app.tar.gz, where <arch>
# is aarch64 or x64.
# Everything lands in target/[<triple>/]release-egui. The app also holds:
#
#     Contents/Info.plist          bundle id, version, privacy usage strings
#     Contents/MacOS/claudette-voice   local transcription, on demand
#     Contents/MacOS/claudette     the CLI (Tauri's only `externalBin`); the
#                                  Settings › Command line installer finds it
#                                  next to the GUI binary
#     Contents/Resources/icon.icns
#     Contents/Resources/mermaid.min.js.gz
#
# The .dmg is the app plus an /Applications link. The .app.tar.gz is what the
# in-app updaters install; it gets a .sig when the signer key is set.
#
# Usage:
#   scripts/package-egui-macos.sh [--target <triple>] [--no-build] [--no-dmg]
#
#   --target    Rust target triple (default: the host; output in target/release-egui)
#   --no-build  package binaries that are already built
#   --no-dmg    skip the .dmg
#
# Environment:
#   CARGO                   cargo to build with (default: cargo; run inside the
#                           Nix devshell, which provides Zig 0.15.2 for libghostty-vt)
#   EGUI_BUNDLE_ID          override the bundle id (default: com.claudette.app,
#                           Tauri's identifier, so TCC grants and keychain items carry over)
#   APPLE_SIGNING_IDENTITY  codesign identity. Unset or "-": ad-hoc signature (local
#                           runs). Set: hardened runtime, secure timestamp and
#                           src-egui/native/Entitlements.plist, then notarization when
#                           credentials are present.
#   APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID
#                           notarytool credentials (the names tauri-action uses)
#   APPLE_NOTARY_PROFILE    or a `notarytool store-credentials` keychain profile
#   TAURI_SIGNING_PRIVATE_KEY, TAURI_SIGNING_PRIVATE_KEY_PASSWORD
#                           the updater's minisign key (its text, or a path to it), as
#                           tauri-action takes them. Unset: no .sig, so the archive
#                           can't enter latest.json.
#   EGUI_RETRY_DELAY        seconds before a failed signing or notarization step is
#                           tried again, doubled for the last try (default 15)
#   EGUI_MERMAID            a mermaid.min.js to bundle instead of kit's
#   CARGO_TARGET_DIR        cargo's output folder, instead of target/
#
# claudette-egui, claudette-voice, and the bundled claudette CLI are all built
# with `--profile release-egui` (the shipping profile in the root Cargo.toml),
# so they land in target/[<triple>/]release-egui and share the compiled core.
#
# The documents block kit (kit/dist/blocks.js) is embedded into the binary by
# src-egui/build.rs at compile time (not read from the bundle), so this script builds
# it with bun first when bun is available; without bun it warns and packages a binary
# whose browser exports leave `cd-*` blocks undrawn.
#
# Never touches a running app: everything is written to fresh paths under target/.
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "package-egui-macos.sh: macOS only" >&2
  exit 1
fi

repo_root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$repo_root"

target=""
build=1
dmg=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) target="${2:?--target needs a triple}"; shift 2 ;;
    --no-build) build=0; shift ;;
    --no-dmg) dmg=0; shift ;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d'; exit 0 ;;
    *) echo "package-egui-macos.sh: unknown argument: $1" >&2; exit 2 ;;
  esac
done

CARGO="${CARGO:-cargo}"
identity="${APPLE_SIGNING_IDENTITY:--}"

target_dir="${CARGO_TARGET_DIR:-target}"
if [[ -n "$target" ]]; then
  out="$target_dir/$target/release-egui"
  cli_out="$target_dir/$target/release-egui"
  target_args=(--target "$target")
else
  out="$target_dir/release-egui"
  cli_out="$target_dir/release-egui"
  target_args=()
fi
case "${target:-$(uname -m)}" in
  aarch64*|arm64*) arch=aarch64 ;;
  x86_64*) arch=x64 ;;
  *) echo "package-egui-macos.sh: unsupported architecture: ${target:-$(uname -m)}" >&2; exit 2 ;;
esac

plist_get() { /usr/bin/plutil -extract "$2" raw -o - "$1"; }
bytes() { /usr/bin/stat -f %z "$1"; }
tree_bytes() { find "$1" -type f -exec /usr/bin/stat -f %z {} + | awk '{s += $1} END {print s + 0}'; }

version="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' src-egui/Cargo.toml | head -n 1)"
[[ -n "$version" ]] || { echo "could not read the version from src-egui/Cargo.toml" >&2; exit 1; }
# CFBundle*Version must be dot-separated integers: drop a pre-release or
# build suffix (nightly stamps versions like 0.31.0-dev.12.gabc1234).
bundle_version="${version%%[-+]*}"

app_name=Claudette gui_name=claudette-app volume=Claudette
dmg_name="Claudette_${version}_$arch.dmg" archive_name="Claudette_$arch.app.tar.gz"

work="$(mktemp -d "${TMPDIR:-/tmp}/claudette-egui-package.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# The identifier and floor installed Tauri apps have.
bundle_id="${EGUI_BUNDLE_ID:-com.claudette.app}"
base_min_macos=11.0
# The usage strings and Bonjour services, also embedded in the bare binary.
usage_plist=src-egui/native/Info.plist
mic_usage="$(plist_get "$usage_plist" NSMicrophoneUsageDescription)"
speech_usage="$(plist_get "$usage_plist" NSSpeechRecognitionUsageDescription)"
network_usage="$(plist_get "$usage_plist" NSLocalNetworkUsageDescription)"
bonjour_service="$(plist_get "$usage_plist" NSBonjourServices.0)"

if [[ "$build" == 1 ]]; then
  # Separate invocations: building all targets together unifies their
  # dependency features (claudette-server's defaults, for one), which would
  # change, and grow, the GUI binary that the size cap is measured on.
  echo "==> cargo build --profile release-egui -p claudette-egui ${target_args[*]-}"
  # The documents block kit must exist before the build: build.rs embeds it.
  if command -v bun >/dev/null 2>&1; then
    echo "==> building the documents block kit"
    (cd kit && { [[ -d node_modules ]] || bun install --frozen-lockfile; } && bun run build)
  elif [[ ! -s kit/dist/blocks.js ]]; then
    echo "error: bun not found and kit/dist/blocks.js is missing; install bun or prebuild the kit" >&2
    exit 1
  fi
  CLAUDETTE_EGUI_REQUIRE_KIT=1 "$CARGO" build --profile release-egui -p claudette-egui ${target_args[@]+"${target_args[@]}"}
  echo "==> building offline dictation worker"
  CLAUDETTE_EGUI_REQUIRE_KIT=1 "$CARGO" build --profile release-egui -p claudette-egui \
    --bin claudette-voice --features voice-worker ${target_args[@]+"${target_args[@]}"}
  # The bundled CLI takes the shipping profile too: about 3 MB smaller, and it
  # reuses the core crate and C libraries already built for the app.
  echo "==> cargo build --profile release-egui -p claudette-cli ${target_args[*]-}"
  "$CARGO" build --profile release-egui -p claudette-cli ${target_args[@]+"${target_args[@]}"}
fi

gui="$out/claudette-egui"
cli="$cli_out/claudette"
voice="$out/claudette-voice"
for f in "$gui" "$cli" "$voice"; do
  [[ -x "$f" ]] || { echo "missing $f (build it, or drop --no-build)" >&2; exit 1; }
done

gui_bytes="$(bytes "$gui")"

# LSMinimumSystemVersion: the higher of the floor above and what the binary
# was actually built for (LC_BUILD_VERSION minos), so the bundle never
# claims an OS the binary cannot load on.
bin_min_macos="$(otool -l "$gui" | awk '/LC_BUILD_VERSION/ {f = 1} f && $1 == "minos" {print $2; exit}')"
min_macos="$(printf '%s\n%s\n' "$base_min_macos" "${bin_min_macos:-$base_min_macos}" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)"

app="$out/$app_name.app"
echo "==> assembling $app ($bundle_id $version, macOS $min_macos+)"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$gui" "$app/Contents/MacOS/$gui_name"
cp "$cli" "$app/Contents/MacOS/claudette"
cp "$voice" "$app/Contents/MacOS/claudette-voice"
mkdir "$work/icon.iconset"
for size in 16 32 128 256 512; do
  /usr/bin/sips -z "$size" "$size" assets/logo.png \
    --out "$work/icon.iconset/icon_${size}x$size.png" >/dev/null
  /usr/bin/sips -z "$((size * 2))" "$((size * 2))" assets/logo.png \
    --out "$work/icon.iconset/icon_${size}x$size@2x.png" >/dev/null
done
/usr/bin/iconutil -c icns -o "$app/Contents/Resources/icon.icns" "$work/icon.iconset"
# Draws ```mermaid fences in the web view (src-egui/src/webview/diagrams.rs).
# A file here rather than in the binary, which has a size cap.
mermaid="${EGUI_MERMAID:-kit/node_modules/mermaid/dist/mermaid.min.js}"
if [[ ! -s $mermaid && -z "${EGUI_MERMAID:-}" ]] && command -v bun >/dev/null 2>&1; then
  (cd kit && bun install --frozen-lockfile)
fi
if [[ ! -s $mermaid ]]; then
  echo "error: $mermaid is missing; run 'bun install' in kit" >&2
  exit 1
fi
# Gzipped: 2.3 MB less on disk; the app inflates it while diagrams are drawn.
gzip -9 -n -c "$mermaid" >"$app/Contents/Resources/mermaid.min.js.gz"

xml_escape() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Claudette</string>
  <key>CFBundleExecutable</key>
  <string>$gui_name</string>
  <key>CFBundleIconFile</key>
  <string>icon</string>
  <key>CFBundleIdentifier</key>
  <string>$(xml_escape "$bundle_id")</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Claudette</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>ClaudetteEguiVersion</key>
  <string>$(xml_escape "$version")</string>
  <key>CFBundleShortVersionString</key>
  <string>$(xml_escape "$bundle_version")</string>
  <key>CFBundleVersion</key>
  <string>$(xml_escape "$bundle_version")</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key>
  <string>$(xml_escape "$min_macos")</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>$(xml_escape "$mic_usage")</string>
  <key>NSSpeechRecognitionUsageDescription</key>
  <string>$(xml_escape "$speech_usage")</string>
  <key>NSLocalNetworkUsageDescription</key>
  <string>$(xml_escape "$network_usage")</string>
  <key>NSBonjourServices</key>
  <array>
    <string>$(xml_escape "$bonjour_service")</string>
  </array>
</dict>
</plist>
PLIST
/usr/bin/plutil -lint "$app/Contents/Info.plist" >/dev/null
printf 'APPL????' >"$app/Contents/PkgInfo"

has_notary_credentials() {
  [[ -n "${APPLE_NOTARY_PROFILE:-}" ]] \
    || [[ -n "${APPLE_ID:-}" && -n "${APPLE_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]
}

# Up to three tries: Apple's timestamp and notary services drop out now and
# then. Status 2 means Apple's answer was no, which another try won't change.
retry() {
  local try=1 delay="${EGUI_RETRY_DELAY:-15}" status
  while true; do
    status=0
    "$@" || status=$?
    [[ "$status" != 0 ]] || return 0
    if [[ "$status" == 2 || "$try" == 3 ]]; then return "$status"; fi
    echo "==> try $try of 3 failed ($1); again in ${delay}s" >&2
    sleep "$delay"
    try=$((try + 1)) delay=$((delay * 2))
  done
}

# `codesign`'s own status 2 is a usage error, so retry's meaning holds.
sign() { codesign --force --timestamp --sign "$identity" "$@"; }

notarize() {
  # $1: a .zip or .dmg to submit. Caller must check has_notary_credentials first;
  # a failure left after the retries is a hard packaging error.
  local args=()
  if [[ -n "${APPLE_NOTARY_PROFILE:-}" ]]; then
    args=(--keychain-profile "$APPLE_NOTARY_PROFILE")
  elif [[ -n "${APPLE_ID:-}" && -n "${APPLE_PASSWORD:-}" && -n "${APPLE_TEAM_ID:-}" ]]; then
    args=(--apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID")
  else
    echo "error: notarize called without credentials" >&2
    return 1
  fi
  echo "==> notarizing $(basename "$1")"
  local log="$work/notary.log" status=0 id
  xcrun notarytool submit "$1" --wait "${args[@]}" 2>&1 | tee "$log" || status=$?
  if grep -qE 'status: (Invalid|Rejected)' "$log"; then
    id="$(awk '$1 == "id:" {print $2; exit}' "$log")"
    xcrun notarytool log "$id" "${args[@]}" >&2 || true
    echo "error: Apple refused to notarize $(basename "$1")" >&2
    return 2
  fi
  [[ "$status" == 0 ]] || return 1
}

notarized=0
if [[ "$identity" == "-" ]]; then
  echo "==> ad-hoc signing (set APPLE_SIGNING_IDENTITY for a Developer ID signature)"
  codesign --force --deep --sign - "$app"
else
  echo "==> signing with \"$identity\" (hardened runtime)"
  # Inside out: the CLI and worker first, then the app with its entitlements (the
  # microphone and speech recognition, which the hardened runtime gates).
  retry sign --options runtime "$app/Contents/MacOS/claudette"
  retry sign --options runtime "$app/Contents/MacOS/claudette-voice"
  retry sign --options runtime --entitlements src-egui/native/Entitlements.plist "$app"
fi
codesign --verify --deep --strict --verbose=2 "$app"

if [[ "$identity" != "-" ]]; then
  if has_notary_credentials; then
    zip="$work/$app_name.app.zip"
    ditto -c -k --keepParent "$app" "$zip"
    retry notarize "$zip"
    retry xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    notarized=1
    rm -f "$zip"
  else
    echo "==> no notarytool credentials; skipping notarization"
  fi
fi

# The updater archive, from the stapled app. Both updaters unpack it with tools
# that would write AppleDouble `._` entries out as files, which breaks the
# signature, so leave extended attributes out.
archive="$out/$archive_name"
rm -f "$archive" "$archive.sig"
echo "==> packing $archive"
COPYFILE_DISABLE=1 GZIP=-9 /usr/bin/tar --no-xattrs --no-mac-metadata -C "$out" -czf "$archive" "$app_name.app"
/usr/bin/tar -tzf "$archive" >"$work/archive.txt"
if grep -E '(^|/)\._' "$work/archive.txt" >&2 || grep -vE "^$app_name\.app/" "$work/archive.txt" >&2; then
  echo "error: $archive must hold $app_name.app and no ._ files" >&2
  exit 1
fi
mkdir "$work/unpacked"
/usr/bin/tar -xzf "$archive" -C "$work/unpacked"
codesign --verify --deep --strict "$work/unpacked/$app_name.app"
rm -rf "$work/unpacked"

if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
  echo "==> signing $archive_name for the updater"
  scripts/sign-updater-artifact.sh "$archive"
else
  echo "==> no TAURI_SIGNING_PRIVATE_KEY; the updater archive stays unsigned"
fi

dmg_path=""
if [[ "$dmg" == 1 ]]; then
  dmg_path="$out/$dmg_name"
  stage="$work/dmg"
  mkdir "$stage"
  ditto "$app" "$stage/$app_name.app"
  ln -s /Applications "$stage/Applications"
  rm -f "$dmg_path"
  echo "==> creating $dmg_path"
  hdiutil create -quiet -volname "$volume" -srcfolder "$stage" -ov \
    -fs HFS+ -format ULMO "$dmg_path"
  if [[ "$identity" != "-" ]]; then
    retry sign "$dmg_path"
    if [[ "$notarized" == 1 ]]; then
      retry notarize "$dmg_path"
      retry xcrun stapler staple "$dmg_path"
      xcrun stapler validate "$dmg_path"
    fi
  fi
  hdiutil verify -quiet "$dmg_path"
fi

echo
echo "claudette-voice worker: $(bytes "$voice") bytes"
echo "$gui_name binary:  $gui_bytes bytes"
echo "claudette CLI:         $(bytes "$cli") bytes"
echo "$app_name.app:    $(tree_bytes "$app") bytes ($(du -sh "$app" | cut -f1) on disk)"
echo "$archive_name: $(bytes "$archive") bytes"
[[ -z "$dmg_path" ]] || echo "$dmg_name:    $(bytes "$dmg_path") bytes"
