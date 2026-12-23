#!/usr/bin/env bash
# Tests scripts/package-egui-macos.sh on stand-in binaries: the names,
# the icon, the updater archive and its signature, and the notarization retries.
# macOS only; needs a Tauri CLI to make a throwaway key. Then runs the egui
# updater's own checks on the archives (cargo test, `--no-cargo` skips it).
# Nothing real is built, signed with a real identity, or sent anywhere.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

export CARGO_TARGET_DIR="$tmp/target"
export EGUI_RETRY_DELAY=0 EGUI_MERMAID="$tmp/mermaid.min.js"
unset APPLE_SIGNING_IDENTITY APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID APPLE_NOTARY_PROFILE
unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD
out="$CARGO_TARGET_DIR/release-egui"
mkdir -p "$out" "$tmp/bin"
echo '// mermaid' >"$EGUI_MERMAID"
cp /usr/bin/true "$out/claudette-egui"
cp /usr/bin/true "$out/claudette-voice"
cp /usr/bin/true "$out/claudette"

case "$(uname -m)" in arm64) arch=aarch64 ;; *) arch=x64 ;; esac
version="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$ROOT/src-egui/Cargo.toml" | head -n 1)"
package() { "$ROOT/scripts/package-egui-macos.sh" --no-build "$@" >"$tmp/log" 2>&1; }

# ---- names, icon, archive, signature ----------------------------------
if command -v cargo-tauri >/dev/null 2>&1; then tauri=(cargo-tauri tauri)
elif command -v tauri >/dev/null 2>&1; then tauri=(tauri)
else tauri=(bunx @tauri-apps/cli@2)
fi
"${tauri[@]}" signer generate --ci -p "throwaway pass" -w "$tmp/key" >/dev/null
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="throwaway pass"

app="$out/Claudette.app" archive="Claudette_$arch.app.tar.gz"
check() { # key
  TAURI_SIGNING_PRIVATE_KEY="$1" package || { cat "$tmp/log" >&2; fail "packaging"; }
  [[ -x "$app/Contents/MacOS/claudette-app" ]] || fail "no claudette-app"
  [[ "$(plutil -extract CFBundleExecutable raw "$app/Contents/Info.plist")" == claudette-app ]] || fail "CFBundleExecutable"
  [[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" == com.claudette.app ]] || fail "bundle id"
  [[ -s "$out/$archive" && -s "$out/$archive.sig" ]] || fail "no signed $archive"
  [[ -s "$out/Claudette_${version}_$arch.dmg" ]] || fail "no dmg"
  rm -rf "$tmp/icon.iconset"
  iconutil -c iconset -o "$tmp/icon.iconset" "$app/Contents/Resources/icon.icns" || fail "icon"
  [[ -s "$tmp/icon.iconset/icon_512x512@2x.png" ]] || fail "icon has no 1024 px image"
  cp "$out/$archive" "$out/$archive.sig" "$tmp"
}
# The key as its text, then as a path: the workflows may pass either.
check "$(cat "$tmp/key")"
check "$tmp/key"
grep -q "Claudette_$arch.app.tar.gz)" "$ROOT/scripts/build-updater-manifest.sh" || fail "manifest script knows no such archive"

# No key: a signature from an earlier run must not stay beside a new archive.
package --no-dmg || fail "unsigned packaging"
[[ ! -e "$out/$archive.sig" ]] || fail "stale .sig kept"

# ---- notarization retries ---------------------------------------------
# Stand-ins: codesign signs ad hoc whatever the identity, and xcrun answers
# for Apple as $tmp/apple says, one word per submission.
cat >"$tmp/bin/codesign" <<'SH'
#!/usr/bin/env bash
args=()
for a in "$@"; do
  case "$a" in --timestamp) ;; "Test Identity") args+=(-) ;; *) args+=("$a") ;; esac
done
exec /usr/bin/codesign "${args[@]}"
SH
cat >"$tmp/bin/xcrun" <<SH
#!/usr/bin/env bash
[[ "\$1 \$2" == "notarytool submit" ]] || exit 0
echo x >>"$tmp/submissions"
answer="\$(sed -n "\$(wc -l <"$tmp/submissions" | tr -d ' ')p" "$tmp/apple")"
printf '  id: 1234\n  status: %s\n' "\$answer"
[[ "\$answer" != offline ]]
SH
chmod +x "$tmp/bin/codesign" "$tmp/bin/xcrun"
notarize() { # expected submissions, then Apple's answers
  local want="$1"; shift
  printf '%s\n' "$@" >"$tmp/apple"
  : >"$tmp/submissions"
  local status=0
  PATH="$tmp/bin:$PATH" APPLE_SIGNING_IDENTITY="Test Identity" APPLE_NOTARY_PROFILE=none package || status=$?
  [[ "$(wc -l <"$tmp/submissions" | tr -d ' ')" == "$want" ]] || { cat "$tmp/log" >&2; fail "$*: not $want submissions"; }
  return "$status"
}
notarize 4 offline offline Accepted Accepted || { cat "$tmp/log" >&2; fail "two drop-outs should be survived"; }
if notarize 3 offline offline offline; then fail "three drop-outs should fail"; fi
if notarize 1 Invalid Accepted; then fail "a refusal should fail"; fi

# ---- the updater's own checks -----------------------------------------
if [[ "${1:-}" != --no-cargo ]]; then
  unset CARGO_TARGET_DIR
  cd "$ROOT"
  PACKAGED_ARCHIVE="$tmp/$archive" PACKAGED_PUBKEY="$tmp/key.pub" \
    cargo test -p claudette-egui a_packaged_archive -- --ignored
fi
echo "package-egui-macos tests passed"
