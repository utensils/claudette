//! Boot probation after an update.
//!
//! The on-disk contract is shared with installed Tauri versions, which use
//! the same data directory:
//!
//! - `<data_dir>/boot-probation.json`: the sentinel the installer writes
//!   before replacing the app (`status`, `failed_version`,
//!   `previous_version`, `install_kind`, `target_path`, `backup_path`,
//!   `attempts`, `latest_stage`, ...). `status` is `pending`,
//!   `rollback_in_progress` or `rollback_failed`.
//! - `<data_dir>/boot-rollback-report.json`: the one-shot report a rollback
//!   leaves for the next launch to show.
//! - `--boot-rollback-helper <sentinel> <parent-pid>`: the helper mode that
//!   restores the backup once the failed build has exited, then relaunches.
//!
//! Lifecycle: [`start_monitor`] at launch records `process_started`, counts
//! the attempt and arms a timer ([`MAX_PROBATION_ATTEMPTS`] bounds the
//! retries). The first painted frame records `react_mounted` (the UI is up),
//! and [`acknowledge_boot`] drops the sentinel once hydration succeeded. If
//! the timer fires first the backup is restored by the helper, or, without a
//! backup, a `rollback_failed` report is left.
//!
//! Unlike installed Tauri versions, this app only acts on a sentinel whose
//! install target contains the running executable ([`owns`]). A Tauri install
//! writes the sentinel for its own bundle, and a `claudette-egui` started
//! from elsewhere must neither clear it nor count its attempts.
//!
//! The backup is this app's own, inside the data directory, or the one
//! Tauri made before it updated to this app ([`is_tauri_backup`]).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use claudette::process::std_command;

const SENTINEL_FILE: &str = "boot-probation.json";
const REPORT_FILE: &str = "boot-rollback-report.json";
const DEFAULT_PROBATION_SECS: u64 = 20;
const MIN_PROBATION_SECS: u64 = 1;
const MAX_PROBATION_SECS: u64 = 120;
const LOG_TAIL_BYTES: u64 = 16 * 1024;
/// After this many launches on one sentinel without a rollback firing, the
/// build has booted past the timer at least once: treat it as healthy.
const MAX_PROBATION_ATTEMPTS: u32 = 2;
const HELPER_FLAG: &str = "--boot-rollback-helper";

static PROBATION_FILE_LOCK: Mutex<()> = Mutex::new(());
/// This boot was acknowledged (cancels the probation timer).
static ACKNOWLEDGED: AtomicBool = AtomicBool::new(false);

fn lock() -> std::sync::MutexGuard<'static, ()> {
    PROBATION_FILE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

