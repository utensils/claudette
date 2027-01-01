#!/usr/bin/env bash
# Build and run the Android app (src-mobile) from a clean checkout: a debug
# APK for an emulator or a phone, with no signing setup; and a signed release
# APK and AAB when the developer has a keystore. The Makefile's android-*
# targets call this. macOS and Linux.
#
# Usage:
#   scripts/android.sh setup          # Android Rust targets + src/ui-mobile deps; checks the JDK, SDK and NDK
#   scripts/android.sh sdk-packages   # print the pinned Android SDK packages, one per line (for sdkmanager)
#   scripts/android.sh init           # regenerate src-mobile/gen/android from tracked config
#   scripts/android.sh build          # debug APK (runs init first if gen/android is missing)
#   scripts/android.sh run            # install and launch the last debug build on the connected emulator or phone
#   scripts/android.sh smoke [debug|release|APK]  # install and launch, then fail unless the app's
#                                     # screen shows, its QR scanner opens and nothing crashes
#   scripts/android.sh smoke-lost-key [debug|release|APK]  # on a throwaway emulator (it clears the
#                                     # app's data): the app offers a way back from a lost Keystore key
#   scripts/android.sh release        # signed release APK (to install directly) and AAB (for Google Play)
#   scripts/android.sh release-unsigned  # only the build: an unsigned APK and AAB; needs no keystore
#   scripts/android.sh sign           # only the rest: sign what release-unsigned left, and verify it
#   scripts/android.sh verify [FILE...]  # check .apk / .aab files against tracked config.
#                                        # Default: what `release` left.
#   scripts/android.sh check-log FILE    # fail if a signing password is in a build log (before you share it)
#
# Environment:
#   ANDROID_HOME            the Android SDK. Default: ANDROID_SDK_ROOT, then the usual
#                           places (~/Library/Android/sdk, ~/Android/Sdk, Homebrew's
#                           android-commandlinetools).
#   JAVA_HOME               a JDK, 17 or later. Default: the `java` on PATH.
#   ANDROID_TARGETS         ABIs to build, space separated, from: aarch64 armv7 i686
#                           x86_64. Default for `build`: this machine's emulator ABI.
#                           Default for `release`: aarch64 armv7 x86_64.
#   ANDROID_BUILD_NUMBER    versionCode, an integer from 1 to 2100000000 that grows
#                           with every release (CI passes its run number). Required
#                           by the release commands; optional for `build`, which otherwise
#                           derives it from the version.
#   ANDROID_SERIAL          the adb device for `run` and `smoke`, when more than one
#                           is connected (adb devices).
#   ANDROID_KEYSTORE_PATH, ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS, ANDROID_KEY_PASSWORD
#                           the release keystore, its password, and the key to sign
#                           with and its password. Required by `release` and `sign`, never
#                           stored in the repo. `verify` and `check-log` use them
#                           when set.
#
# Nothing here prints a password, and the build itself never sees one: the
# app is built unsigned, then signed with the SDK's own tools by
# scripts/android-sign.sh. To keep the keystore away from the build entirely,
# run `release-unsigned` and `sign` in separate shells, or on separate
# machines as android.yml does.
#
# The version (versionName) is src-mobile/Cargo.toml's `version`, the same
# source the iOS build uses (scripts/_mobile-common.sh).
#
# src-mobile/gen/ is generated and gitignored. Everything the project needs
# lives in tracked files: tauri.conf.json (bundle.android);
# android/AndroidManifest.overlay.xml, which Gradle merges into the generated
# manifest; android/app/, copied over the generated project; assets/logo.png,
# from which init generates the launcher icons; and the pins below.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
mobile="$repo_root/src-mobile"
android="$mobile/gen/android"
release_dir="$android/release"
unsigned_dir="$android/unsigned"
sign_script="$repo_root/scripts/android-sign.sh"

die() { echo "android: $*" >&2; exit 1; }
note() { echo "android: $*"; }
usage() { sed -n '2,57p' "$0" >&2; }

# run_tauri, use_selected_rust, mobile_version, and the branding values
# app_bg and icon_source: shared with ios-sim.sh.
# shellcheck source=scripts/_mobile-common.sh
. "$repo_root/scripts/_mobile-common.sh"

# --- Pins ---------------------------------------------------------------------
# One place for every Android version this build depends on. `sdk-packages`
# prints the SDK ones, CI installs exactly those, and `setup` checks them.

# The NDK the Rust code and its C dependencies are compiled with. r28 and
# later link 16 KB page-aligned libraries by default, which Google Play
# requires; `verify` checks the result.
ndk_version="28.2.13676358"
# What the pinned Tauri CLI's project template (mise.toml) compiles against
# and packages with. A CLI bump can change these; `init` fails if the
# generated project's compileSdk is not this one.
compile_sdk="37"
platform_package="platforms;android-37.0"
build_tools_version="36.0.0"
# The template targets its compileSdk. An app that targets 37 loses access to
# the local network (pairing connects straight to a computer on it) until it
# declares ACCESS_LOCAL_NETWORK and the user grants it at run time, and the
# app has no such prompt yet. 36 keeps the access the INTERNET permission
# gives. Raise this together with that prompt.
target_sdk="36"

# The permissions the merged manifest may ask for; `verify` fails on any
# other, so a dependency cannot add one unnoticed. `<application id>` stands
# for the app's own ID.
allowed_permissions="
android.permission.ACCESS_NETWORK_STATE
android.permission.CAMERA
android.permission.INTERNET
android.permission.VIBRATE
<application id>.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION
"

# --- Tools --------------------------------------------------------------------

cmd_sdk_packages() {
  printf '%s\n' "platform-tools" "$platform_package" "build-tools;$build_tools_version" "ndk;$ndk_version"
}

# Finds the SDK and exports what the Tauri CLI, Gradle and cargo's C builds
# read. Every NDK variable is pointed at the pinned one so none of them picks
# another NDK the machine happens to have (CI runners ship several).
sdk=""
ndk=""
resolve_sdk() {
  [ -z "$sdk" ] || return 0
  local d
  # A variable that is set must be right: falling back to another SDK would
  # build with something the developer did not choose.
  for d in ANDROID_HOME ANDROID_SDK_ROOT; do
    if [ -n "${!d:-}" ]; then
      [ -d "${!d}" ] || die "$d is not a directory (${!d})"
      sdk="${!d}"
      break
    fi
  done
  if [ -z "$sdk" ]; then
    for d in "$HOME/Library/Android/sdk" "$HOME/Android/Sdk" \
      /opt/homebrew/share/android-commandlinetools /usr/local/share/android-commandlinetools; do
      if [ -d "$d" ]; then sdk="$d"; break; fi
    done
  fi
  [ -n "$sdk" ] || die "no Android SDK found; install Android Studio or the command-line tools and set ANDROID_HOME"
  ndk="$sdk/ndk/$ndk_version"
  export ANDROID_HOME="$sdk" ANDROID_SDK_ROOT="$sdk"
  export NDK_HOME="$ndk" ANDROID_NDK_HOME="$ndk" ANDROID_NDK_ROOT="$ndk"
}

