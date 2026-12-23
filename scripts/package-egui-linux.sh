#!/usr/bin/env bash
# Build Claudette_<version>_<arch>.deb for the egui app, laid out like the
# Tauri bundle it replaces: package `claudette`, /usr/bin/claudette-app and
# /usr/bin/claudette, Claudette.desktop and hicolor `claudette-app` icons.
# The .deb is written with `tar` and printf alone (no dpkg-deb needed).
#
#   scripts/package-egui-linux.sh [--target <triple>]
#   scripts/package-egui-linux.sh --no-build --bin-dir <dir> --out <dir> --arch amd64|arm64
set -euo pipefail
umask 022

root="$(cd "$(dirname "$0")/.." && pwd)"
build=1 target="" bin_dir="" out="" arch=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    --no-build) build=0; shift ;;
    --bin-dir) bin_dir="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --arch) arch="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [[ -z "$arch" ]]; then
  case "${target:-$(uname -m)}" in
    x86_64*) arch=amd64 ;;
    aarch64* | arm64*) arch=arm64 ;;
    *) echo "unsupported architecture: ${target:-$(uname -m)}" >&2; exit 2 ;;
  esac
fi
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$root/src-egui/Cargo.toml" | head -n 1)"
base="${CARGO_TARGET_DIR:-$root/target}${target:+/$target}"

if [[ "$build" == 1 ]]; then
  target_args=()
  [[ -z "$target" ]] || target_args=(--target "$target")
  cd "$root"
  # The documents block kit must exist before the build: build.rs embeds it.
  if command -v bun >/dev/null 2>&1; then
    (cd kit && { [[ -d node_modules ]] || bun install --frozen-lockfile; } && bun run build)
  fi
  # Separate builds: one invocation would unify dependency features.
  CLAUDETTE_EGUI_REQUIRE_KIT=1 cargo build --profile release-egui -p claudette-egui ${target_args[@]+"${target_args[@]}"}
  CLAUDETTE_EGUI_REQUIRE_KIT=1 cargo build --profile release-egui -p claudette-egui \
    --bin claudette-voice --features voice-worker ${target_args[@]+"${target_args[@]}"}
  # The same profile as the app: smaller, and the core is reused.
  cargo build --profile release-egui -p claudette-cli ${target_args[@]+"${target_args[@]}"}
fi

gui="${bin_dir:-$base/release-egui}/claudette-egui"
voice="${bin_dir:-$base/release-egui}/claudette-voice"
cli="${bin_dir:-$base/release-egui}/claudette"
out="${out:-$base/release-egui/bundle/deb}"
for file in "$gui" "$voice" "$cli"; do
  [[ -f "$file" ]] || { echo "missing $file (build it, or drop --no-build)" >&2; exit 1; }
done

gui_bytes="$(wc -c <"$gui" | tr -d ' ')"
echo "claudette-egui ($arch): $gui_bytes bytes" >&2

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
data="$work/data" control="$work/control"

install -d "$data/usr/bin" "$data/usr/share/applications" "$control"
install -m 755 "$gui" "$data/usr/bin/claudette-app"
install -m 755 "$cli" "$data/usr/bin/claudette"
install -m 755 "$voice" "$data/usr/bin/claudette-voice"
for size in 32x32 128x128 256x256 256x256@2; do
  source="$size"
  [[ "$size" != 256x256 && "$size" != 256x256@2 ]] || source=128x128@2x
  install -d "$data/usr/share/icons/hicolor/$size/apps"
  install -m 644 "$root/src-egui/assets/packaging/$source.png" \
    "$data/usr/share/icons/hicolor/$size/apps/claudette-app.png"
done
# StartupWMClass is eframe's app id (`run_native("Claudette", ..)`).
cat >"$data/usr/share/applications/Claudette.desktop" <<'DESKTOP'
[Desktop Entry]
Categories=Development;
Comment=Desktop orchestrator for parallel Claude Code agents
Exec=claudette-app
StartupWMClass=Claudette
Icon=claudette-app
Name=Claudette
Terminal=false
Type=Application
DESKTOP
install -d "$data/usr/share/doc/claudette"
install -m 644 "$root/LICENSE" "$data/usr/share/doc/claudette/copyright"

# `fc-match` (fontconfig) finds faces for scripts the bundled fonts lack.
# winit and glow load the X11, Wayland and GL libraries at run time, so no
# tool can derive them from the binary. libc6 is the build host's floor
# (ubuntu-22.04); Ubuntu 24.04 renamed libasound2 to libasound2t64.
cat >"$control/control" <<CONTROL
Package: claudette
Version: $version
Architecture: $arch
Installed-Size: $(du -ks "$data" | cut -f1)
Maintainer: claudette
Priority: optional
Depends: libc6 (>= 2.35), libgcc-s1, libstdc++6, libasound2t64 | libasound2, libgl1, libegl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, fontconfig
Recommends: git, xdg-utils, pkexec | policykit-1, zenity | kdialog, libnotify-bin
Description: Desktop orchestrator for parallel Claude Code agents
 Run many agents side by side, each in its own git worktree.
CONTROL
(cd "$data" && find . -type f | sed 's|^\./||' | LC_ALL=C sort | while read -r file; do
  if command -v md5sum >/dev/null 2>&1; then md5sum "$file"; else printf '%s  %s\n' "$(md5 -q "$file")" "$file"; fi
done) >"$control/md5sums"

# Root-owned entries, no macOS metadata. GNU and BSD tar spell it differently.
# The payload is xz (every dpkg since 1.15.6 reads it, as does bsdtar in the
# AUR packages): about a third smaller to download than gzip.
if tar --version 2>/dev/null | grep -q GNU; then
  owner=(--owner=0 --group=0 --numeric-owner)
  xz_level=()
  export XZ_OPT=-9
else
  owner=(--uid 0 --gid 0 --numeric-owner)
  xz_level=(--options xz:compression-level=9)
fi
pack() { # dir, archive, compression flags
  local dir="$1" archive="$2"
  shift 2
  COPYFILE_DISABLE=1 tar --format=ustar "${owner[@]}" -C "$dir" "$@" -cf "$archive" .
}
pack "$control" "$work/control.tar.gz" -z
pack "$data" "$work/data.tar.xz" -J ${xz_level[@]+"${xz_level[@]}"}
printf '2.0\n' >"$work/debian-binary"

# A .deb is an `ar` archive with these members in this order. BSD `ar` adds
# its own name table, which dpkg rejects, so the headers are written here.
member() {
  local size
  size="$(($(wc -c <"$work/$1")))"
  printf '%-16s%-12s%-6s%-6s%-8s%-10s`\n' "$1" "$(date +%s)" 0 0 100644 "$size"
  cat "$work/$1"
  if ((size % 2)); then printf '\n'; fi
}
mkdir -p "$out"
deb="$out/Claudette_${version}_$arch.deb"
{
  printf '!<arch>\n'
  member debian-binary
  member control.tar.gz
  member data.tar.xz
} >"$deb"
echo "$deb"
