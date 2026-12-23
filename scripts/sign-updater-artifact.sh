#!/usr/bin/env bash
# Write <file>.sig with Tauri's signer: base64 of a minisign signature, which
# installed Tauri apps and claudette-egui both verify with the same public key.
#
#   scripts/sign-updater-artifact.sh <file>
#
# TAURI_SIGNING_PRIVATE_KEY (the key's text, or a path to it) and
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD, as tauri-action takes them. The key goes
# through the environment, never the command line.
set -euo pipefail

[[ $# -eq 1 && -f "$1" ]] || { echo "usage: $0 <file>" >&2; exit 2; }
file="$1" key="${TAURI_SIGNING_PRIVATE_KEY:-}"
[[ -n "$key" ]] || { echo "$0: TAURI_SIGNING_PRIVATE_KEY is not set" >&2; exit 2; }

# cargo-tauri last: nixpkgs' 2.9.6 panics in `signer sign`.
if command -v tauri >/dev/null 2>&1; then signer=(tauri)
elif command -v bunx >/dev/null 2>&1; then signer=(bunx @tauri-apps/cli@2)
elif command -v npx >/dev/null 2>&1; then signer=(npx --yes @tauri-apps/cli@2)
elif command -v cargo-tauri >/dev/null 2>&1; then signer=(cargo-tauri tauri)
else echo "$0: no Tauri CLI to sign with" >&2; exit 2
fi
# A key on a path is shorter than any key's text.
if [[ "${#key}" -lt 1024 && -f "$key" ]]; then key="$(cat "$key")"; fi

rm -f "$file.sig"
# `signer sign` has read the key under both names.
env -u TAURI_PRIVATE_KEY_PATH -u TAURI_SIGNING_PRIVATE_KEY_PATH \
  TAURI_PRIVATE_KEY="$key" TAURI_SIGNING_PRIVATE_KEY="$key" \
  TAURI_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" \
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" \
  "${signer[@]}" signer sign "$file" >/dev/null
[[ -s "$file.sig" ]] || { echo "$0: no signature written for $file" >&2; exit 1; }