fn probation_timeout() -> Duration {
    let raw = std::env::var("CLAUDETTE_BOOT_PROBATION_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_PROBATION_SECS);
    Duration::from_secs(raw.clamp(MIN_PROBATION_SECS, MAX_PROBATION_SECS))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    MacApp,
    LinuxAppImage,
    WindowsInstallDir,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProbationStatus {
    Pending,
    RollbackInProgress,
    RollbackFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BootStage {
    ProcessStarted,
    WebviewCreated,
    ReactMounted,
    InitialDataLoading,
    InitialDataFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct BootStageRecord {
    pub stage: BootStage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub recorded_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BootProbation {
    pub status: ProbationStatus,
    pub failed_version: String,
    pub previous_version: String,
    pub download_url: String,
    pub install_kind: InstallKind,
    pub target_path: PathBuf,
    pub executable_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub backup_error: Option<String>,
    pub attempts: u32,
    pub data_dir: PathBuf,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_stage: Option<BootStageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probation_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_tail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BootRollbackReport {
    pub failed_version: String,
    pub previous_version: String,
    pub download_url: String,
    pub restored: bool,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<BootStageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probation_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_tail: Option<String>,
}

pub fn sentinel_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SENTINEL_FILE)
}

pub fn report_path(data_dir: &Path) -> PathBuf {
    data_dir.join(REPORT_FILE)
}

fn current_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The sentinel describes the install this executable runs from.
/// Requires `exe` to live inside `target_path` (matching `install_kind`), so
/// a mismatched `target_path` cannot be redirected at an unrelated directory
/// even if `executable_path` matches.
pub fn owns(probation: &BootProbation, exe: &Path) -> bool {
    if exe.as_os_str().is_empty() || probation.target_path.as_os_str().is_empty() {
        return false;
    }
    let exe = canonical(exe);
    let target = canonical(&probation.target_path);
    match probation.install_kind {
        InstallKind::MacApp | InstallKind::WindowsInstallDir => exe.starts_with(&target),
        InstallKind::LinuxAppImage => {
            exe == target
                || (target != Path::new("/usr/bin/claudette-app")
                    && std::env::var_os("APPIMAGE")
                        .is_some_and(|a| canonical(Path::new(&a)) == target))
        }
        InstallKind::Unsupported => false,
    }
}

/// A sentinel this executable may act on.
fn read_owned(data_dir: &Path, exe: &Path) -> Option<BootProbation> {
    let probation = read_probation_path(&sentinel_path(data_dir)).ok()?;
    owns(&probation, exe).then_some(probation)
}

/// Record how far this boot got (`boot_stage`). `Ok(true)` when the
/// sentinel changed; stages never regress.
pub fn record_boot_stage(
    data_dir: &Path,
    exe: &Path,
    stage: BootStage,
    detail: Option<String>,
) -> Result<bool, String> {
    let _guard = lock();
    let Some(mut probation) = read_owned(data_dir, exe) else {
        return Ok(false);
    };
    if probation.status != ProbationStatus::Pending {
        return Ok(false);
    }
    if !apply_boot_stage(&mut probation, stage, detail) {
        return Ok(false);
    }
    write_probation(data_dir, &probation)?;
    Ok(true)
}

/// Whether [`acknowledge_boot`] has run in this process.
pub fn acknowledged() -> bool {
    ACKNOWLEDGED.load(Ordering::SeqCst)
}

/// This boot is healthy (`boot_ok`): cancel the timer first, then drop the
/// sentinel. A failed delete leaks a sentinel the attempt bound clears.
pub fn acknowledge_boot(data_dir: &Path, exe: &Path) -> Result<(), String> {
    ACKNOWLEDGED.store(true, Ordering::SeqCst);
    let _guard = lock();
    let Some(record) = read_owned(data_dir, exe) else {
        return Ok(());
    };
    if record.status == ProbationStatus::RollbackInProgress {
        return Ok(());
    }
    let path = sentinel_path(data_dir);
    match std::fs::remove_file(&path) {
        Ok(()) => {
            if record.status == ProbationStatus::Pending {
                crate::backend::updater::install::clean_previous(data_dir, &record);
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("clear boot probation {}: {e}", path.display())),
    }
}

/// What a launch found on disk.
#[derive(Debug, PartialEq, Eq)]
pub enum Attempt {
    /// No sentinel, or one for another install.
    Idle,
    /// A rollback already ran or is running: never re-arm.
    RollbackPending,
    /// The attempt bound was reached: the sentinel was dropped.
    Cleared,
    /// Probation armed for this attempt number.
    Armed(u32),
}

/// Count this launch against the sentinel (`start_monitor`'s bookkeeping).
pub fn begin_attempt(data_dir: &Path, exe: &Path) -> Attempt {
    let _guard = lock();
    let Some(mut probation) = read_owned(data_dir, exe) else {
        return Attempt::Idle;
    };
    if probation.status != ProbationStatus::Pending {
        return Attempt::RollbackPending;
    }
    apply_boot_stage(&mut probation, BootStage::WebviewCreated, None);
    probation.attempts = probation.attempts.saturating_add(1);
    if probation.attempts >= MAX_PROBATION_ATTEMPTS {
        tracing::info!(
            target: "claudette::updater",
            attempts = probation.attempts,
            failed_version = %probation.failed_version,
            "boot probation cleared after reaching attempt threshold without a rollback"
        );
        let _ = std::fs::remove_file(sentinel_path(data_dir));
        return Attempt::Cleared;
    }
    if let Err(e) = write_probation(data_dir, &probation) {
        tracing::warn!(target: "claudette::updater", error = %e, "failed to update boot probation attempt count");
    }
    Attempt::Armed(probation.attempts)
}

/// Launch: record `process_started`, count the attempt, and arm the timer.
pub fn start_monitor(data_dir: &Path) {
    // Clean up any leftover rollback helper binary copied on a previous Windows rollback.
    #[cfg(windows)]
    let _ = std::fs::remove_file(data_dir.join("boot-rollback-helper.exe"));
    let exe = current_exe();
    let _ = record_boot_stage(data_dir, &exe, BootStage::ProcessStarted, None);
    let Attempt::Armed(_) = begin_attempt(data_dir, &exe) else {
        return;
    };
    let data_dir = data_dir.to_path_buf();
    let timeout = probation_timeout();
    let spawned = std::thread::Builder::new()
        .name("boot-probation".into())
        .spawn(move || {
            let deadline = std::time::Instant::now() + timeout;
            while std::time::Instant::now() < deadline {
                if ACKNOWLEDGED.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if ACKNOWLEDGED.load(Ordering::SeqCst) {
                return;
            }
            match handle_timeout_if_unacknowledged(&data_dir, &exe) {
                TimeoutOutcome::Ignored => {}
                TimeoutOutcome::Exit => std::process::exit(1),
                TimeoutOutcome::SpawnHelper(probation) => {
                    if let Err(e) = spawn_rollback_helper(&sentinel_path(&data_dir)) {
                        tracing::error!(target: "claudette::updater", error = %e, "failed to spawn boot rollback helper");
                        let mut failed = *probation;
                        failed.status = ProbationStatus::RollbackFailed;
                        let _guard = lock();
                        let _ = write_probation(&data_dir, &failed);
                        let _ = write_report(
                            &data_dir,
                            &rollback_report_from_probation(&failed, false, Some(e)),
                        );
                    }
                    std::process::exit(1);
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(target: "claudette::updater", error = %e, "could not start the boot probation timer");
    }
}

#[derive(Debug)]
pub enum TimeoutOutcome {
    /// The sentinel went away or is not ours: keep running.
    Ignored,
    /// No backup: a `rollback_failed` report was written; exit.
    Exit,
    /// Restore through the helper, then exit.
    SpawnHelper(Box<BootProbation>),
}

/// Live monitor timeout path: re-checks `ACKNOWLEDGED` after acquiring the
/// lock so a concurrent `acknowledge_boot` cannot lose to a racing timeout.
fn handle_timeout_if_unacknowledged(data_dir: &Path, exe: &Path) -> TimeoutOutcome {
    let _guard = lock();
    if ACKNOWLEDGED.load(Ordering::SeqCst) {
        return TimeoutOutcome::Ignored;
    }
    handle_timeout_locked(data_dir, exe)
}

/// The probation window elapsed without an acknowledgement.
#[cfg(test)]
pub fn handle_timeout(data_dir: &Path, exe: &Path) -> TimeoutOutcome {
    let _guard = lock();
    handle_timeout_locked(data_dir, exe)
}

fn handle_timeout_locked(data_dir: &Path, exe: &Path) -> TimeoutOutcome {
    let Some(mut probation) = read_owned(data_dir, exe) else {
        return TimeoutOutcome::Ignored;
    };
    if probation.status != ProbationStatus::Pending {
        return TimeoutOutcome::Ignored;
    }
    probation.probation_secs = Some(probation_timeout().as_secs());
    if probation.log_tail.is_none() {
        probation.log_tail = collect_log_tail();
    }
    if probation.backup_path.is_none() {
        let error = probation.backup_error.clone().unwrap_or_else(|| {
            "No previous install backup is available for this update target.".to_string()
        });
        probation.status = ProbationStatus::RollbackFailed;
        let _ = write_probation(data_dir, &probation);
        let _ = write_report(
            data_dir,
            &rollback_report_from_probation(&probation, false, Some(error)),
        );
        TimeoutOutcome::Exit
    } else {
        probation.status = ProbationStatus::RollbackInProgress;
        if let Err(e) = write_probation(data_dir, &probation) {
            tracing::warn!(target: "claudette::updater", error = %e, "failed to mark boot rollback in progress");
        }
        TimeoutOutcome::SpawnHelper(Box::new(probation))
    }
}

/// `--boot-rollback-helper <sentinel> <parent-pid>`; `None` when this is not
/// a helper launch.
pub fn run_helper_from_args(args: &[String]) -> Option<Result<(), String>> {
    let idx = args.iter().position(|arg| arg == HELPER_FLAG)?;
    let sentinel = args.get(idx + 1).map(PathBuf::from);
    let parent_pid = args.get(idx + 2).and_then(|raw| raw.parse::<u32>().ok());
    Some(match (sentinel, parent_pid) {
        (Some(sentinel), Some(parent_pid)) => run_helper(&sentinel, parent_pid),
        _ => Err(format!("usage: {HELPER_FLAG} <sentinel-path> <parent-pid>")),
    })
}

fn run_helper(sentinel: &Path, parent_pid: u32) -> Result<(), String> {
    // Require the exact canonical sentinel path inside this app's data dir
    // (not an arbitrary file under `data_dir`).
    let expected_dir = std::fs::canonicalize(claudette::path::data_dir())
        .map_err(|e| format!("canonicalize data_dir: {e}"))?;
    let expected_sentinel = sentinel_path(&expected_dir);
    let canon_sentinel =
        std::fs::canonicalize(sentinel).map_err(|e| format!("canonicalize sentinel: {e}"))?;
    if canon_sentinel != expected_sentinel {
        return Err(format!(
            "refusing unexpected boot-rollback sentinel: {}",
            sentinel.display()
        ));
    }
    let probation = read_probation_path(&canon_sentinel)?;
    if probation.status != ProbationStatus::RollbackInProgress {
        return Err(format!(
            "refusing boot-rollback helper for non-active probation status: {:?}",
            probation.status
        ));
    }
    validate_probation_for_helper(
        &probation,
        &expected_dir,
        &claudette::path::claudette_home(),
    )?;
    if !wait_for_parent_exit(parent_pid, Duration::from_secs(20)) {
        return Err(format!(
            "parent process {parent_pid} did not exit within 20s"
        ));
    }
    // Swap the backup in, clear the sentinel, and write the rollback report
    // *before* relaunching so the restored app sees the report on frame 0 and
    // does not observe a stale `RollbackInProgress` sentinel.
    let report_dir = parent_dir(&canon_sentinel);
    match swap_backup_in(&probation) {
        Ok(displaced) => {
            let report = rollback_report_from_probation(&probation, true, None);
            let _ = std::fs::remove_file(&canon_sentinel);
            let _ = write_report(&report_dir, &report);
            if let Err(relaunch_err) = relaunch(&probation) {
                if let Some(ref old) = displaced {
                    let _ = remove_path(&probation.target_path);
                    if let Err(e) = std::fs::rename(old, &probation.target_path) {
                        tracing::error!(
                            target: "claudette::updater",
                            error = %e,
                            displaced = %old.display(),
                            "failed to restore displaced installation after relaunch failure"
                        );
                    }
                }
                let mut failed = probation.clone();
                failed.status = ProbationStatus::RollbackFailed;
                let _ = write_probation(&failed.data_dir.clone(), &failed);
                let failed_report =
                    rollback_report_from_probation(&probation, false, Some(relaunch_err));
                return write_report(&report_dir, &failed_report);
            }
            if let Some(old) = displaced {
                let _ = remove_path(&old);
            }
            crate::backend::updater::install::clean_previous(&expected_dir, &probation);
            Ok(())
        }
        Err(e) => {
            let mut failed = probation.clone();
            failed.status = ProbationStatus::RollbackFailed;
            let _ = write_probation(&failed.data_dir.clone(), &failed);
            let report = rollback_report_from_probation(&probation, false, Some(e));
            write_report(&report_dir, &report)
        }
    }
}

/// The backup Tauri's updater makes before it installs this app
/// (`updates_previous_dir`): the old install under its own name in
/// `<claudette_home>/updates/previous/<previous version>/`.
fn is_tauri_backup(probation: &BootProbation, canon_backup: &Path, home: &Path) -> bool {
    let version: String = probation
        .previous_version
        .chars()
        .map(|c| match c {
            '.' | '-' | '_' => c,
            c if c.is_ascii_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    let (Ok(root), Some(name)) = (
        std::fs::canonicalize(home.join("updates/previous")),
        probation.target_path.file_name(),
    ) else {
        return false;
    };
    // Not empty, `.` or `..`: those name no version folder.
    Path::new(&version).file_name().is_some() && canon_backup == root.join(version).join(name)
}

fn validate_probation_for_helper(
    probation: &BootProbation,
    expected_data_dir: &Path,
    claudette_home: &Path,
) -> Result<(), String> {
    validate_target_path(&probation.target_path)?;
    if probation.install_kind == InstallKind::Unsupported {
        return Err("unsupported install kind for boot rollback".into());
    }
    let backup = probation
        .backup_path
        .as_deref()
        .ok_or_else(|| "No previous install backup is available.".to_string())?;
    let canon_backup = std::fs::canonicalize(backup)
        .map_err(|e| format!("canonicalize backup {}: {e}", backup.display()))?;
    if !canon_backup.starts_with(expected_data_dir)
        && !is_tauri_backup(probation, &canon_backup, claudette_home)
    {
        return Err(format!(
            "refusing backup outside data dir: {}",
            backup.display()
        ));
    }
    let canon_target = canonical(&probation.target_path);
    // The failed install may not have the old binary's name, so resolve the
    // folder and keep the rest of the path.
    let canon_exe = match probation
        .executable_path
        .strip_prefix(&probation.target_path)
    {
        Ok(rest)
            if rest.file_name().is_some()
                && rest.components().all(|c| matches!(c, Component::Normal(_))) =>
        {
            canonical(&canon_target.join(rest))
        }
        _ => canonical(&probation.executable_path),
    };
    let exe_matches_target = match probation.install_kind {
        InstallKind::MacApp | InstallKind::WindowsInstallDir => {
            canon_exe.starts_with(&canon_target)
        }
        InstallKind::LinuxAppImage => canon_exe == canon_target,
        InstallKind::Unsupported => false,
    };
    if !exe_matches_target {
        return Err(format!(
            "executable {} does not belong to rollback target {}",
            probation.executable_path.display(),
            probation.target_path.display()
        ));
    }
    Ok(())
}

fn validate_target_path(target: &Path) -> Result<(), String> {
    if !target.is_absolute() || target.parent().is_none() || target.file_name().is_none() {
        return Err(format!(
            "invalid rollback target path: {}",
            target.display()
        ));
    }
    if matches!(
        target.to_str(),
        Some("/" | "/Applications" | "/System" | "/usr" | "/bin" | "/sbin" | "/etc" | "/var")
    ) || dirs::home_dir().is_some_and(|h| target == h)
    {
        return Err(format!(
            "refusing unsafe rollback target path: {}",
            target.display()
        ));
    }
    Ok(())
}

/// Restore the backup into `probation.target_path` while preserving the
#[cfg(any(test, target_os = "macos"))]
pub fn restore_backup(probation: &BootProbation) -> Result<(), String> {
    let displaced = swap_backup_in(probation)?;
    if let Some(old) = displaced {
        let _ = remove_path(&old);
    }
    Ok(())
}

fn swap_backup_in(probation: &BootProbation) -> Result<Option<PathBuf>, String> {
    validate_target_path(&probation.target_path)?;
    let backup = probation
        .backup_path
        .as_deref()
        .ok_or_else(|| "No previous install backup is available.".to_string())?;
    if !backup.exists() {
        return Err(format!("backup path is missing: {}", backup.display()));
    }
    // Stage the backup into a sibling path first, then swap via rename so
    // a copy failure (disk full, AV lock) never destroys the current install.
    let parent = probation
        .target_path
        .parent()
        .ok_or_else(|| "rollback target has no parent directory".to_string())?;
    let name = probation
        .target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("app");
    let pid = std::process::id();
    let staged = parent.join(format!(".{name}.rollback-new-{pid}"));
    let displaced = parent.join(format!(".{name}.rollback-old-{pid}"));
    let _ = remove_path(&staged);
    let _ = remove_path(&displaced);
    if let Err(e) = copy_path(backup, &staged) {
        let _ = remove_path(&staged);
        return Err(format!(
            "stage backup {}: {e}",
            probation.target_path.display()
        ));
    }
    let had_target = probation.target_path.exists();
    if had_target && let Err(e) = std::fs::rename(&probation.target_path, &displaced) {
        let _ = remove_path(&staged);
        return Err(format!(
            "displace failed install {}: {e}",
            probation.target_path.display()
        ));
    }
    if let Err(e) = std::fs::rename(&staged, &probation.target_path) {
        if had_target && let Err(restore_err) = std::fs::rename(&displaced, &probation.target_path)
        {
            tracing::error!(
                target: "claudette::updater",
                error = %restore_err,
                displaced = %displaced.display(),
                "failed to recover displaced install after swap error"
            );
        }
        let _ = remove_path(&staged);
        return Err(format!(
            "swap restored install {}: {e}",
            probation.target_path.display()
        ));
    }
    Ok(had_target.then_some(displaced))
}

fn relaunch(probation: &BootProbation) -> Result<(), String> {
    std_command(&probation.executable_path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("relaunch {}: {e}", probation.executable_path.display()))
}

fn spawn_rollback_helper(sentinel: &Path) -> Result<(), String> {
    let helper = helper_executable(sentinel)?;
    std_command(&helper)
        .arg(HELPER_FLAG)
        .arg(sentinel)
        .arg(std::process::id().to_string())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("spawn rollback helper {}: {e}", helper.display()))
}

/// Windows locks a running `.exe`: run a copy from the data dir instead.
#[cfg(windows)]
fn helper_executable(sentinel: &Path) -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let helper = parent_dir(sentinel).join("boot-rollback-helper.exe");
    std::fs::copy(&current, &helper)
        .map_err(|e| format!("copy rollback helper {}: {e}", helper.display()))?;
    Ok(helper)
}

/// Unix can replace a running executable, so the helper is this binary.
#[cfg(not(windows))]
fn helper_executable(_sentinel: &Path) -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("current_exe: {e}"))
}

fn wait_for_parent_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if !is_pid_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !is_pid_alive(pid)
}

#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    let Ok(p) = i32::try_from(pid) else {
        return false;
    };
    if p <= 0 {
        return false;
    }
    // SAFETY: signal 0 with strictly positive `p` only probes for existence.
    let r = unsafe { libc::kill(p as libc::pid_t, 0) };
    if r == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess returns a valid handle or null; a non-null handle
    // is always closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut code: u32 = 0;
    // SAFETY: valid process handle and a writable u32.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: non-null handle we own.
    unsafe {
        CloseHandle(handle);
    }
    ok != 0 && code as i32 == STILL_ACTIVE
}

#[cfg(not(any(unix, windows)))]
fn is_pid_alive(_pid: u32) -> bool {
    false
}

/// Recursive copy that recreates symlinks (`.app` framework links).
pub(crate) fn copy_path(from: &Path, to: &Path) -> std::io::Result<()> {
    let file_type = std::fs::symlink_metadata(from)?.file_type();
    if file_type.is_symlink() {
        copy_symlink(from, to)
    } else if file_type.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_path(&entry.path(), &to.join(entry.file_name()))?;
        }
        std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
    } else {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to)?;
        std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
    }
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> std::io::Result<()> {
    let target = std::fs::read_link(from)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    remove_path(to)?;
    std::os::unix::fs::symlink(target, to)
}

#[cfg(windows)]
fn copy_symlink(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let target = std::fs::read_link(from)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    remove_path(to)?;
    if from.metadata().map(|m| m.is_dir()).unwrap_or(false) {
        symlink_dir(target, to)
    } else {
        symlink_file(target, to)
    }
}

/// Remove a file, directory or symlink without following the link.
fn remove_path(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            // On Windows, directory symlinks require `remove_dir` rather than `remove_file`.
            match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                #[cfg(windows)]
                Err(_) => std::fs::remove_dir(path),
                #[cfg(not(windows))]
                Err(e) => Err(e),
            }
        }
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn rollback_report_from_probation(
    probation: &BootProbation,
    restored: bool,
    error: Option<String>,
) -> BootRollbackReport {
    BootRollbackReport {
        failed_version: probation.failed_version.clone(),
        previous_version: probation.previous_version.clone(),
        download_url: probation.download_url.clone(),
        restored,
        error,
        failure_stage: probation.latest_stage.clone(),
        probation_secs: probation.probation_secs,
        log_tail: probation.log_tail.clone(),
    }
}

/// The report a rollback left (`show_pending_report`), consumed: `(title,
/// message)`.
pub fn take_pending_report(data_dir: &Path) -> Option<(String, String)> {
    let path = report_path(data_dir);
    let report = read_report_path(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let title = if report.restored {
        "Claudette update rolled back"
    } else {
        "Claudette update rollback failed"
    };
    Some((title.to_string(), rollback_report_message(&report)))
}

fn rollback_report_message(report: &BootRollbackReport) -> String {
    let reason = rollback_failure_reason(report);
    let action = if report.restored {
        format!("Claudette restored {}.", report.previous_version)
    } else {
        format!(
            "Claudette could not restore {}. Download the previous release from {}.",
            report.previous_version, report.download_url
        )
    };
    let mut message = format!(
        "{reason} {action}\n\nPlease report this at https://github.com/utensils/claudette/issues."
    );
    if !report.restored {
        let error = report.error.as_deref().unwrap_or("Unknown rollback error");
        message.push_str(&format!("\n\nRollback error: {error}"));
    }
    message
}

fn rollback_failure_reason(report: &BootRollbackReport) -> String {
    let secs = report.probation_secs.unwrap_or(DEFAULT_PROBATION_SECS);
    let v = &report.failed_version;
    let detail = report
        .failure_stage
        .as_ref()
        .and_then(|stage| stage.detail.as_deref())
        .filter(|value| !value.is_empty());
    match report.failure_stage.as_ref().map(|stage| &stage.stage) {
        None | Some(BootStage::ProcessStarted) | Some(BootStage::WebviewCreated) => {
            format!("Claudette {v} couldn't display its interface within {secs}s after the update.")
        }
        Some(BootStage::ReactMounted) => format!(
            "Claudette {v} displayed its interface but didn't finish startup within {secs}s."
        ),
        Some(BootStage::InitialDataLoading) => format!(
            "Claudette {v} took longer than {secs}s to load your workspaces after the update."
        ),
        Some(BootStage::InitialDataFailed) => match detail {
            Some(detail) => {
                format!("Claudette {v} couldn't load your workspaces after the update: {detail}.")
            }
            None => format!("Claudette {v} couldn't load your workspaces after the update."),
        },
    }
}

fn clean_stage_detail(detail: String) -> Option<String> {
    let trimmed = detail.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(500).collect())
}

fn apply_boot_stage(
    probation: &mut BootProbation,
    stage: BootStage,
    detail: Option<String>,
) -> bool {
    let advance = probation
        .latest_stage
        .as_ref()
        .is_none_or(|current| stage_rank(&stage) >= stage_rank(&current.stage));
    if !advance {
        return false;
    }
    probation.latest_stage = Some(BootStageRecord {
        stage,
        detail: detail.and_then(clean_stage_detail),
        recorded_at: chrono::Utc::now().to_rfc3339(),
    });
    true
}

fn stage_rank(stage: &BootStage) -> u8 {
    match stage {
        BootStage::ProcessStarted => 0,
        BootStage::WebviewCreated => 1,
        BootStage::ReactMounted => 2,
        BootStage::InitialDataLoading => 3,
        BootStage::InitialDataFailed => 4,
    }
}

/// The newest `claudette.*.log` tail, when the core file logger is running.
fn collect_log_tail() -> Option<String> {
    let dir = claudette::logging::log_dir()?;
    let latest = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !name.starts_with("claudette.") || !name.ends_with(".log") {
                return None;
            }
            Some((entry.metadata().ok()?.modified().ok()?, path))
        })
        .max_by_key(|(modified, _)| *modified)?
        .1;
    let mut file = std::fs::File::open(latest).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL_BYTES)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_probation_path(path: &Path) -> Result<BootProbation, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("read boot probation {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("parse boot probation {}: {e}", path.display()))
}

fn write_probation(data_dir: &Path, probation: &BootProbation) -> Result<(), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("create data dir {}: {e}", data_dir.display()))?;
    write_json_atomically(&sentinel_path(data_dir), probation)
}

fn read_report_path(path: &Path) -> Result<BootRollbackReport, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("read boot rollback report {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("parse boot rollback report {}: {e}", path.display()))
}

fn write_report(data_dir: &Path, report: &BootRollbackReport) -> Result<(), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("create data dir {}: {e}", data_dir.display()))?;
    write_json_atomically(&report_path(data_dir), report)
}

fn parent_dir(sentinel: &Path) -> PathBuf {
    sentinel
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn write_json_atomically<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(value).map_err(|e| format!("serialize json: {e}"))?;
    claudette_server::fs_atomic::write_atomic(path, &body)
        .map_err(|e| format!("write {}: {e}", path.display()))
}

#[cfg(test)]
#[path = "boot_probation_tests.rs"]
mod tests;
