//! One-time launch housekeeping: stamp
//! `install_date`, resolve `Workflow` activities a previous run left
//! in flight, mark child runs whose launcher is gone `lost`, and sweep the
//! worktree trash.
//!
//! Every step but the stamp assumes nothing else is running against this
//! database, so they run only when this instance owns background automation
//! (`os::background`: the data-dir lock is ours, no older-release peer was running,
//! and `--no-background` is off). While running, egui also drops a
//! `${TMPDIR}/claudette-dev/egui-<pid>.json` peer record so an older release
//! started afterwards detects this app via `live_peer_instances` and skips its
//! orphaned-workflow sweep.

use std::path::Path;

use claudette::db::Database;

/// What [`run_blocking`] did (tests, logs).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub install_date_stamped: bool,
    pub workflow_activities_resolved: usize,
    pub child_runs_lost: usize,
}

/// Stamp `install_date` on the first-ever launch. `Ok(true)` when written.
pub fn stamp_install_date(db: &Database) -> rusqlite::Result<bool> {
    if db.get_app_setting("install_date")?.is_some() {
        return Ok(false);
    }
    db.set_app_setting("install_date", &chrono::Utc::now().to_rfc3339())?;
    Ok(true)
}

/// Mark open child runs whose launcher is gone `lost` (`session`: one chat
/// only). Runs this process launched and that are still alive are kept.
pub fn reconcile_child_runs(
    db: &Database,
    db_path: &Path,
    session: Option<&str>,
) -> rusqlite::Result<Vec<claudette::model::ChildRun>> {
    use claudette::child_run;
    if session.is_none() {
        child_run::logs::sweep_orphan_logs_best_effort(db, &child_run::log_dir_for_db(db_path));
    }
    child_run::reconcile_lost(
        db,
        crate::os::ipc_child_runs::registry().instance_id(),
        session,
        child_run::liveness::pid_is_alive,
    )
}

/// The database half of launch housekeeping. `exclusive`: this instance
/// owns background automation.
pub fn run_blocking(db_path: &Path, exclusive: bool) -> Report {
    let mut report = Report::default();
    let db = match Database::open(db_path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(target: "claudette::egui", error = %e, "startup: cannot open db");
            return report;
        }
    };
    match stamp_install_date(&db) {
        Ok(b) => report.install_date_stamped = b,
        Err(e) => tracing::warn!(target: "claudette::egui", error = %e, "install_date stamp"),
    }
    if !exclusive {
        tracing::info!(
            target: "claudette::egui",
            "startup sweeps skipped: background automation is off for this instance"
        );
        return report;
    }
    match db.resolve_orphaned_workflow_activities() {
        Ok(n) => report.workflow_activities_resolved = n,
        Err(e) => tracing::warn!(target: "claudette::chat", error = %e,
            "failed to resolve orphaned workflow activities"),
    }
    match reconcile_child_runs(&db, db_path, None) {
        Ok(rows) => report.child_runs_lost = rows.len(),
        Err(e) => tracing::warn!(target: "claudette::egui", error = %e,
            "failed to reconcile child runs at startup"),
    }
    if report.workflow_activities_resolved + report.child_runs_lost > 0 {
        tracing::info!(target: "claudette::egui", ?report, "startup housekeeping");
    }
    report
}

/// Run launch housekeeping on the backend runtime.
pub fn spawn(handle: &tokio::runtime::Handle, db_path: std::path::PathBuf) {
    let exclusive = crate::os::background::enabled();
    handle.spawn(async move {
        let path = db_path.clone();
        let _ = tokio::task::spawn_blocking(move || run_blocking(&path, exclusive)).await;
        if exclusive {
            tokio::spawn(super::maintenance::run(
                db_path.clone(),
                claudette::path::documents_dir(),
                crate::os::boot_probation::acknowledged,
            ));
            let base = tokio::task::spawn_blocking(move || {
                Database::open(&db_path)
                    .map(|db| super::data::worktree_base(&db))
                    .ok()
            })
            .await
            .ok()
            .flatten();
            if let Some(base) = base {
                claudette::git::sweep_worktree_trash(base).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        Database::open(&path).unwrap();
        (dir, path)
    }

    #[test]
    fn install_date_is_stamped_once() {
        let (_d, path) = db();
        let db = Database::open(&path).unwrap();
        assert!(stamp_install_date(&db).unwrap());
        let first = db.get_app_setting("install_date").unwrap().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(&first).is_ok());
        assert!(!stamp_install_date(&db).unwrap());
        assert_eq!(db.get_app_setting("install_date").unwrap().unwrap(), first);
    }

    #[test]
    fn non_exclusive_instance_only_stamps() {
        let (_d, path) = db();
        let r = run_blocking(&path, false);
        assert!(r.install_date_stamped);
        assert_eq!(r.workflow_activities_resolved, 0);
        assert_eq!(r.child_runs_lost, 0);
        // Second launch: nothing left to stamp.
        assert_eq!(run_blocking(&path, true), Report::default());
    }

    #[test]
    fn unopenable_db_reports_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // A directory is not a database file.
        let r = run_blocking(dir.path(), true);
        assert_eq!(r, Report::default());
    }
}
