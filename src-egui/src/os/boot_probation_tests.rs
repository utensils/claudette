use super::*;
use tempfile::tempdir;

/// A pending sentinel for an AppImage-style install whose executable is
/// `exe` (any existing file works: ownership compares paths).
fn sample(data_dir: &Path, exe: &Path, backup: Option<PathBuf>) -> BootProbation {
    BootProbation {
        status: ProbationStatus::Pending,
        failed_version: "0.31.0".to_string(),
        previous_version: "0.30.0".to_string(),
        download_url: "https://example.invalid/download".to_string(),
        install_kind: InstallKind::LinuxAppImage,
        target_path: exe.to_path_buf(),
        executable_path: exe.to_path_buf(),
        backup_path: backup,
        backup_error: None,
        attempts: 0,
        data_dir: data_dir.to_path_buf(),
        created_at: "2026-12-20T00:00:00Z".to_string(),
        latest_stage: None,
        probation_secs: None,
        log_tail: None,
    }
}

fn fake_exe(dir: &Path) -> PathBuf {
    let exe = dir.join("Claudette.AppImage");
    std::fs::write(&exe, b"binary").unwrap();
    exe
}

fn read(dir: &Path) -> BootProbation {
    read_probation_path(&sentinel_path(dir)).unwrap()
}

/// The JSON Tauri writes (`serde_json::to_vec_pretty` of its struct).
const TAURI_SENTINEL: &str = r#"{
  "status": "pending",
  "failed_version": "0.25.0",
  "previous_version": "0.24.0",
  "download_url": "https://example.invalid/download",
  "install_kind": "mac_app",
  "target_path": "/Applications/Claudette.app",
  "executable_path": "/Applications/Claudette.app/Contents/MacOS/claudette-app",
  "backup_path": null,
  "backup_error": null,
  "attempts": 1,
  "data_dir": "/tmp/claudette",
  "created_at": "2026-05-10T00:00:00Z",
  "latest_stage": {
    "stage": "webview_created",
    "recorded_at": "2026-05-10T00:00:01Z"
  }
}"#;

#[test]
fn reads_the_sentinel_tauri_writes() {
    let tmp = tempdir().unwrap();
    std::fs::write(sentinel_path(tmp.path()), TAURI_SENTINEL).unwrap();
    let got = read(tmp.path());
    assert_eq!(got.status, ProbationStatus::Pending);
    assert_eq!(got.install_kind, InstallKind::MacApp);
    assert_eq!(got.attempts, 1);
    assert_eq!(
        got.latest_stage.map(|s| s.stage),
        Some(BootStage::WebviewCreated)
    );
    assert_eq!(
        sentinel_path(tmp.path()).file_name().unwrap(),
        "boot-probation.json"
    );
    assert_eq!(
        report_path(tmp.path()).file_name().unwrap(),
        "boot-rollback-report.json"
    );
}

#[test]
fn writes_tauri_field_names_and_snake_case_status() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    let mut p = sample(tmp.path(), &exe, None);
    p.status = ProbationStatus::RollbackFailed;
    write_probation(tmp.path(), &p).unwrap();
    let raw = std::fs::read_to_string(sentinel_path(tmp.path())).unwrap();
    assert!(raw.contains("\"status\": \"rollback_failed\""));
    assert!(raw.contains("\"install_kind\": \"linux_app_image\""));
    for key in [
        "failed_version",
        "previous_version",
        "backup_path",
        "attempts",
    ] {
        assert!(raw.contains(&format!("\"{key}\"")), "missing {key}");
    }
}

#[test]
fn another_installs_sentinel_is_left_alone() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    std::fs::write(sentinel_path(tmp.path()), TAURI_SENTINEL).unwrap();

    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::Idle);
    assert!(!record_boot_stage(tmp.path(), &exe, BootStage::ReactMounted, None).unwrap());
    acknowledge_boot(tmp.path(), &exe).unwrap();
    assert!(matches!(
        handle_timeout(tmp.path(), &exe),
        TimeoutOutcome::Ignored
    ));
    // Untouched: still the Tauri bundle's sentinel.
    assert_eq!(
        std::fs::read_to_string(sentinel_path(tmp.path())).unwrap(),
        TAURI_SENTINEL
    );
}

