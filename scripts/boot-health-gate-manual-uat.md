# Boot-health gate: manual UAT

Companion to `scripts/smoke-boot-health-gate.sh` (the rollback helper against a
synthetic install, both backup locations). This covers what needs a running app
and a person: the probation timer, the acknowledgement after a healthy boot and
the two dialogs. Background: utensils/claudette#731.

Run everything on a throwaway data dir so a real install is never touched:

```bash
UAT="$(mktemp -d)"
export CLAUDETTE_DATA_DIR="$UAT/data" CLAUDETTE_HOME="$UAT/home"
mkdir -p "$CLAUDETTE_DATA_DIR" "$CLAUDETTE_HOME"
cargo build -p claudette-egui
APP="$PWD/target/debug/claudette-egui"
sentinel() { # status, install_kind, target, backup, attempts
  cat >"$CLAUDETTE_DATA_DIR/boot-probation.json" <<EOF
{"status": "$1", "failed_version": "9.9.9-test", "previous_version": "0.0.0-baseline",
 "download_url": "https://example.invalid/test.dmg", "install_kind": "$2",
 "target_path": "$3", "executable_path": "$3/claudette-app", "backup_path": $4,
 "backup_error": null, "attempts": $5, "data_dir": "$CLAUDETTE_DATA_DIR",
 "created_at": "$(date -u +%FT%TZ)"}
EOF
}
```

Logs: `$CLAUDETTE_DATA_DIR/logs/`, target `claudette::updater`.

## 1. A healthy boot clears the sentinel

`sentinel pending unsupported "$UAT/install" null 0`, then run `"$APP"`.

Pass: the window paints normally; `boot-probation.json` is gone within two
seconds of the sidebar filling; no dialog; no `boot-rollback-report.json`.

## 2. Force-quits don't roll back a build that already booted

`sentinel pending unsupported "$UAT/install" null 1`, then run `"$APP"`.

Pass: the sentinel is removed at startup and the log says `boot probation
cleared after reaching attempt threshold without a rollback`.

## 3. The timer rolls back a build that never acknowledges

1. Temporarily comment out the `acknowledge_boot` call in `boot_frame`
   (`src-egui/src/backend/updater/mod.rs`) and rebuild.
2. Make an install and a backup, then launch from the install:

   ```bash
   mkdir -p "$UAT/install" "$CLAUDETTE_DATA_DIR/updates/previous/0.0.0-baseline/install"
   cp "$APP" "$UAT/install/claudette-app"
   cp "$APP" "$CLAUDETTE_DATA_DIR/updates/previous/0.0.0-baseline/install/claudette-app"
   echo restored >"$CLAUDETTE_DATA_DIR/updates/previous/0.0.0-baseline/install/marker"
   sentinel pending windows_install_dir "$UAT/install" \
     "\"$CLAUDETTE_DATA_DIR/updates/previous/0.0.0-baseline/install\"" 0
   CLAUDETTE_BOOT_PROBATION_SECS=2 "$UAT/install/claudette-app"
   ```

Pass: the app exits about two seconds in; the helper restores the backup
(`$UAT/install/marker` reads `restored`); the next launch shows the "Claudette
update rolled back" dialog naming 9.9.9-test and 0.0.0-baseline, once.

Undo the source change.

## 4. A rollback that failed tells the user

```bash
cat >"$CLAUDETTE_DATA_DIR/boot-rollback-report.json" <<EOF
{"failed_version": "9.9.9-test", "previous_version": "0.0.0-baseline",
 "download_url": "https://example.invalid/test.dmg", "restored": false,
 "error": "synthetic UAT failure"}
EOF
"$APP"
```

Pass: the dialog is titled "Claudette update rollback failed", shows the URL and
the error, and the report file is removed after it is dismissed.

## Cleanup

`rm -rf "$UAT"`, and unset the two variables.