# The Tauri CLI and Gradle would otherwise fail later and less clearly.
# Gradle downloads a missing platform or build-tools by itself when the SDK
# licences are accepted, which changes the machine behind your back and
# builds against whatever it picked: check first and say what to install.
check_android_tools() {
  resolve_sdk
  local java="java" v missing=()
  if [ -n "${JAVA_HOME:-}" ]; then java="$JAVA_HOME/bin/java"; fi
  command -v "$java" >/dev/null 2>&1 \
    || die "no JDK found; the Android build needs JDK 17 or later (install one and set JAVA_HOME)"
  v="$("$java" -version 2>&1 | sed -nE 's/.*version "([0-9]+).*/\1/p' | head -1)"
  [ "${v:-0}" -ge 17 ] 2>/dev/null \
    || die "the Android build needs JDK 17 or later, but $java is version ${v:-unknown}; set JAVA_HOME to a newer JDK"
  [ -d "$ndk" ] || missing+=("ndk;$ndk_version")
  [ -d "$sdk/platforms/${platform_package#platforms;}" ] || missing+=("$platform_package")
  [ -d "$sdk/build-tools/$build_tools_version" ] || missing+=("build-tools;$build_tools_version")
  [ -x "$sdk/platform-tools/adb" ] || missing+=("platform-tools")
  if [ "${#missing[@]}" -gt 0 ]; then
    local m quoted=""
    for m in "${missing[@]}"; do quoted+=" '$m'"; done
    die "the Android SDK at $sdk is missing ${missing[*]}; install with: sdkmanager --sdk_root='$sdk'$quoted"
  fi
}

build_tool() { echo "$sdk/build-tools/$build_tools_version/$1"; }
adb() { "$sdk/platform-tools/adb" "$@"; }

# The emulator on this machine runs this ABI, so a debug build needs no other.
host_target() {
  case "$(uname -m)" in
    arm64 | aarch64) echo aarch64 ;;
    *) echo x86_64 ;;
  esac
}

# ANDROID_TARGETS, or the default passed in, checked and printed one per line.
build_targets() {
  local t list="${ANDROID_TARGETS:-$1}"
  [ -n "${list// /}" ] || die "ANDROID_TARGETS is empty"
  for t in $list; do
    case "$t" in
      aarch64 | armv7 | i686 | x86_64) echo "$t" ;;
      *) die "ANDROID_TARGETS has \"$t\"; use aarch64, armv7, i686 or x86_64" ;;
    esac
  done
}

# The Android ABI directory (lib/<abi>/) of a Rust target.
abi_of() {
  case "$1" in
    aarch64) echo arm64-v8a ;;
    armv7) echo armeabi-v7a ;;
    i686) echo x86 ;;
    x86_64) echo x86_64 ;;
  esac
}

rust_triple() {
  case "$1" in
    aarch64) echo aarch64-linux-android ;;
    armv7) echo armv7-linux-androideabi ;;
    i686) echo i686-linux-android ;;
    x86_64) echo x86_64-linux-android ;;
  esac
}

cmd_setup() {
  check_android_tools
  rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
  (cd "$repo_root/src/ui-mobile" && bun install --frozen-lockfile)
}

# --- Tracked configuration ----------------------------------------------------

# A string or number at a dotted path of src-mobile/tauri.conf.json.
conf_get() {
  python3 - "$mobile/tauri.conf.json" "$1" <<'PY' || die "no $1 in src-mobile/tauri.conf.json"
import json, sys
value = json.load(open(sys.argv[1]))
for key in sys.argv[2].split("."):
    value = value[key]
print(value)
PY
}

# Configuration merged over tauri.conf.json for init and build: the version
# (see scripts/_mobile-common.sh), and ANDROID_BUILD_NUMBER as the
# versionCode when set. Without it the CLI derives the versionCode from the
# version (major * 1000000 + minor * 1000 + patch).
tauri_config() {
  # Captured on its own line: inside a larger $(...) or string, a failed
  # lookup would not stop the script (errexit is off in command
  # substitutions) and the CLI would get an empty version.
  local json v
  v="$(mobile_version)" || exit 1
  json="{\"version\":\"$v\""
  if [ -n "${ANDROID_BUILD_NUMBER:-}" ]; then
    { [[ "$ANDROID_BUILD_NUMBER" =~ ^[1-9][0-9]{0,9}$ ]] && [ "$ANDROID_BUILD_NUMBER" -le 2100000000 ]; } \
      || die "ANDROID_BUILD_NUMBER must be an integer from 1 to 2100000000 (got \"$ANDROID_BUILD_NUMBER\")"
    json+=",\"bundle\":{\"android\":{\"versionCode\":$ANDROID_BUILD_NUMBER}}"
  fi
  echo "$json}"
}

# What `tauri android init` cannot be configured to generate. Every step
# overwrites, and every assumption about the generated project is checked,
# so a Tauri CLI bump that changes the template fails here instead of
# shipping a different app.
apply_project_config() {
  local gradle="$android/app/build.gradle.kts" res="$android/app/src/main/res" out="$mobile/gen/icons" log f
  [ -f "$gradle" ] && [ -d "$res" ] || die "$android is not a generated Android project; run \`make android-init\`"

  # SDK levels. compileSdk has to be the platform `setup` checked for.
  grep -qE "^[[:space:]]*compileSdk = $compile_sdk\$" "$gradle" \
    || die "the generated project's compileSdk is no longer $compile_sdk; update the pins in scripts/android.sh"
  grep -qE '^[[:space:]]*targetSdk = [0-9]+$' "$gradle" \
    || die "no \`targetSdk = <n>\` line in ${gradle#"$repo_root"/}; update apply_project_config"
  TARGET_SDK="$target_sdk" perl -pi -e 's/^(\s*targetSdk = )\d+$/$1$ENV{TARGET_SDK}/' "$gradle"

  # Launcher icons. init writes Tauri's own logo; `tauri icon -o` writes the
  # Android set under <out>/android with the res/ layout: the legacy PNGs the
  # template has, plus an adaptive icon (the logo over the app background).
  # Its desktop and iOS output stays in gen/, unused.
  rm -rf "$out"
  log="$(cd "$mobile" && run_tauri icon "$icon_source" --ios-color "$app_bg" -o "$out" 2>&1)" \
    || { echo "$log" >&2; die "tauri icon failed"; }
  [ -f "$out/android/mipmap-anydpi-v26/ic_launcher.xml" ] \
    || die "tauri icon wrote no adaptive icon; update apply_project_config"
  grep -qi "${app_bg#\#}" "$out/android/values/ic_launcher_background.xml" 2>/dev/null \
    || die "tauri icon no longer draws the Android icon on $app_bg; update apply_project_config"
  # Every icon the template has must be replaced, or some density would keep
  # Tauri's logo.
  while IFS= read -r f; do
    [ -f "$out/android/${f#"$res"/}" ] \
      || die "tauri icon's Android file names no longer match the generated project (${f#"$res"/}); update apply_project_config"
  done < <(find "$res" -path '*/mipmap-*' -type f)
  cp -R "$out/android/." "$res/"
  note "launcher icons generated from ${icon_source#"$repo_root"/} on $app_bg"

  # Tracked files copied over the generated ones (the theme, backup rules,
  # the adaptive icon, claudette.gradle and its ProGuard rules).
  cp -R "$mobile/android/app/." "$android/app/"
  # claudette.gradle adds the Gradle dependency the app's Rust code needs
  # (the platform certificate verifier's Kotlin half). The generated build
  # file has to apply it; appended once, after everything the template sets.
  [ -f "$android/app/claudette.gradle" ] || die "src-mobile/android/app/claudette.gradle is missing"
  if ! grep -qF 'apply(from = "claudette.gradle")' "$gradle"; then
    printf '\n// Added by scripts/android.sh (apply_project_config).\napply(from = "claudette.gradle")\n' >> "$gradle"
  fi
  printf '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n    <color name="app_bg">%s</color>\n</resources>\n' "$app_bg" \
    > "$res/values/claudette_colors.xml"

  # The manifest overlay, once per build type: Gradle merges src/<build
  # type>/AndroidManifest.xml into the generated src/main one.
  for f in debug release; do
    mkdir -p "$android/app/src/$f"
    cp "$mobile/android/AndroidManifest.overlay.xml" "$android/app/src/$f/AndroidManifest.xml"
  done
}