#[test]
fn mac_app_target_owns_executables_inside_the_bundle() {
    let tmp = tempdir().unwrap();
    let bundle = tmp.path().join("Claudette.app");
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    let egui = macos.join("claudette-egui");
    std::fs::write(&egui, b"x").unwrap();
    let mut p = sample(tmp.path(), &macos.join("claudette-app"), None);
    p.install_kind = InstallKind::MacApp;
    p.target_path = bundle;
    assert!(owns(&p, &egui));
    assert!(!owns(&p, &tmp.path().join("elsewhere/claudette-egui")));
    assert!(!owns(&p, Path::new("")));
}

/// An install Tauri just replaced with this shell, and the backup and the
/// sentinel it left (`prepare_for_update` in that release, macOS).
#[cfg(unix)]
struct FromTauri {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    home: PathBuf,
    app: PathBuf,
    backup: PathBuf,
}

#[cfg(unix)]
impl FromTauri {
    /// `binary`: what the new bundle calls its executable.
    fn new(binary: &str) -> Self {
        let tmp = tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        // Reached through a link, as `/tmp` is on macOS.
        std::fs::create_dir(root.join("real")).unwrap();
        std::os::unix::fs::symlink("real", root.join("link")).unwrap();
        let app = root.join("link/Claudette.app");
        let home = root.join("home/.claudette");
        let backup = home.join("updates/previous/0.30.0-dev.7_x/Claudette.app");
        for (bundle, exe, text) in [(&app, binary, "new"), (&backup, "claudette-app", "old")] {
            std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
            std::fs::write(bundle.join("Contents/MacOS").join(exe), text).unwrap();
        }
        let data = root.join("data");
        std::fs::create_dir(&data).unwrap();
        let sentinel = format!(
            r#"{{
  "status": "pending",
  "failed_version": "0.31.0",
  "previous_version": "0.30.0-dev.7+x",
  "download_url": "https://example.invalid/Claudette_aarch64.app.tar.gz",
  "install_kind": "mac_app",
  "target_path": "{app}",
  "executable_path": "{app}/Contents/MacOS/claudette-app",
  "backup_path": "{backup}",
  "backup_error": null,
  "attempts": 0,
  "data_dir": "{data}",
  "created_at": "2026-12-21T00:00:00+00:00"
}}"#,
            app = app.display(),
            backup = backup.display(),
            data = data.display(),
        );
        std::fs::write(sentinel_path(&data), sentinel).unwrap();
        Self {
            _tmp: tmp,
            data,
            home,
            app,
            backup,
        }
    }

    fn check(&self, p: &BootProbation) -> Result<(), String> {
        validate_probation_for_helper(p, &self.data, &self.home)
    }
}

#[cfg(unix)]
#[test]
fn a_failed_first_launch_after_tauri_restores_tauris_backup() {
    for binary in ["claudette-app", "claudette-egui"] {
        let t = FromTauri::new(binary);
        let exe = t.app.join("Contents/MacOS").join(binary);
        assert_eq!(begin_attempt(&t.data, &exe), Attempt::Armed(1));
        assert!(matches!(
            handle_timeout(&t.data, &exe),
            TimeoutOutcome::SpawnHelper(_)
        ));
        let p = read(&t.data);
        t.check(&p).unwrap_or_else(|e| panic!("{binary}: {e}"));
        restore_backup(&p).unwrap();
        // What the helper then starts.
        assert_eq!(std::fs::read_to_string(&p.executable_path).unwrap(), "old");
    }
}

