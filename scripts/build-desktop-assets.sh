#!/usr/bin/env bash
# Build the desktop app's release assets for one target and collect them in a
# folder, under the names installed apps, latest.json, Homebrew and the AUR
# know. nightly.yml and release-please.yml upload the folder.
#
#   scripts/build-desktop-assets.sh <target-triple> <label> <out-dir>
#
#   macOS    Claudette_<version>_<aarch64|x64>.dmg,
#            Claudette_<aarch64|x64>.app.tar.gz + .sig
#   Linux    Claudette_<version>_<amd64|arm64>.deb + .sig
#   Windows  Claudette_<version>_<x64|arm64>-setup.exe + .sig,
#            claudette-<label>.zip (claudette-app.exe and its two companions)
#
# Environment: TAURI_SIGNING_PRIVATE_KEY[_PASSWORD] (required: without a .sig
# an asset can't enter latest.json); on macOS also what package-egui-macos.sh
# takes, and REQUIRE_DEVELOPER_ID=1 to refuse an ad-hoc signature.
set -euo pipefail

[[ $# -eq 3 ]] || { echo "usage: $0 <target-triple> <label> <out-dir>" >&2; exit 2; }
target="$1" label="$2" out="$3"
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
[[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]] || { echo "TAURI_SIGNING_PRIVATE_KEY is not set" >&2; exit 2; }
mkdir -p "$out"

version="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' src-egui/Cargo.toml | head -n 1)"
base="${CARGO_TARGET_DIR:-target}/$target"
case "$target" in
  x86_64-*) mac=x64 deb=amd64 win=x64 ;;
  aarch64-*) mac=aarch64 deb=arm64 win=arm64 ;;
  *) echo "unsupported target: $target" >&2; exit 2 ;;
esac

case "$target" in
  *-apple-darwin)
    if [[ "${REQUIRE_DEVELOPER_ID:-}" == 1 && ( -z "${APPLE_SIGNING_IDENTITY:-}" || "${APPLE_SIGNING_IDENTITY:-}" == - ) ]]; then
      echo "APPLE_SIGNING_IDENTITY is not set; refusing to publish an ad-hoc signed app" >&2
      exit 2
    fi
    # Signs the archive itself, after stapling.
    scripts/package-egui-macos.sh --target "$target"
    cp "$base/release-egui/Claudette_${version}_$mac.dmg" \
      "$base/release-egui/Claudette_$mac.app.tar.gz" \
      "$base/release-egui/Claudette_$mac.app.tar.gz.sig" "$out/"
    ;;
  *-linux-*)
    scripts/package-egui-linux.sh --target "$target"
    file="$base/release-egui/bundle/deb/Claudette_${version}_$deb.deb"
    scripts/sign-updater-artifact.sh "$file"
    cp "$file" "$file.sig" "$out/"
    ;;
  *-windows-*)
    scripts/package-egui-windows/build.sh --target "$target"
    file="$base/release-egui/bundle/nsis/Claudette_${version}_$win-setup.exe"
    scripts/sign-updater-artifact.sh "$file"
    cp "$file" "$file.sig" "$out/"
    # The portable zip. A bare .exe download trips SmartScreen.
    stage="$(mktemp -d)"
    trap 'rm -rf "$stage"' EXIT
    cp "$base/release-egui/claudette-egui.exe" "$stage/claudette-app.exe"
    cp "$base/release-egui/claudette-voice.exe" "$base/release-egui/claudette.exe" "$stage/"
    zip="$(cd "$out" && pwd)/claudette-$label.zip"
    (cd "$stage" && ZIP_DEST="$(cygpath -w "$zip")" powershell -NoProfile -Command \
      "Compress-Archive -Path 'claudette-app.exe','claudette.exe','claudette-voice.exe' -DestinationPath \$env:ZIP_DEST -Force")
    ;;
  *) echo "unsupported target: $target" >&2; exit 2 ;;
esac
ls -l "$out"