# Regenerate from scratch so the project only ever reflects tracked config.
# --ci never prompts; --skip-targets-install leaves rustup to `setup`.
cmd_init() {
  check_android_tools
  local config
  config="$(tauri_config)" || exit 1
  rm -rf "$android"
  (cd "$mobile" && run_tauri android init --ci --skip-targets-install --config "$config")
  apply_project_config
}

# cargo takes rustflags from one source only, and RUSTFLAGS in the environment
# beats the per-target flags the Tauri CLI sets for Android (the system
# libraries it links against), silently replacing them. Take RUSTFLAGS out of
# the build so the CLI's flags always apply. -Dwarnings, which CI sets for
# every job, is carried over as cargo's own build.warnings setting, which
# denies warnings in this workspace's crates without using rustflags.
isolate_rustflags() {
  local flag rest=""
  [ -n "${RUSTFLAGS:-}" ] || return 0
  for flag in $RUSTFLAGS; do
    if [ "$flag" = -Dwarnings ]; then
      export CARGO_BUILD_WARNINGS=deny
    else
      rest+=" $flag"
    fi
  done
  if [ -n "$rest" ]; then
    echo "android: not passing RUSTFLAGS ($rest ) to the build: it would replace the Tauri CLI's Android link flags" >&2
  fi
  unset RUSTFLAGS
}

# --- Debug build, run and smoke test ------------------------------------------

debug_apk="$android/app/build/outputs/apk/universal/debug/app-universal-debug.apk"

cmd_build() {
  check_android_tools
  local config targets=() t
  config="$(tauri_config)" || exit 1
  # Once here, so a bad name stops the script; the loop's copy runs in a subshell.
  build_targets "$(host_target)" >/dev/null
  while IFS= read -r t; do targets+=("$t"); done < <(build_targets "$(host_target)")
  [ -f "$android/app/build.gradle.kts" ] || cmd_init
  use_selected_rust
  isolate_rustflags
  # Full debug info makes the library about 350 MB per ABI. Line tables keep
  # symbolicated backtraces at a fraction of that; export
  # CARGO_PROFILE_DEV_DEBUG=full to step through Rust in a native debugger.
  export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-line-tables-only}"
  # --debug: debuggable, signed by Gradle with the machine's debug key, so it
  # installs on an emulator or a phone without any signing setup.
  (cd "$mobile" && run_tauri android build --ci --debug --apk --target "${targets[@]}" --config "$config")
  [ -f "$debug_apk" ] || die "the build left no APK at ${debug_apk#"$repo_root"/}"
  note "built ${debug_apk#"$repo_root"/}"
}

# The one connected device, or the one ANDROID_SERIAL names (adb reads it).
require_device() {
  resolve_sdk
  [ -x "$sdk/platform-tools/adb" ] || die "no adb in $sdk/platform-tools; run \`make android-setup\`"
  local devices
  devices="$(adb devices | awk 'NR > 1 && $2 == "device" { print $1 }')"
  if [ -n "${ANDROID_SERIAL:-}" ]; then
    grep -qxF -- "$ANDROID_SERIAL" <<<"$devices" || die "ANDROID_SERIAL=$ANDROID_SERIAL is not a connected device (adb devices)"
  elif [ -z "$devices" ]; then
    die "no emulator or phone connected (adb devices); start an emulator from Android Studio or with: $sdk/emulator/emulator -avd <name>"
  elif [ "$(wc -l <<<"$devices")" -gt 1 ]; then
    die "more than one device connected; set ANDROID_SERIAL to one of: $(tr '\n' ' ' <<<"$devices")"
  fi
}

cmd_run() {
  local id
  require_device
  [ -f "$debug_apk" ] || die "no debug build; run \`make android-build\` first"
  id="$(conf_get identifier)" || exit 1
  adb install -r "$debug_apk"
  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  note "launched $id; follow its log with: adb logcat --pid=\$(adb shell pidof $id)"
}

# Reads the screen through Android's accessibility dump, which sees the
# text inside the web view in debug and release builds alike. Prints "x y",
# the centre of the node labelled $2, when the screen has a web view titled
# $1 and that node. Exits 1 when the web view is not up (or the screen is
# still moving), 2 when it is up without that node.
ui_locate() {
  local dump="/data/local/tmp/claudette-smoke.xml"
  adb shell uiautomator dump "$dump" >/dev/null 2>&1 || return 1
  adb shell cat "$dump" 2>/dev/null | python3 -c '
import sys
import xml.etree.ElementTree as ET

title, label = sys.argv[1], sys.argv[2]
try:
    nodes = list(ET.fromstring(sys.stdin.read()).iter("node"))
except ET.ParseError:
    sys.exit(1)
if not any(n.get("class") == "android.webkit.WebView" and n.get("text") == title for n in nodes):
    sys.exit(1)
for n in nodes:
    if label in (n.get("text"), n.get("content-desc")):
        x1, y1, x2, y2 = [int(v) for v in n.get("bounds").replace("][", ",").strip("[]").split(",")]
        print((x1 + x2) // 2, (y1 + y2) // 2)
        sys.exit(0)
sys.exit(2)
' "$1" "$2"
}

# What a failed smoke test saw: the window in front, the texts on screen
# (a system dialog over the app shows up here), what the system did to the
# app, and the app's last log lines.
smoke_diagnostics() { # application id, pid it was launched with
  local windows
  windows="$(adb shell dumpsys window 2>/dev/null | tr -d '\r' || true)"
  echo "android: window in focus: $(grep mCurrentFocus <<<"$windows" | head -1 || true)" >&2
  echo "android: texts on screen:" >&2
  adb shell uiautomator dump /data/local/tmp/claudette-smoke.xml >&2 2>&1 || true
  adb shell cat /data/local/tmp/claudette-smoke.xml 2>/dev/null | python3 -c '
import sys
import xml.etree.ElementTree as ET

try:
    nodes = ET.fromstring(sys.stdin.read()).iter("node")
except ET.ParseError as e:
    sys.exit("  (no readable screen dump: %s)" % e)
for n in nodes:
    text = n.get("text") or n.get("content-desc")
    if text:
        print("  %s [%s]" % (text[:100], n.get("class", "").split(".")[-1]))
' >&2 || true
  smoke_timeline "$1" >&2
  echo "android: the app's own last log lines (pid ${2:-unknown}):" >&2
  if [ -n "${2:-}" ]; then
    awk -v pid="$2" '$3 == pid' "$smoke_dir/logcat.txt" | tail -80 | cut -c1-300 >&2 || true
  fi
}

# What the smoke test leaves behind if nothing cleans it up: the log
# recorder, its file, the setting for error dialogs, and what `smoke_resize`
# and `smoke_navigation` change.
smoke_dir=""
smoke_dialogs=""
smoke_logcat_pid=""
smoke_font=""
smoke_density=""
smoke_nav=""
smoke_cleanup() {
  [ -z "$smoke_font" ] || smoke_restore_sizes
  [ -z "$smoke_nav" ] || smoke_restore_navigation
  case "$smoke_dialogs" in
    "") ;;
    null) adb shell settings delete global hide_error_dialogs >/dev/null 2>&1 || true ;;
    *) adb shell settings put global hide_error_dialogs "$smoke_dialogs" >/dev/null 2>&1 || true ;;
  esac
  if [ -n "$smoke_logcat_pid" ]; then
    kill "$smoke_logcat_pid" 2>/dev/null || true
    wait "$smoke_logcat_pid" 2>/dev/null || true
  fi
  [ -z "$smoke_dir" ] || rm -rf "$smoke_dir"
}

