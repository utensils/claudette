#!/usr/bin/env bash
# Tests scripts/android-sign.sh and the split between building and signing in
# .github/workflows/android.yml. Needs a JDK (keytool, jarsigner, jar), not
# the Android SDK: apksigner, aapt2 and zipalign are stand-ins here, and the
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

# Other processes can read a command's arguments, so no tool may get a
# password as one. `broken <what>` makes one tool misbehave.
broken() { [ -z "$1" ] || touch "$tmp/broken-$1"; }
cat > "$tmp/guard" <<GUARD
for a in "\$@"; do case "\$a" in *"$pass"*) echo "a password in the arguments of \$0" >&2; exit 9 ;; esac; done
broken() { [ -e "$tmp/broken-\$1" ]; }
GUARD

# The JDK's own tools behind that guard.
mkdir -p "$tmp/jdk/bin"
real_keytool="$(command -v "$(jdk keytool)")"
real_jarsigner="$(command -v "$(jdk jarsigner)")"
cat > "$tmp/jdk/bin/keytool" <<STUB
#!/usr/bin/env bash
. "$tmp/guard"
if [ "\$1" = -printcert ] && broken aab-signer; then printf 'SHA256: %064d\n' 0; exit; fi
exec "$real_keytool" "\$@"
STUB
cat > "$tmp/jdk/bin/jarsigner" <<STUB
#!/usr/bin/env bash
. "$tmp/guard"
if [ "\$1" = -verify ] && broken aab-signature; then
  case "\$2" in "$tmp/signed/"*) echo "jar is unsigned."; exit 0 ;; esac
fi
exec "$real_jarsigner" "\$@"
STUB

# apksigner: `sign` copies the APK; `verify` reports the certificate in
# $tmp/signer. zipalign: fails if it inherits a password. aapt2: prints
# $tmp/badging.
cat > "$tmp/tools/apksigner" <<STUB
#!/usr/bin/env bash
. "$tmp/guard"
if [ "\$1" = verify ]; then echo "Signer #1 certificate SHA-256 digest: \$(cat "$tmp/signer")"; exit; fi
while [ "\$1" != --out ]; do shift; done
cp "\$3" "\$2"
STUB
cat > "$tmp/tools/zipalign" <<STUB
#!/usr/bin/env bash
. "$tmp/guard"
! broken alignment && ! env | grep -qF "$pass"
STUB
cat > "$tmp/tools/aapt2" <<STUB
#!/usr/bin/env bash
cat "$tmp/badging"
if [ -e "$tmp/broken-aapt2" ]; then echo "::set-output name=apk-sha256::0" >&2; exit 1; fi
STUB
# gh: answers with $tmp/environment through the real --jq filter.
mkdir "$tmp/bin"
cat > "$tmp/bin/gh" <<STUB
#!/usr/bin/env bash
[ "\$*" = "api repos/o/r/environments/android-release --jq \$4" ] && [ -e "$tmp/environment" ] || exit 1
jq -r "\$4" "$tmp/environment"
STUB
chmod +x "$tmp/tools/"* "$tmp/jdk/bin/"* "$tmp/bin/gh"

run() {
  env -i PATH="$tmp/bin:$PATH" HOME="$HOME" JAVA_HOME="$tmp/jdk" \
    ANDROID_BUILD_TOOLS="$tmp/tools" ANDROID_BUILD_NUMBER=7 ANDROID_KEY_ALIAS=test \
    ANDROID_KEYSTORE_PATH="$tmp/key.p12" ANDROID_KEYSTORE_PASSWORD="${KS_PASS-$pass}" ANDROID_KEY_PASSWORD="$pass" \
    ANDROID_APK_SHA256="${APK_SUM:-}" ANDROID_AAB_SHA256="${AAB_SUM:-}" \
    GITHUB_REPOSITORY=o/r GITHUB_REF="${REF:-refs/heads/main}" \
    "$tmp/alone/android-sign.sh" "$@" > "$tmp/out" 2>&1
}