#[cfg(unix)]
#[test]
fn backups_anywhere_else_are_refused() {
    let t = FromTauri::new("claudette-app");
    let good = read(&t.data);
    t.check(&good).unwrap();
    let previous = t.home.join("updates/previous");
    let refused = |p: &BootProbation, why: &str| {
        let e = t.check(p).expect_err(why);
        assert!(e.contains("refusing backup"), "{why}: {e}");
    };
    // Another name, another version, the version folder, outside the root.
    for path in [
        "0.30.0-dev.7_x/Other.app",
        "0.29.0/Claudette.app",
        "0.30.0-dev.7_x",
        "../Claudette.app",
    ] {
        let mut p = good.clone();
        let backup = previous.join(path);
        std::fs::create_dir_all(&backup).unwrap();
        p.backup_path = Some(backup);
        refused(&p, path);
    }
    // A version that would climb out of its folder, or name none.
    for version in ["..", "."] {
        let mut p = good.clone();
        p.previous_version = version.into();
        p.backup_path = Some(previous.join(version).join("Claudette.app"));
        std::fs::create_dir_all(p.backup_path.as_ref().unwrap()).unwrap();
        refused(&p, version);
    }
    let mut p = good.clone();
    p.previous_version = String::new();
    p.backup_path = Some(previous.join("Claudette.app"));
    std::fs::create_dir_all(p.backup_path.as_ref().unwrap()).unwrap();
    refused(&p, "no version");
    // The right path, but a link to somewhere else.
    let elsewhere = t.home.join("elsewhere.app");
    std::fs::rename(&t.backup, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &t.backup).unwrap();
    refused(&good, "link");
    // An executable that climbs out of the target.
    let mut p = good.clone();
    p.backup_path = Some(t.data.join("backup"));
    std::fs::create_dir(t.data.join("backup")).unwrap();
    t.check(&p).unwrap();
    p.executable_path = t.app.join("../claudette-app");
    assert!(t.check(&p).is_err());
}

#[test]
fn attempt_recorded_then_healthy_clears_the_sentinel() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    write_probation(tmp.path(), &sample(tmp.path(), &exe, None)).unwrap();

    assert!(record_boot_stage(tmp.path(), &exe, BootStage::ProcessStarted, None).unwrap());
    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::Armed(1));
    let p = read(tmp.path());
    assert_eq!(p.attempts, 1);
    assert_eq!(
        p.latest_stage.map(|s| s.stage),
        Some(BootStage::WebviewCreated)
    );

    assert!(record_boot_stage(tmp.path(), &exe, BootStage::ReactMounted, None).unwrap());
    acknowledge_boot(tmp.path(), &exe).unwrap();
    assert!(!sentinel_path(tmp.path()).exists());
    // Acknowledging again (no sentinel) is fine.
    acknowledge_boot(tmp.path(), &exe).unwrap();
}

#[test]
fn second_attempt_clears_at_the_threshold() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    let mut p = sample(tmp.path(), &exe, None);
    p.attempts = MAX_PROBATION_ATTEMPTS - 1;
    write_probation(tmp.path(), &p).unwrap();
    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::Cleared);
    assert!(!sentinel_path(tmp.path()).exists());
}

#[test]
fn timeout_without_backup_fails_and_never_rearms() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    write_probation(tmp.path(), &sample(tmp.path(), &exe, None)).unwrap();
    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::Armed(1));
    record_boot_stage(
        tmp.path(),
        &exe,
        BootStage::InitialDataFailed,
        Some("database is locked".into()),
    )
    .unwrap();

    assert!(matches!(
        handle_timeout(tmp.path(), &exe),
        TimeoutOutcome::Exit
    ));
    let p = read(tmp.path());
    assert_eq!(p.status, ProbationStatus::RollbackFailed);
    assert!(p.probation_secs.is_some());
    // A rollback already ran: later launches don't re-arm or record.
    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::RollbackPending);
    assert!(!record_boot_stage(tmp.path(), &exe, BootStage::ReactMounted, None).unwrap());

    let (title, message) = take_pending_report(tmp.path()).unwrap();
    assert_eq!(title, "Claudette update rollback failed");
    assert!(message.contains("couldn't load your workspaces"));
    assert!(message.contains("database is locked"));
    assert!(message.contains("Rollback error: No previous install backup"));
    // One-shot.
    assert!(take_pending_report(tmp.path()).is_none());
}

#[test]
fn timeout_with_backup_hands_off_to_the_helper() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    let backup = tmp.path().join("backup.AppImage");
    std::fs::write(&backup, b"previous").unwrap();
    write_probation(tmp.path(), &sample(tmp.path(), &exe, Some(backup))).unwrap();
    assert!(matches!(
        handle_timeout(tmp.path(), &exe),
        TimeoutOutcome::SpawnHelper(_)
    ));
    assert_eq!(read(tmp.path()).status, ProbationStatus::RollbackInProgress);
    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::RollbackPending);
}