# Records the device's log from before the launch. Reading it back after a
# failure is too late: the buffers have wrapped by then, and the line that
# says why the app's activity ended is gone. The `events` buffer has the
# activity lifecycle (wm_*), process deaths (am_*) and configuration changes.
#
# Also keeps "not responding" dialogs of other apps (a slow emulator's home
# screen) from covering ours. From Android 9 on, hide_error_dialogs makes
# Android end such an app without asking; the broadcast does that for a
# dialog that is already open. Ours is ended too, so the test still fails,
# and the recorded log has the "ANR in" line.
smoke_record() {
  smoke_dir="$(mktemp -d)"
  trap smoke_cleanup EXIT
  "$sdk/platform-tools/adb" logcat -b main,system,events,crash -v threadtime > "$smoke_dir/logcat.txt" 2>/dev/null &
  smoke_logcat_pid=$!
  smoke_dialogs="$(adb shell settings get global hide_error_dialogs | tr -d '\r')"
  adb shell settings put global hide_error_dialogs 1
  adb shell am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS >/dev/null
}

# Puts a step of this test in the device's log, so its place among the
# system's own lines shows on the device's clock.
smoke_mark() { adb shell "log -t claudette-smoke '$1'" >/dev/null 2>&1 || true; }

# What the system did to the app, in order: its activity's lifecycle, its
# process, configuration changes, and this test's steps.
smoke_timeline() { # application id
  echo "android: what happened to the app, by the device's clock:"
  # configuration_changed names no app; its number is the sum of the flags
  # android:configChanges takes, and -2147483648 is `assetsPaths` (a new
  # system theme or navigation mode).
  # threadtime: date time pid tid level tag: message
  awk -v id="$1" '
    { tag = $6; sub(/:$/, "", tag) }
    tag == "claudette-smoke" || tag == "configuration_changed" { print; next }
    index($0, id) && (tag ~ /^(wm|am)_/ || tag ~ /^(ActivityManager|ActivityTaskManager|WindowManager|DEBUG|libc)$/) { print; next }
    /ANR in|FATAL EXCEPTION|Fatal signal|destroyed mutex/ { print }
  ' "$smoke_dir/logcat.txt" | tail -80 | cut -c1-300 || true
}

# Changes the text size and the display size, as a user can in Android's
# settings with the app open.
smoke_resize() {
  smoke_font="$(adb shell settings get system font_scale 2>/dev/null | tr -d '\r' || true)"
  smoke_density="$(adb shell wm density 2>/dev/null | tr -d '\r' || true)"
  local size
  size="$(sed -nE 's/^Physical density: ([0-9]+)$/\1/p' <<<"$smoke_density")"
  [ -n "$smoke_font" ] && [ -n "$size" ] || die "could not read the device's text and display size"
  smoke_mark "changing the text size"
  adb shell settings put system font_scale 1.3
  sleep 4
  smoke_mark "changing the display size"
  adb shell wm density $((size * 9 / 10)) >/dev/null
  sleep 4
}

smoke_restore_sizes() {
  local override
  override="$(sed -nE 's/^Override density: ([0-9]+)$/\1/p' <<<"$smoke_density")"
  if [ "$smoke_font" = null ]; then
    adb shell settings delete system font_scale >/dev/null 2>&1 || true
  else
    adb shell settings put system font_scale "$smoke_font" >/dev/null 2>&1 || true
  fi
  adb shell wm density "${override:-reset}" >/dev/null 2>&1 || true
  smoke_font=""
}

# Switches between gestures and buttons for navigation. Android does that by
# enabling an overlay on its own resources, which reaches the app as a change
# of "assets paths" (a negative configuration_changed), as a new system theme
# does. A freshly started emulator also sends one by itself, sometimes just
# after the app launched (#1525).
smoke_overlay() { # navigation mode, as the navigation_mode setting has it
  local name=threebutton
  [ "$1" != 2 ] || name=gestural
  adb shell cmd overlay enable-exclusive --category "com.android.internal.systemui.navbar.$name" >/dev/null 2>&1
}

smoke_navigation() {
  local mode other=2
  mode="$(adb shell settings get secure navigation_mode 2>/dev/null | tr -d '\r' || true)"
  [[ "$mode" =~ ^[02]$ ]] || die "could not read the device's navigation mode (got \"$mode\")"
  [ "$mode" != 2 ] || other=0
  smoke_nav="$mode"
  smoke_mark "changing the navigation mode"
  smoke_overlay "$other" || die "could not change the device's navigation mode"
  sleep 4
  # Without the change this step would pass and test nothing.
  awk '
    /claudette-smoke: changing the navigation mode/ { on = 1 }
    on && $6 == "configuration_changed:" && $7 < 0 { seen = 1 }
    END { exit !seen }
  ' "$smoke_dir/logcat.txt" || die "changing the navigation mode did not reach the app as a configuration change"
}

smoke_restore_navigation() {
  smoke_overlay "$smoke_nav" || true
  smoke_nav=""
}

# Fails unless the app still has the process it had.
smoke_survived() { # application id, pid before, pid now, what changed
  if [ "$3" != "$2" ]; then
    adb logcat -b crash -d 2>/dev/null | tail -40 >&2 || true
    smoke_diagnostics "$1" "$2"
    die "$1 ended when the device's $4 changed (see android:configChanges in android/AndroidManifest.overlay.xml)"
  fi
  note "the app stayed up through a change of $4"
}

smoke_pid() { adb shell pidof "$1" 2>/dev/null | tr -d '\r' || true; }

