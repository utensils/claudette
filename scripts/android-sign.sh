#!/usr/bin/env bash
# Sign the Android release files that `scripts/android.sh release-unsigned`
# built. This is the only code that handles the release keystore, and it runs
# apart from the build: android.yml's `sign` job checks out this one file from
# the workflow's own commit and nothing else of the project. So it sources no
# other script, reads no tracked config, and treats the files it is given as
# data from a build that is not trusted with the key. macOS and Linux.
#
# Usage:
#   scripts/android-sign.sh check                    # the keystore opens with the given password and alias
#   scripts/android-sign.sh fingerprint              # print the SHA-256 of the keystore's certificate
#   scripts/android-sign.sh check-environment        # GitHub Actions: the run may sign (workflow from
#                                                    # main, environment with a required reviewer that
#                                                    # administrators cannot bypass)
#   scripts/android-sign.sh record UNSIGNED_DIR      # hash both files, then `inspect` them: prints what
#                                                    # the reviewer approves and `inspect` and `sign` take
#   scripts/android-sign.sh inspect UNSIGNED_DIR     # the files are the approved ones, and the APK is this
#                                                    # app's, of this build and not debuggable; no keystore
#   scripts/android-sign.sh sign UNSIGNED_DIR OUT_DIR
#       # UNSIGNED_DIR holds exactly Claudette-<version>-<n>-unsigned.apk
#       # (already zip-aligned) and the .aab of the same name. Writes
#       # Claudette-<version>-<n>.apk and .aab to OUT_DIR, which it empties.
#
# Environment:
#   ANDROID_KEYSTORE_PATH, ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS, ANDROID_KEY_PASSWORD
#                         the release keystore, its password, and the key to
#                         sign with and its password.
#   ANDROID_BUILD_TOOLS   the SDK's build-tools/<version> directory (`inspect`, `sign`).
#   ANDROID_BUILD_NUMBER  the <n> the files must carry. Optional for `sign`.
#   ANDROID_APK_SHA256, ANDROID_AAB_SHA256
#                         what the unsigned files must hash to. Optional for `sign`.
#   GH_TOKEN, GITHUB_REPOSITORY, GITHUB_REF
#                         `check-environment` only; the token needs `actions: read`.
#   JAVA_HOME             a JDK, 17 or later. Default: the tools on PATH.
#
# Nothing here prints a password.
set -euo pipefail

# src-mobile/tauri.conf.json's `identifier`. Repeated here because the file
# belongs to the ref that was built; test-android-sign.sh compares them.
app_id="dev.claudette.mobile"
environment="android-release"

die() { echo "android: $*" >&2; exit 1; }
note() { echo "android: $*"; }
jdk() { if [ -n "${JAVA_HOME:-}" ]; then echo "$JAVA_HOME/bin/$1"; else echo "$1"; fi; }

# Checked without printing a value. Then the passwords leave the environment;
# only the commands that need one get it back.
read_keystore() { # the variables that must be set
  local v missing=()
  for v in "$@"; do
    [ -n "${!v:-}" ] || missing+=("$v")
  done
  [ "${#missing[@]}" -eq 0 ] || die "set ${missing[*]} (the release keystore; see src-mobile/README.md)"
  [ -f "$ANDROID_KEYSTORE_PATH" ] || die "ANDROID_KEYSTORE_PATH does not name a file"
  ks_path="$ANDROID_KEYSTORE_PATH" ks_pass="$ANDROID_KEYSTORE_PASSWORD"
  key_alias="$ANDROID_KEY_ALIAS" key_pass="${ANDROID_KEY_PASSWORD:-}"
  unset ANDROID_KEYSTORE_PATH ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD
}

# keytool's "SHA256: AB:CD:..." lines as apksigner prints a digest:
# lower-case hex, no colons, one per line.
digests() {
  sed -nE 's/^[[:space:]]*SHA-?256:[[:space:]]*([0-9A-Fa-f:]+).*/\1/p' | tr -d ':' | tr 'A-F' 'a-f'
}

# The keystore's signing certificate. A fingerprint is public.
fingerprint() {
  local out
  out="$(ANDROID_KEYSTORE_PASSWORD="$ks_pass" "$(jdk keytool)" -list -v -keystore "$ks_path" -alias "$key_alias" \
    -storepass:env ANDROID_KEYSTORE_PASSWORD 2>/dev/null)" \
    || die "could not read the key from the keystore: check ANDROID_KEYSTORE_PASSWORD and ANDROID_KEY_ALIAS (values not shown)"
  out="$(digests <<<"$out" | sed -n 1p)"
  [[ "$out" =~ ^[0-9a-f]{64}$ ]] || die "could not read the signing certificate's fingerprint from the keystore"
  echo "$out"
}

