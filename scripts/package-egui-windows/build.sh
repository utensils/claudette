#!/usr/bin/env bash
# Build Claudette_<version>_<x64|arm64>-setup.exe for the egui app: an NSIS
# setup that replaces a Tauri current-user install (installer.nsi). Runs in
# Git Bash on Windows, or anywhere with `makensis` and `cargo xwin`.
#
#   scripts/package-egui-windows/build.sh --target x86_64-pc-windows-msvc
#   scripts/package-egui-windows/build.sh --target <triple> --no-build [--bin-dir <dir>] [--out <dir>]
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
build=1 target="x86_64-pc-windows-msvc" bin_dir="" out=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    --no-build) build=0; shift ;;
    --bin-dir) bin_dir="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
case "$target" in
  x86_64-*) arch=x64 ;;
  aarch64-*) arch=arm64 ;;
  *) echo "unsupported target: $target" >&2; exit 2 ;;
esac
version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$root/src-egui/Cargo.toml" | head -n 1)"
base="${CARGO_TARGET_DIR:-$root/target}/$target"

# Native Windows builds with cargo; elsewhere cargo-xwin supplies the SDK.
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) cargo_build=(cargo build) windows_host=1 ;;
  *) cargo_build=(cargo xwin build) windows_host=0 ;;
esac
native() {
  if ((windows_host)); then cygpath -w "$1"; else printf '%s' "$1"; fi
}

if [[ "$build" == 1 ]]; then
  cd "$root"
  if command -v bun >/dev/null 2>&1; then
    (cd kit && { [[ -d node_modules ]] || bun install --frozen-lockfile; } && bun run build)
  fi
  if ((!windows_host)); then
    ZIG_LIBC="$("$root/scripts/zig-libc-windows.sh" "$target")"
    export ZIG_LIBC
  fi
  # No Visual C++ redistributable to install, as `tauri-build` arranges.
  export RUSTFLAGS="${RUSTFLAGS:-} -Ctarget-feature=+crt-static"
  CLAUDETTE_EGUI_REQUIRE_KIT=1 "${cargo_build[@]}" --profile release-egui -p claudette-egui --target "$target"
  voice_rustflags="$RUSTFLAGS"
  if [[ "$target" == aarch64-* ]]; then
    # `gemm-f16` (via `candle-core`) emits ARMv8.2 FP16 inline asm.
    voice_rustflags="$voice_rustflags -Ctarget-feature=+fullfp16"
  fi
  RUSTFLAGS="$voice_rustflags" CLAUDETTE_EGUI_REQUIRE_KIT=1 "${cargo_build[@]}" \
    --profile release-egui -p claudette-egui \
    --bin claudette-voice --features voice-worker --target "$target"
  "${cargo_build[@]}" --profile release-egui -p claudette-cli --target "$target"
fi

gui="${bin_dir:-$base/release-egui}/claudette-egui.exe"
voice="${bin_dir:-$base/release-egui}/claudette-voice.exe"
cli="${bin_dir:-$base/release-egui}/claudette.exe"
out="${out:-$base/release-egui/bundle/nsis}"
for file in "$gui" "$voice" "$cli"; do
  [[ -f "$file" ]] || { echo "missing $file (build it, or drop --no-build)" >&2; exit 1; }
done
gui_bytes="$(wc -c <"$gui" | tr -d ' ')"
echo "claudette-egui ($target): $gui_bytes bytes" >&2
mkdir -p "$out"
setup="$out/Claudette_${version}_$arch-setup.exe"
# VIProductVersion takes four numbers: drop any pre-release suffix.
makensis -V2 -INPUTCHARSET UTF8 \
  "-DVERSION=$version" "-DVERSIONQUAD=${version%%[-+]*}.0" \
  "-DGUI=$(native "$gui")" "-DCLI=$(native "$cli")" "-DVOICE=$(native "$voice")" \
  "-DICON=$(native "$root/src-egui/assets/packaging/icon.ico")" \
  "-DOUTFILE=$(native "$setup")" \
  "$(native "$here/installer.nsi")"
echo "$setup"
