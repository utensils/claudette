//! Sleep / wake for a workspace.
//!
//! A sleeping workspace keeps its worktree, branch and chat history, but
//! runs nothing in the background. This op owns only the persisted flag,
//! the sleep reason and the change notification. Each caller stops what its
//! own process runs for the workspace (agent processes, watchers,
//! terminals); the background loops (SCM polling, branch reconcile) read
//! the row and skip it on their own (see
//! [`super::run_wake::runs_background_work`]). Scheduled tasks still fire:
//! the fire wakes the workspace for the run only
//! ([`super::scheduled_wake`]).
//!
//! Waking for a scheduled run, and returning to sleep after it, live in
//! [`super::run_wake`].

use crate::db::Database;
use crate::model::SleepReason;

use super::{OpsError, OpsHooks, WorkspaceChangeKind};

/// Put an active workspace to sleep, recording why.
///
/// Returns `Ok(true)` when the flag changed and `Ok(false)` for a no-op
/// (already asleep; the first reason is kept). Fires
/// [`WorkspaceChangeKind::SleepChanged`] only on a real change. Sleeping a
/// workspace that is awake for a scheduled run clears its run-wake marker in
/// the same UPDATE.
///
/// Errors with [`OpsError::NotFound`] for an unknown id and
/// [`OpsError::Validation`] for an archived workspace.
pub fn sleep(
    db: &Database,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    reason: SleepReason,
) -> Result<bool, OpsError> {
    if db.sleep_workspace(workspace_id, reason)? {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::SleepChanged);
        return Ok(true);
    }
    // No row changed: tell a no-op apart from a bad request.
    let ws = db
        .list_workspaces()?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| OpsError::NotFound("Workspace not found".into()))?;
    if ws.status != crate::model::WorkspaceStatus::Active {
        return Err(OpsError::Validation(
            "Only active workspaces can sleep".into(),
        ));
    }
    Ok(false)
}

/// Wake a workspace. Returns `Ok(true)` when it was asleep.
///
/// Cheap and silent when the workspace is already awake (one UPDATE, no
/// events), so waking on every selection costs nothing. Waking an archived
/// or unknown workspace is a harmless no-op. Keeps `sleep_reason` and any
/// run-wake marker: opening a run-woken workspace does not cancel its
/// return to sleep.
pub fn wake(db: &Database, hooks: &dyn OpsHooks, workspace_id: &str) -> Result<bool, OpsError> {
    let changed = db.wake_workspace(workspace_id)?;
    if changed {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::SleepChanged);
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::db::test_support::{make_repo, make_workspace};
    use crate::model::WorkspaceStatus;

    #[derive(Default)]
    struct RecordingHooks {
        changes: Mutex<Vec<(String, WorkspaceChangeKind)>>,
    }

    impl OpsHooks for RecordingHooks {
        fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
            self.changes
                .lock()
                .unwrap()
                .push((workspace_id.to_string(), kind));
        }
    }

    fn db_with(ws_status: WorkspaceStatus) -> Database {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        let mut ws = make_workspace("w1", "r1", "work");
        ws.status = ws_status;
        db.insert_workspace(&ws).unwrap();
        db
    }

    #[test]
    fn sleep_and_wake_fire_one_event_per_real_change() {
        let db = db_with(WorkspaceStatus::Active);
        let hooks = RecordingHooks::default();

        assert!(sleep(&db, &hooks, "w1", SleepReason::User).unwrap());
        assert!(!sleep(&db, &hooks, "w1", SleepReason::User).unwrap());
        assert!(wake(&db, &hooks, "w1").unwrap());
        assert!(!wake(&db, &hooks, "w1").unwrap());

        let changes = hooks.changes.lock().unwrap();
        assert_eq!(
            *changes,
            vec![
                ("w1".to_string(), WorkspaceChangeKind::SleepChanged),
                ("w1".to_string(), WorkspaceChangeKind::SleepChanged),
            ]
        );
    }

    #[test]
    fn sleeping_rejects_unknown_and_archived_workspaces() {
        let db = db_with(WorkspaceStatus::Archived);
        let hooks = RecordingHooks::default();

        assert!(matches!(
            sleep(&db, &hooks, "missing", SleepReason::User),
            Err(OpsError::NotFound(_))
        ));
        assert!(matches!(
            sleep(&db, &hooks, "w1", SleepReason::User),
            Err(OpsError::Validation(_))
        ));
        // Waking is lenient: there is nothing to wake.
        assert!(!wake(&db, &hooks, "w1").unwrap());
        assert!(hooks.changes.lock().unwrap().is_empty());
    }

    fn reason_of(db: &Database) -> (bool, SleepReason, Option<String>) {
        let ws = db.list_workspaces().unwrap().remove(0);
        (ws.sleeping, ws.sleep_reason, ws.woken_for_run_at)
    }

    #[test]
    fn sleeping_with_auto_stores_auto_and_fires_once() {
        let db = db_with(WorkspaceStatus::Active);
        let hooks = RecordingHooks::default();

        assert!(sleep(&db, &hooks, "w1", SleepReason::Auto).unwrap());
        assert_eq!(reason_of(&db), (true, SleepReason::Auto, None));
        let stored: String = db
            .conn()
            .query_row(
                "SELECT sleep_reason FROM workspaces WHERE id = 'w1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, "auto");

        // Already asleep: a second sleep is a no-op, whatever its reason,
        // and keeps the first reason.
        assert!(!sleep(&db, &hooks, "w1", SleepReason::User).unwrap());
        assert_eq!(reason_of(&db), (true, SleepReason::Auto, None));

        // Waking keeps the reason; a later hand sleep replaces it.
        assert!(wake(&db, &hooks, "w1").unwrap());
        assert_eq!(reason_of(&db), (false, SleepReason::Auto, None));
        assert!(sleep(&db, &hooks, "w1", SleepReason::User).unwrap());
        assert_eq!(reason_of(&db), (true, SleepReason::User, None));

        assert_eq!(hooks.changes.lock().unwrap().len(), 3);
    }
}