# Installs and launches a build, then checks that the app is really up and
# that its QR scanner opens, on a debug or a release build alike:
#
# 1. the web view shows the bundled front end (the page's title and the
#    pairing screen's scan button are on screen);
# 2. the app stays up when the text size, display size or navigation mode
#    changes. Android recreates an activity for a change it does not declare,
#    and this Tauri version ends the process with its activity
#    (android/AndroidManifest.overlay.xml);
# 3. tapping that button opens the camera (Android's camera service says this
#    process connected to one) without the app dying. A release
#    build once crashed here, with R8 having removed classes the scanner's
#    ML Kit reaches by reflection (android/app/proguard-claudette.pro), and
#    only a release build shows that;
# 4. Android's crash log has nothing for the app.
#
# The log is recorded from before the launch, and a run prints what the
# system did to the app; a failed one also prints the app's own last lines.
#
# Takes `debug` (the default), `release` (what `release` left) or a path.
cmd_smoke() {
  local id pid="" now crashes pos="" rc i expect_title scan_label apk="${1:-debug}" out cameras camera_open=""
  require_device
  id="$(conf_get identifier)" || exit 1
  case "$apk" in
    debug) apk="$debug_apk" ;;
    release) apk="$(one_file "$release_dir" '*.apk')" ;;
  esac
  [ -n "$apk" ] && [ -f "$apk" ] || die "no APK to test; run \`make android-build\` or \`make android-release\` first"
  expect_title="$(sed -nE 's:.*<title>(.*)</title>.*:\1:p' "$repo_root/src/ui-mobile/index.html" | head -1)"
  [ -n "$expect_title" ] || die "no <title> in src/ui-mobile/index.html"
  # The scan button's label, from the strings the front end ships.
  scan_label="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["scan"])' \
    "$repo_root/src/ui-mobile/src/locales/en/pair.json" 2>/dev/null)" \
    || die "no \"scan\" string in src/ui-mobile/src/locales/en/pair.json"

  adb shell am force-stop "$id" >/dev/null 2>&1 || true
  adb logcat -b crash -c >/dev/null 2>&1 || true
  out="$(adb install -r "$apk" 2>&1)" || {
    echo "$out" >&2
    case "$out" in
      *INSTALL_FAILED_UPDATE_INCOMPATIBLE*)
        die "a build signed with another key is installed; remove it first with: adb uninstall $id (this deletes the app's pairings)" ;;
    esac
    die "could not install ${apk#"$repo_root"/}"
  }
  # Granted up front so the scanner opens instead of Android's permission
  # dialog, which this test could not answer.
  adb shell pm grant "$id" android.permission.CAMERA >/dev/null 2>&1 || true
  smoke_record
  smoke_mark "launching the app"
  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  pid="$(smoke_pid "$id")"

  # Up to three minutes: a CI emulator that has just booted can take a
  # while to draw a first web view. An app that has ended is not waited for.
  rc=1
  for i in $(seq 1 60); do
    rc=0
    pos="$(ui_locate "$expect_title" "$scan_label")" || rc=$?
    now="$(smoke_pid "$id")"
    if [ "$rc" -eq 0 ] || [ -z "$now" ] || [ "$now" != "$pid" ]; then break; fi
    if [ "$i" -lt 60 ]; then sleep 3; fi
  done
  if [ "$rc" -ne 0 ] || [ -z "$now" ] || [ "$now" != "$pid" ]; then
    adb logcat -b crash -d 2>/dev/null | tail -40 >&2 || true
    smoke_diagnostics "$id" "$pid"
    if [ -z "$now" ]; then
      die "$id is not running (its crash log, if any, is above)"
    fi
    if [ "$now" != "$pid" ]; then
      die "$id ended and was started again while this test waited for its screen (pid ${pid:-none}, then $now)"
    fi
    if [ "$rc" -eq 2 ]; then
      die "the app is up but its screen has no \"$scan_label\" button; this test expects the pairing screen a launch shows"
    fi
    die "the web view did not show the app within three minutes (expected a page titled \"$expect_title\")"
  fi
  note "web view shows \"$expect_title\" with its \"$scan_label\" button (pid $pid)"

  smoke_resize
  now="$(smoke_pid "$id")"
  smoke_restore_sizes
  smoke_survived "$id" "$pid" "$now" "text size and display size"
  smoke_navigation
  now="$(smoke_pid "$id")"
  smoke_restore_navigation
  smoke_survived "$id" "$pid" "$now" "navigation mode"
  # The button is found again: the page was laid out afresh.
  rc=1
  for i in $(seq 1 10); do
    sleep 2
    rc=0
    pos="$(ui_locate "$expect_title" "$scan_label")" || rc=$?
    if [ "$rc" -eq 0 ]; then break; fi
  done
  if [ "$rc" -ne 0 ]; then
    smoke_diagnostics "$id" "$pid"
    die "the app's screen did not come back after the device's settings changed"
  fi

  smoke_mark "tapping $scan_label"
  # shellcheck disable=SC2086 # two words on purpose: x and y
  adb shell input tap $pos
  # The camera service logs "CONNECT device <n> client for package <id>
  # (PID <pid>)". An app that shows an error instead of a scanner stays up
  # and logs no crash, so this is what tells the two apart.
  for i in $(seq 1 15); do
    sleep 2
    cameras="$(adb shell dumpsys media.camera 2>/dev/null | tr -d '\r' || true)"
    if grep -qE "[^S]CONNECT device .* package $id \\(PID $pid\\)" <<<"$cameras"; then
      camera_open=1
      break
    fi
  done
  # A crash can follow the camera opening (ML Kit loads then).
  sleep 6
  # Captured first: `adb | grep -q` under pipefail can report a match as a
  # failure, which would hide a crash.
  now="$(smoke_pid "$id")"
  crashes="$(adb logcat -b crash -d 2>/dev/null || true)"
  if [ -z "$camera_open" ]; then smoke_diagnostics "$id" "$pid"; fi
  # Stop the app (and its camera) before reporting.
  adb shell am force-stop "$id" >/dev/null 2>&1 || true
  if [ "$now" != "$pid" ] || grep -qF -- "$id" <<<"$crashes"; then
    tail -60 <<<"$crashes" >&2
    smoke_diagnostics "$id" "$pid"
    die "$id crashed or restarted after \"$scan_label\" was tapped (its crash log is above)"
  fi
  if [ -z "$camera_open" ]; then
    echo "android: what the camera service says about the app:" >&2
    grep -F -- "$id" <<<"$cameras" | head -10 >&2 || true
    die "tapping \"$scan_label\" did not open the camera within 30 seconds"
  fi
  smoke_timeline "$id"
  note "smoke test passed: the scanner opened, $id kept running and Android recorded no crash"
}

# Waits for the app's screen to show $2, taps it with `tap` as $3.
wait_for_ui() { # page title, label, [tap]
  local i pos
  for i in $(seq 1 40); do
    if pos="$(ui_locate "$1" "$2")"; then
      # shellcheck disable=SC2086 # two words on purpose: x and y
      [ "${3:-}" != tap ] || adb shell input tap $pos
      return 0
    fi
    [ "$i" -eq 40 ] || sleep 3
  done
  smoke_diagnostics "$(conf_get identifier)"
  die "the app's screen did not show \"$2\""
}

