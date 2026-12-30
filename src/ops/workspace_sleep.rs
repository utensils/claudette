//! Sleep / wake for a workspace.
//!
//! A sleeping workspace keeps its worktree, branch and chat history, but
//! runs nothing in the background. This op owns only the persisted flag and
//! the change notification. Each caller stops what its own process runs for
//! the workspace (agent processes, watchers, terminals); the background
//! loops (SCM polling, branch reconcile, scheduled tasks) read the flag and
//! skip sleeping rows on their own.

use crate::db::Database;

use super::{OpsError, OpsHooks, WorkspaceChangeKind};

/// Set or clear the sleep flag on an active workspace.
///
/// Returns `Ok(true)` when the flag changed and `Ok(false)` for a no-op
/// (already in the requested state). Fires
/// [`WorkspaceChangeKind::SleepChanged`] only on a real change, so waking
/// on every selection costs one cheap UPDATE and no events.
///
/// Errors with [`OpsError::NotFound`] for an unknown id and
/// [`OpsError::Validation`] when asked to sleep an archived workspace.
pub fn set_sleeping(
    db: &Database,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    sleeping: bool,
) -> Result<bool, OpsError> {
    let changed = db.set_workspace_sleeping(workspace_id, sleeping)?;
    if changed {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::SleepChanged);
        return Ok(true);
    }
    // No row changed: tell a no-op apart from a bad request, but only on
    // the sleep side. Waking an archived or awake workspace is harmless.
    if sleeping {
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
    }
    Ok(false)
}

/// Whether a send has to wake the workspace first. An error when it may not
/// (`never_wakes`) and the workspace is `sleeping`: nothing was sent.
pub fn send_wakes(sleeping: bool, never_wakes: bool) -> Result<bool, String> {
    match sleeping && never_wakes {
        true => Err("The workspace is asleep, and a bot does not wake it.".into()),
        false => Ok(sleeping),
    }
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

        assert!(set_sleeping(&db, &hooks, "w1", true).unwrap());
        assert!(!set_sleeping(&db, &hooks, "w1", true).unwrap());
        assert!(set_sleeping(&db, &hooks, "w1", false).unwrap());
        assert!(!set_sleeping(&db, &hooks, "w1", false).unwrap());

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
            set_sleeping(&db, &hooks, "missing", true),
            Err(OpsError::NotFound(_))
        ));
        assert!(matches!(
            set_sleeping(&db, &hooks, "w1", true),
            Err(OpsError::Validation(_))
        ));
        // Waking is lenient: there is nothing to wake.
        assert!(!set_sleeping(&db, &hooks, "w1", false).unwrap());
        assert!(hooks.changes.lock().unwrap().is_empty());
    }
}
