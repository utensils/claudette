#!/usr/bin/env bash
# Local smoke test for the post-update boot-health gate (issue 731).
#
# This exercises what can be without a real auto-update: the rollback helper's
# restore and relaunch, the sentinel and report files, and both places a backup
# may be: the app's own, inside the data dir, and the one Tauri's updater made
# (`<claudette_home>/updates/previous/<version>/`) before it installed this app.
# The timer and the dialog are in boot-health-gate-manual-uat.md.
#
# For each backup location it builds a synthetic install and backup in a temp
# dir, writes boot-probation.json, runs
# `claudette-egui --boot-rollback-helper <sentinel> <dead pid>` and asserts that
# the install matches the backup, the sentinel is gone and
# boot-rollback-report.json says restored=true.
#
# Run it from the worktree root:
#   ./scripts/smoke-boot-health-gate.sh
#
# Exits non-zero on any assertion failure. Cleans up the temp dir
# unless $KEEP_TMP=1 (handy when triaging a failed run).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "==> building claudette-egui (debug)"
if [ -z "${IN_NIX_SHELL:-}" ] && command -v nix >/dev/null 2>&1; then
  nix develop -c cargo build -p claudette-egui >/dev/null
else
  cargo build -p claudette-egui >/dev/null
fi
APP_BIN="${CARGO_TARGET_DIR:-$ROOT/target}/debug/claudette-egui"
[ -x "$APP_BIN" ] || { echo "expected $APP_BIN to be executable" >&2; exit 1; }

TMP="$(cd "$(mktemp -d -t claudette-boot-smoke.XXXXXX)" && pwd -P)"
if [ "${KEEP_TMP:-0}" != "1" ]; then
  trap 'rm -rf "$TMP"' EXIT
else
  echo "==> KEEP_TMP=1: smoke artifacts left at $TMP"
fi

# A PID that is certainly dead, so the helper doesn't wait for it.
( exit 0 ) &
DEAD_PID=$!
wait "$DEAD_PID" 2>/dev/null || true

run_case() { # label, backup dir relative to the case dir
  local dir="$TMP/$1"
  local data="$dir/data" home="$dir/home" install="$dir/install" backup="$dir/$2"
  local sentinel="$data/boot-probation.json" report="$data/boot-rollback-report.json"
  mkdir -p "$data" "$home" "$install" "$backup"
  echo broken >"$install/claudette-app"
  # The helper relaunches what it restored, so it has to run.
  printf '#!/bin/sh\n# RESTORED_BACKUP_MARKER\nexit 0\n' >"$backup/claudette-app"
  chmod +x "$backup/claudette-app"
  cat >"$sentinel" <<EOF
{
  "status": "rollback_in_progress",
  "failed_version": "0.24.0",
  "previous_version": "0.23.0",
  "download_url": "https://example.invalid/Claudette-0.23.0.dmg",
  "install_kind": "windows_install_dir",
  "target_path": "$install",
  "executable_path": "$install/claudette-app",
  "backup_path": "$backup",
  "backup_error": null,
  "attempts": 1,
  "data_dir": "$data",
  "created_at": "2026-05-09T00:00:00+00:00"
}
EOF

  echo "==> $1: running the rollback helper"
  CLAUDETTE_DATA_DIR="$data" CLAUDETTE_HOME="$home" \
    "$APP_BIN" --boot-rollback-helper "$sentinel" "$DEAD_PID" >"$dir/helper.log" 2>&1 \
    || { cat "$dir/helper.log" >&2; echo "SMOKE FAILED: $1: helper exited non-zero" >&2; exit 1; }

  local problem=""
  [ ! -f "$sentinel" ] || problem="sentinel not removed"
  grep -q '"restored": true' "$report" 2>/dev/null || problem="no report with restored=true"
  { [ -x "$install/claudette-app" ] && grep -q RESTORED_BACKUP_MARKER "$install/claudette-app"; } \
    || problem="install does not match the backup"
  [ -z "$problem" ] || { cat "$dir/helper.log" >&2; echo "SMOKE FAILED: $1: $problem" >&2; exit 1; }
  echo "  ✓ restored, report written, sentinel removed"
}

run_case own-backup data/updates/previous/0.23.0/install
run_case tauri-backup home/updates/previous/0.23.0/install

echo "==> SMOKE PASSED"