# Clears the app's data and plants a secrets file without a key. Sets `smoke_planted`, which has
# `smoke_unplant` clean up however the test ends.
smoke_planted=""
smoke_plant_store() { # application id
  local prefs="/data/data/$1/shared_prefs" owner
  smoke_planted="$1"
  trap 'smoke_unplant; smoke_cleanup' EXIT
  adb shell pm clear "$1" >/dev/null
  owner="$(adb shell stat -c %U "/data/data/$1" | tr -d '\r')"
  # What the store crate writes: its configuration, and one item whose name
  # has the crate's divider (an @ between two U+FEFF) and whose value here is
  # not a secret, or anything that decrypts.
  adb shell "mkdir -p $prefs && cat > $prefs/keyring-claudette.xml" <<'XML'
<?xml version='1.0' encoding='utf-8' standalone='yes' ?>
<map>
    <string name="vaultConfig">{&quot;name&quot;:&quot;claudette&quot;,&quot;filename&quot;:&quot;keyring-claudette&quot;,&quot;divider&quot;:&quot;\ufeff@\ufeff&quot;}</string>
    <string name="paired-connection:planted&#65279;@&#65279;planted">AAAA</string>
</map>
XML
  adb shell "chown -R $owner:$owner $prefs && chmod 771 $prefs && chmod 660 $prefs/keyring-claudette.xml && restorecon -R $prefs"
}
smoke_unplant() {
  [ -n "$smoke_planted" ] || return 0
  adb shell am force-stop "$smoke_planted" >/dev/null 2>&1 || true
  # A test may have left the file unreadable.
  adb shell chmod 660 "/data/data/$smoke_planted/shared_prefs/keyring-claudette.xml" >/dev/null 2>&1 || true
  adb shell pm clear "$smoke_planted" >/dev/null 2>&1 || true
  smoke_planted=""
}

# The app when the Keystore key behind its saved secrets is gone (#1502): it
# must say so and, once the user clears them, be able to pair again. No unit
# test reaches that code (src-mobile/src/android.rs calls Android).
#
# An app's key cannot be deleted from outside, so this clears the app's data
# (its key goes too) and plants a secrets file, which then has no key. It
# needs root, which emulator images other than Google Play's have, and it
# deletes the app's pairings: for CI and throwaway emulators.
cmd_smoke_lost_key() {
  local id apk="${1:-debug}" title prefs before after
  require_device
  id="$(conf_get identifier)" || exit 1
  case "$apk" in
    debug) apk="$debug_apk" ;;
    release) apk="$(one_file "$release_dir" '*.apk')" ;;
  esac
  [ -n "$apk" ] && [ -f "$apk" ] || die "no APK to test; run \`make android-build\` or \`make android-release\` first"
  adb shell getprop ro.kernel.qemu | grep -q 1 || die "smoke-lost-key deletes the app's data; it only runs on an emulator"
  title="$(sed -nE 's:.*<title>(.*)</title>.*:\1:p' "$repo_root/src/ui-mobile/index.html" | head -1)"
  label() {
    python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' \
      "$repo_root/src/ui-mobile/src/locales/en/pair.json" "$1"
  }

  adb root >/dev/null
  adb wait-for-device
  adb install -r "$apk" >/dev/null
  smoke_record
  prefs="/data/data/$id/shared_prefs"
  smoke_plant_store "$id"

  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  wait_for_ui "$title" "$(label storage_reset)" tap
  wait_for_ui "$title" "$(label storage_confirm)" tap
  wait_for_ui "$title" "$(label scan)"
  if adb shell grep -q planted "$prefs/keyring-claudette.xml"; then
    die "the unreadable secrets are still on disk after they were cleared"
  fi
  # A new process opens the store from the disk, with its new key.
  adb shell am force-stop "$id"
  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  wait_for_ui "$title" "$(label scan)"
  adb shell am force-stop "$id"
  note "the app offered to clear the lost secrets, and its store works again"

  # The store is intact now, file and key. A file Android cannot read once
  # must not count as a lost key, and nothing may be cleared or rewritten.
  before="$(adb shell sha256sum "$prefs/keyring-claudette.xml" | cut -d' ' -f1)"
  adb shell chmod 000 "$prefs/keyring-claudette.xml"
  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  wait_for_ui "$title" "$(label storage_retry)"
  adb shell am force-stop "$id"
  adb shell chmod 660 "$prefs/keyring-claudette.xml"
  after="$(adb shell sha256sum "$prefs/keyring-claudette.xml" | cut -d' ' -f1)"
  [[ "$before" =~ ^[0-9a-f]{64}$ ]] && [ "$before" = "$after" ] || die "the app changed a store it could not read"
  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  wait_for_ui "$title" "$(label scan)"
  adb shell am force-stop "$id"
  note "an intact store that could not be read once was kept"

  # Without a key only the app's own check (`refuse_unread`) keeps the store
  # crate from taking the unreadable file for an empty one and writing a new
  # store over it. Android 7 to 11 report a Keystore that is down like this.
  smoke_plant_store "$id"
  before="$(adb shell sha256sum "$prefs/keyring-claudette.xml" | cut -d' ' -f1)"
  adb shell chmod 000 "$prefs/keyring-claudette.xml"
  adb shell am start -W -n "$id/.MainActivity" >/dev/null
  wait_for_ui "$title" "$(label storage_reset)"
  adb shell am force-stop "$id"
  after="$(adb shell sha256sum "$prefs/keyring-claudette.xml" | cut -d' ' -f1)"
  [[ "$before" =~ ^[0-9a-f]{64}$ ]] && [ "$before" = "$after" ] \
    || die "the app wrote over a store it could not read and had no key for"
  smoke_unplant
  note "lost key test passed: an unreadable store without a key was not written over"
}

# --- Signed release -------------------------------------------------------------

keytool_bin() { if [ -n "${JAVA_HOME:-}" ]; then echo "$JAVA_HOME/bin/$1"; else echo "$1"; fi; }

# Exactly one file matching NAME in DIR, or nothing.
one_file() {
  local files=()
  if [ -d "$1" ]; then
    while IFS= read -r f; do files+=("$f"); done < <(find "$1" -maxdepth 1 -type f -name "$2")
  fi
  [ "${#files[@]}" -le 1 ] || die "more than one $2 in $1"
  if [ "${#files[@]}" -eq 1 ]; then echo "${files[0]}"; fi
}

# The release build, unsigned: Claudette-<version>-<n>-unsigned.apk (aligned,
# ready to sign) and .aab in gen/android/unsigned. The names are what
# android-sign.sh expects, which in android.yml comes from another commit
# than this file.
build_unsigned() { # targets
  local config version name apk aab
  config="$(tauri_config)" || exit 1
  version="$(mobile_version)" || exit 1
  # Regenerate so the release reflects tracked config only.
  cmd_init
  use_selected_rust
  isolate_rustflags
  (cd "$mobile" && run_tauri android build --ci --apk --aab --target "$@" --config "$config")
  apk="$(one_file "$android/app/build/outputs/apk/universal/release" '*.apk')"
  aab="$(one_file "$android/app/build/outputs/bundle/universalRelease" '*.aab')"
  [ -n "$apk" ] && [ -n "$aab" ] || die "the build left no release APK or AAB under ${android#"$repo_root"/}/app/build/outputs"

  name="Claudette-$version-$ANDROID_BUILD_NUMBER-unsigned"
  rm -rf "$unsigned_dir"
  mkdir -p "$unsigned_dir"
  # 16 KB for the uncompressed native libraries. Before signing: zipalign
  # after it would break the signature.
  "$(build_tool zipalign)" -f -P 16 4 "$apk" "$unsigned_dir/$name.apk"
  cp "$aab" "$unsigned_dir/$name.aab"
  note "unsigned files are in ${unsigned_dir#"$repo_root"/}"
}

