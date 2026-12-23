#!/usr/bin/env bash
# Write the libc file Zig needs to cross-compile Ghostty's VT library for
# Windows, from the SDK cargo-xwin downloads, and print its path. Use it as
#
#   export ZIG_LIBC="$(scripts/zig-libc-windows.sh <target-triple>)"
set -euo pipefail

case "${1:-}" in
  x86_64-pc-windows-msvc) arch=x86_64 ;;
  aarch64-pc-windows-msvc) arch=aarch64 ;;
  *) echo "usage: $0 {x86_64|aarch64}-pc-windows-msvc" >&2; exit 2 ;;
esac

if [[ -n "${XWIN_CACHE_DIR:-}" ]]; then cache="$XWIN_CACHE_DIR"
elif [[ "$(uname -s)" == Darwin ]]; then cache="$HOME/Library/Caches/cargo-xwin"
else cache="${XDG_CACHE_HOME:-$HOME/.cache}/cargo-xwin"
fi
sdk="$cache/xwin"
[[ -d "$sdk/crt/lib/$arch" ]] || cargo xwin cache xwin >&2
[[ -d "$sdk/crt/lib/$arch" ]] || { echo "$0: no Windows SDK for $arch in $sdk" >&2; exit 1; }

file="$cache/zig-libc-$arch.txt"
cat >"$file" <<EOF
include_dir=$sdk/sdk/include/ucrt
sys_include_dir=$sdk/crt/include
crt_dir=$sdk/sdk/lib/ucrt/$arch
msvc_lib_dir=$sdk/crt/lib/$arch
kernel32_lib_dir=$sdk/sdk/lib/um/$arch
gcc_dir=
EOF
echo "$file"