# The build chose these names, so they are checked before use: exactly one
# APK and one AAB, plain files, with the same well-formed name.
find_unsigned() { # directory; sets `name`
  local f base ext
  name=""
  [ -d "$1" ] || die "$1 is not a directory"
  while IFS= read -r f; do
    base="${f##*/}"
    ext="${base##*.}"
    [ -f "$f" ] && [ ! -L "$f" ] && [[ "$base" =~ ^Claudette-[0-9][0-9A-Za-z.+-]*-[0-9]+-unsigned\.(apk|aab)$ ]] \
      || die "unexpected entry in the directory of unsigned files"
    base="${base%-unsigned."$ext"}"
    [ -z "$name" ] || [ "$name" = "$base" ] || die "the unsigned APK and AAB have different names"
    name="$base"
  done < <(find "$1" -mindepth 1 -maxdepth 1)
  [ -f "$1/$name-unsigned.apk" ] && [ -f "$1/$name-unsigned.aab" ] \
    || die "expected one unsigned APK and one unsigned AAB in $1"
  [ -z "${ANDROID_BUILD_NUMBER:-}" ] || [ "${name##*-}" = "$ANDROID_BUILD_NUMBER" ] \
    || die "the unsigned files are not from build $ANDROID_BUILD_NUMBER"
  check_hash "$1/$name-unsigned.apk" "${ANDROID_APK_SHA256:-}"
  check_hash "$1/$name-unsigned.aab" "${ANDROID_AAB_SHA256:-}"
}

hash_of() { (sha256sum "$1" 2>/dev/null || shasum -a 256 "$1") | cut -d' ' -f1; }

check_hash() { # file, expected SHA-256 or nothing
  [ -n "$2" ] || return 0
  [ "$(hash_of "$1")" = "$2" ] || die "${1##*/} is not the file that was checked (its SHA-256 differs)"
}

# What can be told about the files without trusting the build that made
# them. The hashes tie them to what the reviewer was shown. An AAB's
# manifest is a protobuf the SDK's tools cannot print, so its hash is all
# there is for it.
inspect() {
  local v out line name version
  for v in ANDROID_APK_SHA256 ANDROID_AAB_SHA256; do
    [[ "${!v:-}" =~ ^[0-9a-f]{64}$ ]] || die "$v is not a SHA-256"
  done
  [ -n "${ANDROID_BUILD_NUMBER:-}" ] || die "set ANDROID_BUILD_NUMBER"
  [ -x "${ANDROID_BUILD_TOOLS:-}/aapt2" ] || die "ANDROID_BUILD_TOOLS has no aapt2 (got \"${ANDROID_BUILD_TOOLS:-}\")"
  find_unsigned "$1"
  # Its errors can quote the APK, and GitHub acts on "::" lines in a log.
  out="$("$ANDROID_BUILD_TOOLS/aapt2" dump badging "$1/$name-unsigned.apk" 2>/dev/null)" || die "the APK is not readable"
  line="$(sed -n 1p <<<"$out")"
  [[ "$line" == "package: name='$app_id' versionCode='$ANDROID_BUILD_NUMBER' "* ]] \
    || die "the APK is not $app_id with version code $ANDROID_BUILD_NUMBER"
  if grep -q '^application-debuggable' <<<"$out"; then die "the APK is debuggable"; fi
  # Shown to the reviewer, so it must be a version and nothing else.
  version="$(sed -nE "s/^.* versionName='([^']*)'.*/\\1/p" <<<"$line")"
  [[ "$version" =~ ^[0-9][0-9A-Za-z.+-]*$ ]] || die "the APK has no well-formed version name"
  note "application ID = $app_id"
  note "versionName = $version"
  note "versionCode = $ANDROID_BUILD_NUMBER"
  note "the files have the expected hashes, and the APK is not debuggable"
}

# For android.yml's `inspect` job, which runs nothing from the build: the
# build's own word for these hashes would be worth nothing, because it could
# name one file and hand over another.
record() {
  local name
  ANDROID_APK_SHA256="" ANDROID_AAB_SHA256=""
  find_unsigned "$1"
  ANDROID_APK_SHA256="$(hash_of "$1/$name-unsigned.apk")"
  ANDROID_AAB_SHA256="$(hash_of "$1/$name-unsigned.aab")"
  inspect "$1"
  note "apk-sha256 = $ANDROID_APK_SHA256"
  note "aab-sha256 = $ANDROID_AAB_SHA256"
}