sign_and_verify() { # targets; the signing variables are in the environment
  local files=() f
  ANDROID_BUILD_TOOLS="$(dirname "$(build_tool apksigner)")" "$sign_script" sign "$unsigned_dir" "$release_dir"
  while IFS= read -r f; do files+=("$f"); done < <(find "$release_dir" -maxdepth 1 -type f | sort)
  ANDROID_TARGETS="$*" cmd_verify "${files[@]}"
}

require_build_number() {
  [ -n "${ANDROID_BUILD_NUMBER:-}" ] \
    || die "set ANDROID_BUILD_NUMBER to a versionCode higher than any already released"
}

# The ABIs of a release, into `targets`. Checked in a plain call first: a
# failure inside the process substitution would go unnoticed.
release_targets() {
  local t
  targets=()
  build_targets "aarch64 armv7 x86_64" >/dev/null
  while IFS= read -r t; do targets+=("$t"); done < <(build_targets "aarch64 armv7 x86_64")
}

cmd_release_unsigned() {
  local targets
  require_build_number
  check_android_tools
  release_targets
  # Not needed here, so nothing the build runs should inherit them.
  unset ANDROID_KEYSTORE_PATH ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD
  build_unsigned "${targets[@]}"
}

cmd_sign() {
  local targets
  require_build_number
  check_android_tools
  release_targets
  sign_and_verify "${targets[@]}"
}

# A signed release build: an APK that installs directly on a phone, and an
# AAB for Google Play. The keystore comes only from the environment, and is
# opened once at the start so a wrong password or alias fails now and not
# after the build. The passwords are taken out of the environment before the
# build starts, so nothing the build runs (Gradle, cargo build scripts, the
# front end's tooling) inherits them. This shell and its parent still hold
# them, where a process of the same user can look: a release from code or
# dependencies you do not trust needs the two commands above, apart.
cmd_release() {
  local targets
  require_build_number
  check_android_tools
  "$sign_script" check
  release_targets
  export -n ANDROID_KEYSTORE_PATH ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD
  build_unsigned "${targets[@]}"
  export ANDROID_KEYSTORE_PATH ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD
  sign_and_verify "${targets[@]}"
}

# --- Verify ---------------------------------------------------------------------

failed=0
check() { # name, expected, actual
  if [ "$2" = "$3" ]; then
    note "$1 = $3"
  else
    echo "android: $1 is \"$3\", expected \"$2\"" >&2
    failed=1
  fi
}
fail() { echo "android: $*" >&2; failed=1; }

# 64-bit libraries must load on devices with 16 KB memory pages, which Google
# Play requires: every LOAD segment aligned to at least 16 KB. DIR holds
# lib/<abi>/*.so (an unpacked APK) or base/lib/<abi>/*.so (an AAB).
check_page_size() {
  local dir="$1" readelf so abi align bad=0 count=0
  readelf="$(find "$ndk/toolchains/llvm/prebuilt" -maxdepth 3 -name llvm-readelf 2>/dev/null | head -1)"
  [ -n "$readelf" ] || { fail "no llvm-readelf in the NDK at $ndk; cannot check 16 KB page alignment"; return; }
  while IFS= read -r so; do
    abi="$(basename "$(dirname "$so")")"
    case "$abi" in arm64-v8a | x86_64) ;; *) continue ;; esac
    count=$((count + 1))
    while IFS= read -r align; do
      if [ $((align)) -lt 16384 ]; then
        fail "$abi/$(basename "$so") has a LOAD segment aligned to $align, less than 16 KB"
        bad=1
      fi
    done < <("$readelf" -lW "$so" | awk '$1 == "LOAD" { print $NF }')
  done < <(find "$dir" -name '*.so' -type f)
  if [ "$bad" -eq 0 ]; then note "16 KB page size = $count 64-bit libraries aligned"; fi
}

# The ABIs expected in a build: ANDROID_TARGETS when set (as `release` sets
# it), otherwise not checked.
check_abis() { # actual ABIs, space separated
  local t want=""
  [ -n "${ANDROID_TARGETS:-}" ] || { note "ABIs = $1 (ANDROID_TARGETS unset, not checked)"; return; }
  for t in $ANDROID_TARGETS; do want+="$(abi_of "$t") "; done
  check ABIs "$(tr ' ' '\n' <<<"$want" | sort | xargs)" "$(tr ' ' '\n' <<<"$1" | sort | xargs)"
}

# The signer must be the keystore's certificate when the keystore is given.
check_signer() { # sha256 of the file's signing certificate
  if [ -n "${ANDROID_KEYSTORE_PATH:-}" ] && [ -n "${ANDROID_KEY_ALIAS:-}" ] && [ -n "${ANDROID_KEYSTORE_PASSWORD:-}" ]; then
    local want
    want="$("$sign_script" fingerprint)" || exit 1
    check "signing certificate SHA-256" "$want" "$1"
  else
    note "signing certificate SHA-256 = $1 (no keystore given, not compared)"
  fi
}

