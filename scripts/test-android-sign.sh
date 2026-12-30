#!/usr/bin/env bash
# Tests scripts/android-sign.sh and the split between building and signing in
# .github/workflows/android.yml. Needs a JDK (keytool, jarsigner, jar), not
# the Android SDK: apksigner and zipalign are stand-ins here, and the
# Mobile (Android) CI job runs the script with the real ones.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
workflow="$repo_root/.github/workflows/android.yml"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
jdk() { if [ -n "${JAVA_HOME:-}" ]; then echo "$JAVA_HOME/bin/$1"; else echo "$1"; fi; }

pass=throwaway-test-password
keystore() { # file, name
  "$(jdk keytool)" -genkeypair -keystore "$1" -storetype PKCS12 -alias test -keyalg RSA -keysize 2048 \
    -validity 2 -storepass "$pass" -keypass "$pass" -dname "CN=$2" 2>/dev/null
}
keystore "$tmp/key.p12" "Claudette test"
keystore "$tmp/other.p12" "Someone else"

# The script alone in a directory, as the signing job has it.
mkdir "$tmp/alone" "$tmp/tools"
cp "$repo_root/scripts/android-sign.sh" "$tmp/alone/"

# apksigner: `sign` copies the APK; `verify` reports the certificate in
# $tmp/signer. zipalign: fails if it inherits a password.
cat > "$tmp/tools/apksigner" <<STUB
#!/usr/bin/env bash
if [ "\$1" = verify ]; then echo "Signer #1 certificate SHA-256 digest: \$(cat "$tmp/signer")"; exit; fi
while [ "\$1" != --out ]; do shift; done
cp "\$3" "\$2"
STUB
cat > "$tmp/tools/zipalign" <<STUB
#!/usr/bin/env bash
! env | grep -qF "$pass"
STUB
chmod +x "$tmp/tools/"*

run() {
  env -i PATH="$PATH" HOME="$HOME" ${JAVA_HOME:+JAVA_HOME="$JAVA_HOME"} \
    ANDROID_BUILD_TOOLS="$tmp/tools" ANDROID_BUILD_NUMBER=7 ANDROID_KEY_ALIAS=test \
    ANDROID_KEYSTORE_PATH="$tmp/key.p12" ANDROID_KEYSTORE_PASSWORD="${KS_PASS-$pass}" ANDROID_KEY_PASSWORD="$pass" \
    "$tmp/alone/android-sign.sh" "$@" > "$tmp/out" 2>&1
}

fresh() { # a new directory of unsigned files, and the right signer
  rm -rf "$tmp/in" "$tmp/signed"
  mkdir "$tmp/in"
  echo app > "$tmp/payload"
  # No META-INF/MANIFEST.MF, like the AAB Gradle leaves.
  "$(jdk jar)" cfM "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.aab" -C "$tmp" payload
  cp "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.aab" "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.apk"
  run fingerprint
  cp "$tmp/out" "$tmp/signer"
}

n=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
not_ok() { echo "not ok - $1" >&2; cat "$tmp/out" >&2; exit 1; }
refuses() { # name, message
  if run sign "$tmp/in" "$tmp/signed"; then not_ok "$1: it signed"; fi
  grep -qF -- "$2" "$tmp/out" || not_ok "$1: wrong message"
  ok "$1"
}

fresh
run sign "$tmp/in" "$tmp/signed" || not_ok "signs both files with only this script present"
[ "$(cd "$tmp/signed" && echo *)" = "Claudette-1.2.3-dev.4-7.aab Claudette-1.2.3-dev.4-7.apk" ] || not_ok "names of the signed files"
ok "signs both files with only this script present"
if grep -qF "$pass" "$tmp/out"; then not_ok "prints no password"; fi
ok "prints no password"

KS_PASS=wrong-password refuses "refuses a wrong password" "check ANDROID_KEYSTORE_PASSWORD"
if grep -qF wrong-password "$tmp/out"; then not_ok "shows the wrong password"; fi
KS_PASS="" refuses "names a missing variable" "set ANDROID_KEYSTORE_PASSWORD"

fresh; touch "$tmp/in/extra.sh"
refuses "refuses an extra file" "unexpected entry"
fresh; rm "$tmp/in/"*.aab
refuses "refuses a missing AAB" "expected one unsigned APK and one unsigned AAB"
fresh; mv "$tmp/in/"*.aab "$tmp/in/Claudette-9.9.9-7-unsigned.aab"
refuses "refuses files with different names" "different names"
fresh; for e in apk aab; do mv "$tmp/in/"*".$e" "$tmp/in/Claudette-1.2.3-8-unsigned.$e"; done
refuses "refuses another build's files" "not from build 7"
fresh; mv "$tmp/in/"*.apk "$tmp/real.apk"; ln -s "$tmp/real.apk" "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.apk"
refuses "refuses a symbolic link" "unexpected entry"
fresh; "$(jdk jarsigner)" -keystore "$tmp/other.p12" -storepass "$pass" "$tmp/in/"*.aab test >/dev/null 2>&1
refuses "refuses an AAB that is already signed" "already signed"
fresh; printf '%064d\n' 0 > "$tmp/signer"
refuses "refuses an APK signed by another key" "not signed by the keystore's certificate alone"

# The workflow: the secrets are only in the `sign` job, and that job runs
# nothing from the ref that is built.
job() { awk -v want="$1" '/^  [a-z-]+:$/ { on = ($1 == want ":") } on' "$workflow" | sed -E 's/(^|[[:space:]])#.*//'; }
sed -E 's/(^|[[:space:]])#.*//' "$workflow" > "$tmp/workflow"
job sign > "$tmp/out"
[ -s "$tmp/out" ] || not_ok "android.yml has a sign job"
secret_uses() { grep -cE '\$\{\{[^}]*secrets|secrets: ' "$1" || true; }
if [ "$(secret_uses "$tmp/out")" -eq 0 ] || [ "$(secret_uses "$tmp/workflow")" -ne "$(secret_uses "$tmp/out")" ]; then
  not_ok "a job other than sign uses a secret"
fi
if [ "$(grep 'environment:' "$tmp/workflow")" != "    environment: android-release" ] \
  || ! grep -q '^    environment: android-release$' "$tmp/out"; then
  not_ok "the android-release environment is not on the sign job alone"
fi
ok "only the sign job has the environment and its secrets"
if grep -nE 'resolve\.outputs|inputs\.ref|\./\.github/|make |cargo|gradle|bun |rust-cache|actions/cache|emulator' "$tmp/out"; then
  not_ok "the sign job uses the ref it signs, or a build tool"
fi
ok "the sign job runs nothing from the ref it signs"
if grep -E '^[[:space:]]*(- )?uses:' "$workflow" | grep -vE 'uses: (\./|[^@ ]+@[0-9a-f]{40} # )'; then not_ok "an action is not pinned by commit SHA"; fi
ok "every action is pinned by commit SHA"
echo "all $n tests passed"
