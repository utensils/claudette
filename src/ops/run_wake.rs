//! Waking a sleeping workspace for a scheduled run, and the one check the
//! background loops use to decide whether a workspace gets background work.
//!
//! A run wake starts only the agent for the run. PR / CI polling and branch
//! reconcile stay off until the user opens the workspace, and the workspace
//! returns to sleep (with the reason it had) once the run is done.
//!
//! State, and where it lives:
//! - `workspaces.woken_for_run_at` (DB): set by [`wake_for_run`], cleared by
//!   [`end_run_wake`], [`return_to_sleep`], any sleep, and archive/restore.
//!   It carries the intent to return to sleep across the user opening the
//!   workspace and across an app restart. `workspaces.sleep_reason` is left
//!   untouched by the wake, so it is the reason to return with.
//! - [`RunWakeOpens`] (memory): which run wakes the user has opened since
//!   they began. Kept in memory on purpose: after a restart nothing has been
//!   opened yet, so a run-woken workspace stays quiet until it is opened.
//!
//! Invariants, each pinned by a test below:
//! - I1: a run-woken workspace the user hasn't opened since the wake gets no
//!   background work ([`runs_background_work`] is false).
//! - I2: once the user opens it ([`note_user_opened`]), it gets background
//!   work as any awake workspace does.
//! - I3: the marker and the reason survive the user opening it and a
//!   restart, until [`return_to_sleep`] or [`end_run_wake`].

use std::collections::HashMap;
use std::sync::Mutex;

use crate::db::Database;
use crate::model::{Workspace, WorkspaceStatus};

use super::{OpsError, OpsHooks, WorkspaceChangeKind};

/// Which run wakes the user has opened, keyed by workspace id, holding the
/// `woken_for_run_at` value of the wake they opened. Keying on the marker
/// means a later run wake of the same workspace starts unopened again, with
/// no cleanup needed. One per process (the GUI keeps it in `AppState`).
#[derive(Debug, Default)]
pub struct RunWakeOpens {
    opened: Mutex<HashMap<String, String>>,
}

impl RunWakeOpens {
    /// Whether the user has opened `workspace_id` during the run wake that
    /// set `marker`.
    pub fn opened_during(&self, workspace_id: &str, marker: &str) -> bool {
        self.lock()
            .get(workspace_id)
            .is_some_and(|opened| opened == marker)
    }

    /// Record an open of the run wake `marker`. Returns `true` when it was
    /// not recorded yet.
    fn record(&self, workspace_id: &str, marker: &str) -> bool {
        let mut opened = self.lock();
        if opened.get(workspace_id).is_some_and(|m| m == marker) {
            return false;
        }
        opened.insert(workspace_id.to_string(), marker.to_string());
        true
    }

    fn forget(&self, workspace_id: &str) {
        self.lock().remove(workspace_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        // The map holds plain strings; a panic mid-insert can't leave it
        // inconsistent, so recover from poisoning rather than propagate it.
        self.opened.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Whether the background loops (PR / CI polling, branch reconcile) should
/// do work for this workspace: it is active and awake, and not awake only
/// for a scheduled run that the user hasn't opened since.
pub fn runs_background_work(ws: &Workspace, opens: &RunWakeOpens) -> bool {
    ws.status == WorkspaceStatus::Active
        && !ws.sleeping
        && ws
            .woken_for_run_at
            .as_deref()
            .is_none_or(|marker| opens.opened_during(&ws.id, marker))
}

/// Wake a sleeping workspace for a scheduled run (A's entry point).
///
/// Clears the sleep flag and sets `woken_for_run_at` to now in one UPDATE,
/// keeping `sleep_reason`. Does nothing to an awake, archived or unknown
/// workspace (`Ok(false)`): only a sleeping one can be run-woken. Fires one
/// [`WorkspaceChangeKind::SleepChanged`] when it wakes.
pub fn wake_for_run(
    db: &Database,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
) -> Result<bool, OpsError> {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    let woke = db.wake_workspace_for_run(workspace_id, &now)?;
    if woke {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::SleepChanged);
    }
    Ok(woke)
}

/// End a run wake without sleeping: the workspace stays awake for good.
/// Called when the user sends a message of their own, and by the auto-sleep
/// sweep once the run is done when the workspace should not go back to
/// sleep (auto-sleep on, "go back to sleep after a run" off; see
/// [`super::auto_sleep::SweepAction::EndRunWake`]). Returns `true` when a
/// marker was cleared.
///
/// Fires one [`WorkspaceChangeKind::SleepChanged`] when it clears a marker
/// (none for a no-op): the UI reads `woken_for_run_at` (a run-woken
/// workspace keeps its terminals closed until opened), so its row must not
/// keep a stale marker. The background loops pick the change up on their
/// next tick.
pub fn end_run_wake(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    workspace_id: &str,
) -> Result<bool, OpsError> {
    let cleared = db.clear_workspace_run_wake(workspace_id)?;
    opens.forget(workspace_id);
    if cleared {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::SleepChanged);
    }
    Ok(cleared)
}

/// Put a run-woken workspace back to sleep with the reason it had before
/// the run (C's entry point). Returns `true` when it went to sleep, with one
/// [`WorkspaceChangeKind::SleepChanged`]; `false` (no event) when it isn't
/// awake for a run.
///
/// Only the persisted state: like a hand sleep, the caller stops what its
/// own process runs for the workspace (the GUI's `sleep_workspace_inner`
/// teardown).
pub fn return_to_sleep(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    workspace_id: &str,
) -> Result<bool, OpsError> {
    let slept = db.return_workspace_to_sleep(workspace_id)?;
    opens.forget(workspace_id);
    if slept {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::SleepChanged);
    }
    Ok(slept)
}