badge() { printf '%s\n' "$2" "sdkVersion:'24'" ${1:+"$1"} > "$tmp/badging"; }
sums() { # the hashes of the unsigned files, as the inspect job reports them
  APK_SUM="$(shasum -a 256 "$tmp/in/"*.apk | cut -d' ' -f1)"
  AAB_SUM="$(shasum -a 256 "$tmp/in/"*.aab | cut -d' ' -f1)"
}
fresh() { # a new directory of unsigned files, and the right signer
  rm -rf "$tmp/in" "$tmp/signed" "$tmp"/broken-*
  APK_SUM="" AAB_SUM=""
  badge "" "package: name='dev.claudette.mobile' versionCode='7' versionName='1.2.3'"
  mkdir "$tmp/in"
  echo app > "$tmp/payload"
  # No META-INF/MANIFEST.MF, like the AAB Gradle leaves.
  "$(jdk jar)" cfM "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.aab" -C "$tmp" payload
  cp "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.aab" "$tmp/in/Claudette-1.2.3-dev.4-7-unsigned.apk"
  run fingerprint || not_ok "reads the keystore's fingerprint"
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

for what in \
  "alignment|not zip-aligned" \
  "aab-signature|AAB's signature does not verify" \
  "aab-signer|AAB is not signed by the keystore's certificate alone"; do
  fresh; broken "${what%%|*}"
  refuses "checks the signed files: ${what%%|*}" "${what#*|}"
done

# Before the keystore exists: the files the inspect job hashed, and an APK
# that is what it should be.
rejects() { # name, message
  if run inspect "$tmp/in"; then not_ok "$1: it passed"; fi
  grep -qF -- "$2" "$tmp/out" || not_ok "$1: wrong message"
  ok "$1"
}
fresh; sums
run inspect "$tmp/in" || not_ok "accepts the files that were checked"
run sign "$tmp/in" "$tmp/signed" || not_ok "signs the files that were checked"
ok "accepts the files that were checked"
APK_SUM="" rejects "needs a hash" "ANDROID_APK_SHA256 is not a SHA-256"
for ext in apk aab; do
  fresh; sums; echo swapped >> "$tmp/in/"*".$ext"
  rejects "rejects a swapped $ext" ".$ext is not the file that was checked"
  refuses "does not sign a swapped $ext" ".$ext is not the file that was checked"
done
fresh; sums; badge "" "package: name='com.example.other' versionCode='7' versionName='1.2.3'"
rejects "rejects another application ID" "is not dev.claudette.mobile with version code 7"
fresh; sums; badge "" "package: name='dev.claudette.mobile' versionCode='2100000000' versionName='1.2.3'"
rejects "rejects another version code" "is not dev.claudette.mobile with version code 7"
fresh; sums; badge application-debuggable "package: name='dev.claudette.mobile' versionCode='7' versionName='1.2.3'"
rejects "rejects a debuggable APK" "the APK is debuggable"
fresh; sums; badge "" "package: name='dev.claudette.mobile' versionCode='7' versionName='1\`x'"
rejects "rejects a version name that is not one" "no well-formed version name"
fresh; sums; broken aapt2
rejects "rejects an unreadable APK" "the APK is not readable"
if grep -q '^::' "$tmp/out"; then not_ok "repeats what aapt2 says about an APK"; fi
ok "does not repeat what aapt2 says about an APK"

# What the reviewer sees and `sign` takes: the files' own hashes, whatever
# hashes are already set.
fresh; sums
want="android: application ID = dev.claudette.mobile
android: versionName = 1.2.3
android: versionCode = 7
android: the files have the expected hashes, and the APK is not debuggable
android: apk-sha256 = $APK_SUM
android: aab-sha256 = $AAB_SUM"
APK_SUM="$(printf '%064d' 0)" run record "$tmp/in" || not_ok "records the files' own hashes"
[ "$(cat "$tmp/out")" = "$want" ] || not_ok "records the files' own hashes"
ok "records the files' own hashes"
badge application-debuggable "package: name='dev.claudette.mobile' versionCode='7' versionName='1.2.3'"
if run record "$tmp/in" || grep -q sha256 "$tmp/out"; then not_ok "records no hash of a debuggable APK"; fi
ok "records no hash of a debuggable APK"

id="$(jq -r .identifier "$repo_root/src-mobile/tauri.conf.json")"
grep -qx "app_id=\"$id\"" "$repo_root/scripts/android-sign.sh" || not_ok "has the app's ID from tauri.conf.json"
ok "has the app's ID from tauri.conf.json"

# Nobody signs unattended, or from another branch's script.
may_not() { # name, message
  if run check-environment; then not_ok "$1: it passed"; fi
  grep -qF -- "$2" "$tmp/out" || not_ok "$1: wrong message"
  ok "$1"
}
may_not "refuses a missing environment" "could not read the environment"
echo '{"protection_rules": [{"type": "branch_policy"}, {"type": "wait_timer", "wait_timer": 30}]}' > "$tmp/environment"
may_not "refuses an environment without a reviewer" "has no required reviewer"
reviewed() { # the rest of the answer
  echo "{\"protection_rules\": [{\"type\": \"required_reviewers\", \"reviewers\": [{\"type\": \"User\"}]}]$1}" > "$tmp/environment"
}
reviewed ', "can_admins_bypass": true'
may_not "refuses an environment that administrators can bypass" "administrators can bypass the reviewer"
reviewed ""
run check-environment || not_ok "warns when the bypass is not in the answer"
grep -q '^::warning title=Administrator bypass unknown::' "$tmp/out" || not_ok "warns when the bypass is not in the answer"
ok "warns when the bypass is not in the answer"
reviewed ', "can_admins_bypass": false'
run check-environment || not_ok "accepts a reviewer nobody can bypass"
if grep -q '^::' "$tmp/out"; then not_ok "warns although the bypass is off"; fi
ok "accepts a reviewer nobody can bypass"
REF=refs/heads/other may_not "refuses a workflow that is not from main" "only by the workflow on main"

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
builds='\./\.github/|make |cargo|gradle|bun |rust-cache|actions/cache|emulator'
if grep -nE "resolve\.outputs|inputs\.ref|$builds" "$tmp/out"; then
  not_ok "the sign job uses the ref it signs, or a build tool"
fi
ok "the sign job runs nothing from the ref it signs"
has() { grep -qxF -- "$2" "$1" || not_ok "missing in android.yml: $2"; }
line() { grep -nxF -- "$1" "$tmp/out" | head -1 | cut -d: -f1 || true; }
has "$tmp/out" "    if: github.ref == 'refs/heads/main'"
[ "$(grep -E '^ +ref: ' "$tmp/out")" = "          ref: \${{ github.workflow_sha }}" ] \
  || not_ok "the signing script is not from the workflow's own commit alone"
ok "the signing script is from the workflow's own commit, on main"
if [ "$(tail -3 "$tmp/out")" != "      - name: Remove the keystore
        if: always()
        run: rm -rf \"\$RUNNER_TEMP/android-signing\"" ]; then not_ok "the last step does not always remove the keystore"; fi
ok "the last step always removes the keystore"
has "$tmp/out" "    needs: inspect"
has "$tmp/out" "          artifact-ids: \${{ needs.inspect.outputs.artifact-id }}"
has "$tmp/out" "      ANDROID_APK_SHA256: \${{ needs.inspect.outputs.apk-sha256 }}"
has "$tmp/out" "      ANDROID_AAB_SHA256: \${{ needs.inspect.outputs.aab-sha256 }}"
if grep -n 'release-build' "$tmp/out"; then not_ok "the sign job takes something from the build job"; fi
ok "the sign job takes the files and their hashes from the inspect job"
gate="$(line '        run: scripts/android-sign.sh check-environment')"
# shellcheck disable=SC2016 # the workflow's own text
inspect="$(line '          scripts/android-sign.sh inspect "$RUNNER_TEMP/unsigned"')"
secret="$(grep -nE '\$\{\{[^}]*secrets' "$tmp/out" | head -1 | cut -d: -f1)"
if [ "${gate:-999}" -ge "$secret" ] || [ "${inspect:-999}" -ge "$secret" ]; then
  not_ok "a step has a secret before the reviewer and the files are checked"
fi
ok "the reviewer and the files are checked before any step has a secret"

# The inspect job hashes the files itself, away from the build: no code from
# the ref, no cache, and the build's word only for which artifact it is.
job inspect > "$tmp/inspect"
has "$tmp/inspect" "      apk-sha256: \${{ steps.record.outputs.apk-sha256 }}"
has "$tmp/inspect" "      aab-sha256: \${{ steps.record.outputs.aab-sha256 }}"
has "$tmp/inspect" "      - id: record"
# shellcheck disable=SC2016 # the workflow's own text
has "$tmp/inspect" '          scripts/android-sign.sh record "$RUNNER_TEMP/unsigned" | tee "$RUNNER_TEMP/record.log"'
if grep 'release-build\.' "$tmp/inspect" | grep -vE '^ +artifact-ids?: \$\{\{ needs\.release-build\.outputs\.artifact-id \}\}$'; then
  not_ok "the inspect job takes more than the artifact's ID from the build job"
fi
ok "the inspect job hashes the files itself"
if grep -nE "$builds" "$tmp/inspect"; then not_ok "the inspect job uses a build tool or a cache"; fi
[ "$(grep -E '^ +ref: ' "$tmp/inspect")" = "          ref: \${{ github.workflow_sha }}" ] \
  || not_ok "the inspect job's script is not from the workflow's own commit alone"
ok "the inspect job runs nothing from the ref"
grep -q 'GITHUB_STEP_SUMMARY' "$tmp/inspect" || not_ok "the inspect job writes no summary to approve"
ok "the inspect job writes the summary to approve"

job release-build > "$tmp/build"
if grep -nE 'apk-sha256|aab-sha256|SHA-256' "$tmp/build"; then not_ok "the build job reports hashes"; fi
ok "the build job reports no hashes"
if grep -nE 'rust-cache|actions/cache' "$tmp/build"; then not_ok "the release build uses a cache"; fi
ok "the release build uses no cache"
hash="$(grep -n 'sha256sum -- ' "$tmp/build" | cut -d: -f1 || true)"
copy="$(grep -n 'make RUN= android-sign$' "$tmp/build" | cut -d: -f1 || true)"
again="$(grep -n 'sha256sum --check --strict' "$tmp/build" | cut -d: -f1 || true)"
if [ "${hash:-999}" -ge "${copy:-0}" ] || [ "${copy:-999}" -ge "${again:-0}" ]; then
  not_ok "the files are not hashed before and after the check"
fi
ok "the build hashes the files before and after it checks them"
[ "$(grep -c 'uses: actions/checkout@' "$tmp/workflow")" -eq "$(grep -cx ' *persist-credentials: false' "$tmp/workflow")" ] \
  || not_ok "a checkout keeps its token"
ok "no checkout keeps its token"
if grep -E '^[[:space:]]*(- )?uses:' "$workflow" | grep -vE 'uses: (\./|[^@ ]+@[0-9a-f]{40} # )'; then not_ok "an action is not pinned by commit SHA"; fi
ok "every action is pinned by commit SHA"
echo "all $n tests passed"
