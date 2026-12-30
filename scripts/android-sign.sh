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
#   scripts/android-sign.sh sign UNSIGNED_DIR OUT_DIR
#       # UNSIGNED_DIR holds exactly Claudette-<version>-<n>-unsigned.apk
#       # (already zip-aligned) and the .aab of the same name. Writes
#       # Claudette-<version>-<n>.apk and .aab to OUT_DIR, which it empties.
#
# Environment:
#   ANDROID_KEYSTORE_PATH, ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS, ANDROID_KEY_PASSWORD
#                         the release keystore, its password, and the key to
#                         sign with and its password.
#   ANDROID_BUILD_TOOLS   the SDK's build-tools/<version> directory (`sign` only).
#   ANDROID_BUILD_NUMBER  optional: the <n> the files must carry.
#   JAVA_HOME             a JDK, 17 or later. Default: the tools on PATH.
#
# Nothing here prints a password.
set -euo pipefail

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
  sign)
    [ "$#" -eq 3 ] || die "sign needs the directory of unsigned files and the output directory"
    read_keystore "${open_vars[@]}" ANDROID_KEY_PASSWORD
    sign "$2" "$3"
    ;;
  *) sed -n '2,27p' "$0" >&2; exit 2 ;;
esac