# Signing must wait for a person. GitHub creates an environment that does
# not exist without any protection, and one without a required reviewer
# starts the job at once, so look before relying on it. Administrators can
# skip the reviewer unless that is turned off. GitHub answers with that
# setting but does not document it, so its absence is a warning only.
check_environment() {
  local out reviewers bypass
  [ "${GITHUB_REF:-}" = refs/heads/main ] \
    || die "a release is signed only by the workflow on main (Run workflow > Use workflow from: main); this is \"${GITHUB_REF:-}\""
  out="$(gh api "repos/$GITHUB_REPOSITORY/environments/$environment" \
    --jq '"\([.protection_rules[]? | select(.type == "required_reviewers") | .reviewers[]?] | length) \(.can_admins_bypass)"')" \
    || die "could not read the environment $environment: it does not exist, or GitHub did not answer. Create it with a required reviewer (Settings > Environments)"
  read -r reviewers bypass <<<"$out"
  [[ "$reviewers" =~ ^[1-9][0-9]*$ ]] \
    || die "the environment $environment has no required reviewer, so nobody would have to approve signing. Add one (Settings > Environments > $environment)"
  case "$bypass" in
    false) note "the environment $environment requires a reviewer, also from administrators" ;;
    true) die "administrators can bypass the reviewer of the environment $environment. Turn off \"Allow administrators to bypass configured protection rules\" (Settings > Environments > $environment)" ;;
    *)
      note "the environment $environment requires a reviewer"
      echo "::warning title=Administrator bypass unknown::GitHub did not say whether administrators can bypass the reviewer of $environment. Check that it is turned off (Settings > Environments > $environment)."
      ;;
  esac
}

sign() {
  local in="$1" dir="$2" tools="${ANDROID_BUILD_TOOLS:-}" want got out name
  [ -x "$tools/apksigner" ] && [ -x "$tools/zipalign" ] \
    || die "ANDROID_BUILD_TOOLS has no apksigner and zipalign (got \"$tools\")"
  want="$(fingerprint)" || exit 1
  find_unsigned "$in"
  # jarsigner adds its signature next to one that is already there.
  out="$("$(jdk jarsigner)" -verify "$in/$name-unsigned.aab" 2>&1)" || true
  grep -q '^jar is unsigned' <<<"$out" || die "the AAB to sign is already signed, or is not readable"

  rm -rf "$dir"
  mkdir -p "$dir"
  # apksigner must come after zipalign, which would break the signature.
  ANDROID_KEYSTORE_PASSWORD="$ks_pass" ANDROID_KEY_PASSWORD="$key_pass" "$tools/apksigner" sign \
    --ks "$ks_path" --ks-key-alias "$key_alias" \
    --ks-pass env:ANDROID_KEYSTORE_PASSWORD --key-pass env:ANDROID_KEY_PASSWORD \
    --out "$dir/$name.apk" "$in/$name-unsigned.apk" \
    || die "apksigner could not sign the APK (its errors are above)"
  rm -f "$dir/$name.apk.idsig"
  # Google Play takes a bundle signed with jarsigner (apksigner signs APKs
  # only).
  out="$(ANDROID_KEYSTORE_PASSWORD="$ks_pass" ANDROID_KEY_PASSWORD="$key_pass" "$(jdk jarsigner)" \
    -keystore "$ks_path" -storepass:env ANDROID_KEYSTORE_PASSWORD -keypass:env ANDROID_KEY_PASSWORD \
    -signedjar "$dir/$name.aab" "$in/$name-unsigned.aab" "$key_alias" 2>&1)" \
    || { echo "$out" >&2; die "jarsigner could not sign the AAB (its errors are above)"; }

  # Both signatures verify, and the only signer is this keystore's key.
  out="$("$tools/apksigner" verify --print-certs "$dir/$name.apk" 2>&1)" || die "the signed APK's signature does not verify"
  got="$(sed -nE 's/^Signer #[0-9]+ certificate SHA-256 digest: ([0-9a-f]{64}).*/\1/p' <<<"$out")"
  [ "$got" = "$want" ] || die "the APK is not signed by the keystore's certificate alone"
  "$tools/zipalign" -c -P 16 4 "$dir/$name.apk" >/dev/null 2>&1 || die "the signed APK is not zip-aligned for 16 KB pages"
  out="$("$(jdk jarsigner)" -verify "$dir/$name.aab" 2>&1)" || true
  grep -q '^jar verified' <<<"$out" || die "the signed AAB's signature does not verify"
  got="$("$(jdk keytool)" -printcert -jarfile "$dir/$name.aab" 2>/dev/null | digests)" || true
  [ "$got" = "$want" ] || die "the AAB is not signed by the keystore's certificate alone"
  note "signed $name.apk and $name.aab"
  note "signing certificate SHA-256 = $want"
}

open_vars=(ANDROID_KEYSTORE_PATH ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS)
case "${1:-}" in
  check) read_keystore "${open_vars[@]}" ANDROID_KEY_PASSWORD; fingerprint >/dev/null ;;
  fingerprint) read_keystore "${open_vars[@]}"; fingerprint ;;
  check-environment) check_environment ;;
  record | inspect)
    [ "$#" -eq 2 ] || die "$1 needs the directory of unsigned files"
    "$1" "$2"
    ;;
  sign)
    [ "$#" -eq 3 ] || die "sign needs the directory of unsigned files and the output directory"
    read_keystore "${open_vars[@]}" ANDROID_KEY_PASSWORD
    sign "$2" "$3"
    ;;
  *) sed -n '2,36p' "$0" >&2; exit 2 ;;
esac