verify_apk() {
  local apk="$1" work="$2" aapt2 badging manifest id version got perms debuggable=no sha certs
  aapt2="$(build_tool aapt2)"
  badging="$("$aapt2" dump badging "$apk")" || { fail "$apk is not a readable APK"; return; }
  manifest="$("$aapt2" dump xmltree --file AndroidManifest.xml "$apk")"
  # `name='value'` on the package line, or a `name:'value'` line of its own.
  badge() { sed -nE "s/^(.* )?$1[=:]'([^']*)'.*/\2/p" <<<"$badging" | head -1; }

  id="$(conf_get identifier)" || exit 1
  version="$(mobile_version)" || exit 1
  check "application ID" "$id" "$(badge name)"
  # versionName keeps what Cargo.toml says, pre-release suffix included.
  check versionName "$version" "$(badge versionName)"
  got="$(badge versionCode)"
  if [ -n "${ANDROID_BUILD_NUMBER:-}" ]; then
    check versionCode "$ANDROID_BUILD_NUMBER" "$got"
  else
    note "versionCode = $got (ANDROID_BUILD_NUMBER unset, not checked)"
  fi
  check minSdkVersion "$(conf_get bundle.android.minSdkVersion)" "$(badge minSdkVersion)"
  check targetSdkVersion "$target_sdk" "$(badge targetSdkVersion)"

  # Permissions: exactly the allowed ones, no more.
  perms="$(sed -nE "s/^uses-permission(-sdk-[0-9]+)?: name='([^']*)'.*/\2/p" <<<"$badging" | sort -u)"
  got="$(comm -23 <(echo "$perms") <(sed '/^$/d' <<<"${allowed_permissions//<application id>/$id}" | sort -u))"
  if [ -n "$got" ]; then
    fail "the manifest asks for permissions that are not in scripts/android.sh's allowed_permissions: $(tr '\n' ' ' <<<"$got")"
  else
    note "permissions = $(tr '\n' ' ' <<<"$perms" | sed "s/android\.permission\.//g; s/ $//") (all allowed)"
  fi

  # Backups off (android/AndroidManifest.overlay.xml).
  if grep -qE 'android:allowBackup\([^)]*\)=false' <<<"$manifest" && grep -q 'android:dataExtractionRules' <<<"$manifest"; then
    note "backup = off (allowBackup false, data extraction rules set)"
  else
    fail "the manifest does not turn backups off: android/AndroidManifest.overlay.xml was not merged"
  fi

  # Signature, and which key signed it.
  certs="$("$(build_tool apksigner)" verify --print-certs "$apk" 2>&1)" || { fail "the APK's signature does not verify (apksigner verify)"; certs=""; }
  sha="$(sed -nE 's/^Signer #1 certificate SHA-256 digest: ([0-9a-f]{64}).*/\1/p' <<<"$certs" | head -1)"
  if grep -q '^application-debuggable' <<<"$badging"; then debuggable=yes; fi
  if grep -q '^Signer #1 certificate DN: .*CN=Android Debug' <<<"$certs"; then
    note "signature = valid, Gradle's debug key (a debug build; debuggable = $debuggable)"
  elif [ -n "$sha" ]; then
    note "signature = valid (apksigner verify)"
    check_signer "$sha"
    check debuggable no "$debuggable"
    if grep -qE 'android:usesCleartextTraffic\([^)]*\)=true' <<<"$manifest"; then
      fail "a release build allows cleartext traffic"
    fi
  fi

  # The platform certificate verifier's Kotlin half, which the Rust code
  # calls through JNI (relay connections fail without it). A release build
  # keeps it only because of android/app/proguard-claudette.pro.
  unzip -q -o "$apk" 'classes*.dex' -d "$work" 2>/dev/null || fail "$apk has no classes.dex"
  if LC_ALL=C grep -qa 'Lorg/rustls/platformverifier/CertificateVerifier;' "$work"/classes*.dex 2>/dev/null; then
    note "certificate verifier = org.rustls.platformverifier.CertificateVerifier is in the APK"
  else
    fail "the APK has no org.rustls.platformverifier.CertificateVerifier: claudette.gradle was not applied, or R8 removed the class"
  fi

  unzip -q -o "$apk" 'lib/*' -d "$work" 2>/dev/null || fail "$apk has no native libraries"
  check_abis "$(find "$work/lib" -mindepth 1 -maxdepth 1 -type d -exec basename {} \; 2>/dev/null | sort | xargs)"
  if [ -z "$(find "$work/lib" -name 'libclaudette_mobile_lib.so' 2>/dev/null | head -1)" ]; then
    fail "$apk has no libclaudette_mobile_lib.so"
  fi
  "$(build_tool zipalign)" -c -P 16 4 "$apk" >/dev/null 2>&1 || fail "the APK is not zip-aligned for 16 KB pages (zipalign -c -P 16 4)"
  check_page_size "$work/lib"
}

# An AAB's manifest is a protobuf that the SDK's tools cannot print, so the
# version and permissions are checked on the APK built in the same Gradle
# run. Here: the signature and signer, the ABIs, and 16 KB alignment.
verify_aab() {
  local aab="$1" work="$2" out sha
  unzip -q -o "$aab" 'base/lib/*' BundleConfig.pb -d "$work" 2>/dev/null || { fail "$aab is not a readable app bundle"; return; }
  out="$("$(keytool_bin jarsigner)" -verify "$aab" 2>&1)" || true
  if grep -q '^jar verified' <<<"$out"; then
    note "signature = valid (jarsigner -verify)"
    out="$("$(keytool_bin keytool)" -printcert -jarfile "$aab" 2>/dev/null)" || true
    sha="$(sed -nE 's/^[[:space:]]*SHA-?256:[[:space:]]*([0-9A-Fa-f:]+).*/\1/p' <<<"$out" | head -1 | tr -d ':' | tr 'A-F' 'a-f')"
    check_signer "$sha"
  else
    fail "the AAB is not signed, or its signature does not verify (jarsigner -verify)"
  fi
  check_abis "$(find "$work/base/lib" -mindepth 1 -maxdepth 1 -type d -exec basename {} \; 2>/dev/null | sort | xargs)"
  check_page_size "$work/base/lib"
}

# Checks built .apk and .aab files against tracked config. Prints only
# public values (a certificate fingerprint is one); never a password.
cmd_verify() {
  check_android_tools
  local files=("$@") f work
  if [ "${#files[@]}" -eq 0 ] || [ -z "${files[0]}" ]; then
    files=()
    while IFS= read -r f; do files+=("$f"); done < <(find "$release_dir" -maxdepth 1 -type f \( -name '*.apk' -o -name '*.aab' \) 2>/dev/null | sort)
    [ "${#files[@]}" -gt 0 ] || die "nothing to verify: pass .apk or .aab files, or run \`make android-release\` first"
  fi
  work="$(mktemp -d)"
  # shellcheck disable=SC2064 # expand now: $work is local to this function
  trap "rm -rf '$work'" EXIT
  for f in "${files[@]}"; do
    [ -f "$f" ] || die "$f does not exist"
    rm -rf "${work:?}"/*
    note "checking ${f#"$repo_root"/}"
    case "$f" in
      *.apk) verify_apk "$f" "$work" ;;
      *.aab) verify_aab "$f" "$work" ;;
      *) die "verify takes .apk and .aab files (got $f)" ;;
    esac
  done
  [ "$failed" -eq 0 ] || die "the build does not match the tracked configuration"
  note "verified ${#files[@]} file(s)"
}

# The build never gets the passwords (see cmd_release), so a log should not
# hold one. GitHub masks secrets in its own log view but not in an uploaded
# file, so run this before sharing the log of a build on a machine that has
# the keystore. android.yml has no log to check (its build job holds
# no password), but it still greps for this case label. Never prints a value. Variables that are unset are skipped.
cmd_check_log() {
  local log="${1:-}" v found=0
  [ -n "$log" ] && [ -f "$log" ] || die "check-log needs the path of a log file"
  for v in ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_PASSWORD; do
    [ -n "${!v:-}" ] || continue
    if grep -qF -- "${!v}" "$log"; then echo "android: $v is in the log" >&2; found=1; fi
  done
  [ "$found" -eq 0 ] || die "$log holds a signing password; do not attach it"
  note "${log#"$repo_root"/} holds no signing password"
}

case "${1:-}" in
  setup) cmd_setup ;;
  sdk-packages) cmd_sdk_packages ;;
  init) cmd_init ;;
  build) cmd_build ;;
  run) cmd_run ;;
  smoke) cmd_smoke "${2:-}" ;;
  smoke-lost-key) cmd_smoke_lost_key "${2:-}" ;;
  release) cmd_release ;;
  release-unsigned) cmd_release_unsigned ;;
  sign) cmd_sign ;;
  verify) shift; cmd_verify "$@" ;;
  check-log) cmd_check_log "${2:-}" ;;
  *) usage; exit 2 ;;
esac