/// The user opened (selected) a workspace. If it is awake for a run, record
/// that, so background work resumes for it (I2). Returns `true` when this
/// open turned background work back on, so the caller can poll it now.
/// Leaves the marker in place: the workspace still returns to sleep (I3).
pub fn note_user_opened(
    db: &Database,
    opens: &RunWakeOpens,
    workspace_id: &str,
) -> Result<bool, OpsError> {
    Ok(match db.workspace_woken_for_run_at(workspace_id)? {
        Some(marker) => opens.record(workspace_id, &marker),
        None => false,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::db::test_support::{make_repo, make_workspace};
    use crate::model::SleepReason;
    use crate::ops::workspace_sleep;

    #[derive(Default)]
    struct CountingHooks {
        changes: Mutex<Vec<WorkspaceChangeKind>>,
    }

    impl OpsHooks for CountingHooks {
        fn workspace_changed(&self, _workspace_id: &str, kind: WorkspaceChangeKind) {
            self.changes.lock().unwrap().push(kind);
        }
    }

    impl CountingHooks {
        fn count(&self) -> usize {
            self.changes.lock().unwrap().len()
        }
    }

    fn seed(db: &Database) {
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "work"))
            .unwrap();
    }

    fn row(db: &Database) -> Workspace {
        db.list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == "w1")
            .unwrap()
    }

    /// A workspace slept with `reason`, then woken for a run.
    fn run_woken(reason: SleepReason) -> (Database, CountingHooks) {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let hooks = CountingHooks::default();
        workspace_sleep::sleep(&db, &hooks, "w1", reason).unwrap();
        assert!(wake_for_run(&db, &hooks, "w1").unwrap());
        (db, hooks)
    }

    #[test]
    fn plain_awake_and_sleeping_rows_keep_todays_gate() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let opens = RunWakeOpens::default();
        assert!(runs_background_work(&row(&db), &opens));
        db.set_workspace_sleeping("w1", true).unwrap();
        assert!(!runs_background_work(&row(&db), &opens));
        let mut archived = row(&db);
        archived.sleeping = false;
        archived.status = WorkspaceStatus::Archived;
        assert!(!runs_background_work(&archived, &opens));
    }

    /// I1: awake for a run and not opened since: no background work.
    #[test]
    fn i1_run_woken_workspace_gets_no_background_work_until_opened() {
        let (db, _hooks) = run_woken(SleepReason::User);
        let opens = RunWakeOpens::default();
        let ws = row(&db);
        assert!(!ws.sleeping);
        assert!(ws.woken_for_run_at.is_some());
        assert!(!runs_background_work(&ws, &opens));
    }

    /// I2: opening it turns background work back on, once.
    #[test]
    fn i2_opening_a_run_woken_workspace_resumes_background_work() {
        let (db, hooks) = run_woken(SleepReason::User);
        let opens = RunWakeOpens::default();

        assert!(note_user_opened(&db, &opens, "w1").unwrap());
        assert!(runs_background_work(&row(&db), &opens));
        // A second selection is not a new resume.
        assert!(!note_user_opened(&db, &opens, "w1").unwrap());
        // Opening an ordinary awake workspace records nothing.
        db.insert_workspace(&make_workspace("w2", "r1", "other"))
            .unwrap();
        assert!(!note_user_opened(&db, &opens, "w2").unwrap());
        // Opening is not a sleep change.
        assert_eq!(hooks.count(), 2);
    }

    /// An open belongs to one run wake: the next run wake of the same
    /// workspace starts unopened again.
    #[test]
    fn i1_holds_again_for_the_next_run_wake() {
        let (db, hooks) = run_woken(SleepReason::User);
        let opens = RunWakeOpens::default();
        note_user_opened(&db, &opens, "w1").unwrap();
        assert!(return_to_sleep(&db, &hooks, &opens, "w1").unwrap());

        assert!(wake_for_run(&db, &hooks, "w1").unwrap());
        assert!(!runs_background_work(&row(&db), &opens));

        // Even without `return_to_sleep` forgetting the open (a hand sleep
        // in between), the new marker doesn't match the old open.
        note_user_opened(&db, &opens, "w1").unwrap();
        workspace_sleep::sleep(&db, &hooks, "w1", SleepReason::User).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(wake_for_run(&db, &hooks, "w1").unwrap());
        assert!(!runs_background_work(&row(&db), &opens));
    }

    /// I3: the marker and the reason survive the user opening the workspace
    /// and an app restart, and return-to-sleep uses the original reason.
    #[test]
    fn i3_return_intent_and_reason_survive_open_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        {
            let db = Database::open(&path).unwrap();
            seed(&db);
            let hooks = CountingHooks::default();
            workspace_sleep::sleep(&db, &hooks, "w1", SleepReason::Auto).unwrap();
            assert!(wake_for_run(&db, &hooks, "w1").unwrap());
            let opens = RunWakeOpens::default();
            note_user_opened(&db, &opens, "w1").unwrap();
            // The UI's wake on selection is a no-op on an awake row and
            // must not clear the marker.
            assert!(!workspace_sleep::wake(&db, &hooks, "w1").unwrap());
            assert!(row(&db).woken_for_run_at.is_some());
        }

        // Restart: fresh connection, fresh in-memory state.
        let db = Database::open(&path).unwrap();
        let opens = RunWakeOpens::default();
        let ws = row(&db);
        assert!(ws.woken_for_run_at.is_some());
        assert_eq!(ws.sleep_reason, SleepReason::Auto);
        // Not opened since the restart: quiet again (I1).
        assert!(!runs_background_work(&ws, &opens));

        let hooks = CountingHooks::default();
        assert!(return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        let ws = row(&db);
        assert!(ws.sleeping);
        assert_eq!(ws.sleep_reason, SleepReason::Auto);
        assert_eq!(ws.woken_for_run_at, None);
        assert_eq!(hooks.count(), 1);
    }

    /// The user's own send ends the run wake: awake for good, background
    /// work on, nothing left to return to sleep. One event for the cleared
    /// marker (the UI reads it), none for a no-op.
    #[test]
    fn end_run_wake_keeps_the_workspace_awake() {
        let (db, hooks) = run_woken(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        assert!(end_run_wake(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(hooks.count(), 3, "sleep + run wake + end of run wake");
        assert!(!end_run_wake(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(hooks.count(), 3, "a no-op fires nothing");
        let ws = row(&db);
        assert!(!ws.sleeping && ws.woken_for_run_at.is_none());
        assert!(runs_background_work(&ws, &opens));
        assert!(!return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(hooks.count(), 3);
    }

    /// One `SleepChanged` per real change across the run-wake ops; no-ops
    /// fire nothing.
    #[test]
    fn run_wake_ops_fire_one_event_per_real_change() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let hooks = CountingHooks::default();
        let opens = RunWakeOpens::default();

        // Awake workspace: a run wake does nothing.
        assert!(!wake_for_run(&db, &hooks, "w1").unwrap());
        assert!(row(&db).woken_for_run_at.is_none());
        assert!(!return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(hooks.count(), 0);

        workspace_sleep::sleep(&db, &hooks, "w1", SleepReason::User).unwrap();
        assert!(wake_for_run(&db, &hooks, "w1").unwrap());
        assert!(!wake_for_run(&db, &hooks, "w1").unwrap());
        assert!(return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        assert!(!return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(hooks.count(), 3);
    }

    /// A hand sleep or an archive while run-woken drops the marker, so it
    /// can't outlive the run wake.
    #[test]
    fn sleep_and_archive_clear_the_marker() {
        let (db, hooks) = run_woken(SleepReason::Auto);
        workspace_sleep::sleep(&db, &hooks, "w1", SleepReason::User).unwrap();
        let ws = row(&db);
        assert_eq!(
            (ws.sleeping, ws.sleep_reason, ws.woken_for_run_at),
            (true, SleepReason::User, None)
        );

        wake_for_run(&db, &hooks, "w1").unwrap();
        db.update_workspace_status("w1", &WorkspaceStatus::Archived, None)
            .unwrap();
        let ws = row(&db);
        assert_eq!(
            (ws.sleeping, ws.sleep_reason, ws.woken_for_run_at),
            (false, SleepReason::User, None)
        );
    }
}
