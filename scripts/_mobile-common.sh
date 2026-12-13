#!/usr/bin/env bash
# shellcheck disable=SC2154 # repo_root and mobile are set by the sourcing script
# Shared helpers for the mobile build scripts (ios-sim.sh, android.sh).
# Source, don't exec. Before sourcing, the caller sets `repo_root` and
# `mobile` (the src-mobile directory) and defines `die`.
#
# What both platforms share lives here so it is decided once: which Tauri
# CLI runs and how, which Rust toolchain the native build phase sees, where
# the app's version comes from, and the icon and background it is drawn with.

# The app's dark background, --app-bg in src/ui-mobile/src/design/theme.css.
# The icons are drawn on it; ios/LaunchScreen.storyboard and the Android
# window theme use it too.
# shellcheck disable=SC2034 # used by the scripts that source this file
app_bg="#1c1815"
# shellcheck disable=SC2034
icon_source="$repo_root/assets/logo.png"

# mise's toolchain exposes `tauri` (npm CLI); the Nix devshell exposes
# `cargo tauri` / `cargo-tauri`. Same resolution order as scripts/dev.sh.
#
# `tauri ios init` and `tauri android init` write the command that started
# them into the generated project (Xcode's "Build Rust Code" phase, Gradle's
# rustBuild* tasks), which later runs it from another directory: gen/apple
# for Xcode, src-mobile/ for Gradle. The npm CLI started bare records
# `node <path relative to cwd>`, which does not resolve from gen/apple;
# started as a package script (`bun run tauri`) it records `bun tauri`,
# which bun resolves from any directory under src-mobile/ through
# src-mobile/package.json. Callers must run this from src-mobile/.
run_tauri() {
  if command -v tauri >/dev/null 2>&1; then
    bun run --silent tauri "$@"
  elif cargo tauri --version >/dev/null 2>&1; then
    cargo tauri "$@"
  elif command -v cargo-tauri >/dev/null 2>&1; then
    cargo-tauri "$@"
  else
    die "no Tauri CLI found; run \`make setup\` (mise) or enter the Nix devshell"
  fi
}

# The native build phase does not always inherit the shell's toolchain
# selection. For Xcode the CLI hands xcodebuild only PATH, TMPDIR, CARGO_*,
# RUST_* and TAURI_* (tauri-cli src/mobile/mod.rs `env_vars`), so
# RUSTUP_HOME and RUSTUP_TOOLCHAIN (how mise selects its pinned Rust) never
# reach it, and the rustup proxy there falls back to ~/.rustup. A Gradle
# daemon left running by an earlier build keeps that build's environment.
# Put the selected toolchain's real binaries first on PATH, which both
# pass on.
use_selected_rust() {
  if command -v rustup >/dev/null 2>&1; then
    PATH="$(dirname "$(rustup which cargo)"):$PATH"
    export PATH
  fi
}

# The marketing version: src-mobile/Cargo.toml's `version` line, the line
# nightly.yml stamps and scripts/check-cargo-version-sync.sh checks.
# tauri.conf.json has no `version` (the CLI would otherwise use 1.0.0 for
# the generated project), so each script passes this with --config.
mobile_version() {
  local v
  v="$(sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$mobile/Cargo.toml" | head -1)"
  [[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]] \
    || die "no semver \`version\` in src-mobile/Cargo.toml (found \"$v\")"
  echo "$v"
}