#[test]
fn stages_never_regress() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    write_probation(tmp.path(), &sample(tmp.path(), &exe, None)).unwrap();
    record_boot_stage(tmp.path(), &exe, BootStage::InitialDataLoading, None).unwrap();
    assert!(!record_boot_stage(tmp.path(), &exe, BootStage::ReactMounted, None).unwrap());
    assert_eq!(
        read(tmp.path()).latest_stage.map(|s| s.stage),
        Some(BootStage::InitialDataLoading)
    );
}

#[test]
fn no_sentinel_is_a_no_op() {
    let tmp = tempdir().unwrap();
    let exe = fake_exe(tmp.path());
    assert_eq!(begin_attempt(tmp.path(), &exe), Attempt::Idle);
    assert!(!record_boot_stage(tmp.path(), &exe, BootStage::ReactMounted, None).unwrap());
    assert!(take_pending_report(tmp.path()).is_none());
}

#[test]
fn restore_replaces_the_failed_install() {
    let tmp = tempdir().unwrap();
    let failed = tmp.path().join("failed");
    let backup = tmp.path().join("backup");
    std::fs::create_dir_all(&failed).unwrap();
    std::fs::write(failed.join("app"), "broken").unwrap();
    std::fs::create_dir_all(&backup).unwrap();
    std::fs::write(backup.join("app"), "restored").unwrap();
    let mut p = sample(tmp.path(), &failed.join("app"), Some(backup));
    p.target_path = failed.clone();
    restore_backup(&p).unwrap();
    assert_eq!(
        std::fs::read_to_string(failed.join("app")).unwrap(),
        "restored"
    );

    let none = sample(tmp.path(), &failed.join("app"), None);
    assert!(
        restore_backup(&none)
            .unwrap_err()
            .contains("No previous install backup")
    );
}

#[cfg(unix)]
#[test]
fn copy_preserves_symlinks_and_remove_does_not_follow() {
    use std::os::unix::fs::symlink;
    let tmp = tempdir().unwrap();
    let fw = tmp.path().join("Src.app/Contents/Frameworks/Foo.framework");
    std::fs::create_dir_all(fw.join("Versions/A")).unwrap();
    std::fs::write(fw.join("Versions/A/Foo"), b"binary").unwrap();
    symlink("A", fw.join("Versions/Current")).unwrap();
    symlink("Versions/Current/Foo", fw.join("Foo")).unwrap();

    let dst = tmp.path().join("Dst.app");
    copy_path(&tmp.path().join("Src.app"), &dst).unwrap();
    let link = dst.join("Contents/Frameworks/Foo.framework/Foo");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read(&link).unwrap(), b"binary");

    let dir_link = dst.join("Contents/Frameworks/Foo.framework/Versions/Current");
    remove_path(&dir_link).unwrap();
    assert!(
        dst.join("Contents/Frameworks/Foo.framework/Versions/A/Foo")
            .exists()
    );
}

#[test]
fn rollback_messages_follow_the_failure_stage() {
    let mut report = BootRollbackReport {
        failed_version: "0.31.0".into(),
        previous_version: "0.30.0".into(),
        download_url: "https://example.invalid/download".into(),
        restored: true,
        error: None,
        failure_stage: Some(BootStageRecord {
            stage: BootStage::InitialDataLoading,
            detail: None,
            recorded_at: "2026-12-20T00:00:00Z".into(),
        }),
        probation_secs: Some(20),
        log_tail: None,
    };
    let m = rollback_report_message(&report);
    assert!(m.contains("took longer than 20s to load your workspaces"));
    assert!(m.contains("Claudette restored 0.30.0"));

    report.failure_stage = None;
    report.restored = false;
    report.error = Some("backup path is missing".into());
    let m = rollback_report_message(&report);
    assert!(m.contains("couldn't display its interface"));
    assert!(m.contains("Download the previous release"));
    assert!(m.contains("Rollback error: backup path is missing"));
}

#[test]
fn helper_args_parse() {
    assert!(run_helper_from_args(&["claudette-egui".into()]).is_none());
    let bad = run_helper_from_args(&["x".into(), HELPER_FLAG.into()]).unwrap();
    assert!(bad.unwrap_err().contains("usage"));
}

#[test]
fn own_pid_reads_alive() {
    assert!(is_pid_alive(std::process::id()));
}
