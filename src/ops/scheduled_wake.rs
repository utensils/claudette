//! Scheduled runs wake a sleeping workspace, agent only.
//!
//! A scheduled fire (or Run now) that lands in a sleeping workspace wakes it
//! for the run ([`super::run_wake::wake_for_run`]): the agent runs, but
//! nothing else starts. No env-provider watcher registers for the turn and
//! no SCM poll is forced; PR / CI polling and branch reconcile skip the
//! workspace on their own ([`super::run_wake::runs_background_work`]).
//! Shells and file watchers are started only by the frontend for the
//! workspace on screen, so a run wake of a workspace the user isn't looking
//! at starts none.
//!
//! Every other send into a sleeping workspace wakes it fully, as before.
//! The user's own send into a run-woken workspace ends the run wake: it
//! stays awake and does not return to sleep.
//!
//! When auto-sleep is on, a workspace the idle sweep put to sleep is woken
//! for its run a few minutes early ([`wake_early`]). There is no cheap agent
//! prewarm to start, so the early wake only clears the flag; the agent
//! starts at the fire.

use chrono::{DateTime, Duration, Utc};

use crate::db::Database;
use crate::model::Workspace;
use crate::sleep_settings::SleepSettings;

use super::run_wake::{self, RunWakeOpens};
use super::{OpsError, OpsHooks, workspace_sleep};

/// Who a send into a workspace comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SendOrigin {
    /// Fired by a scheduled task (a scheduled fire or Run now).
    pub scheduled: bool,
    /// The user's own send (GUI, their terminal, a paired device), not one
    /// the app or an agent makes (scheduler, Monitor, factory).
    pub by_owner: bool,
}

/// What a send does to its workspace's sleep state before the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendWakeTransition {
    /// Nothing to change.
    None,
    /// Asleep, and not a scheduled send: wake fully.
    Full,
    /// Asleep, and a scheduled send: wake for the run only.
    ForRun,
    /// Awake for a run, and the user sent a message: stay awake for good.
    EndRunWake,
}

/// Decide the transition for a send into `ws` (the row as read before the
/// send).
pub fn send_wake_transition(ws: &Workspace, origin: SendOrigin) -> SendWakeTransition {
    if ws.sleeping {
        if origin.scheduled {
            SendWakeTransition::ForRun
        } else {
            SendWakeTransition::Full
        }
    } else if ws.woken_for_run_at.is_some() && origin.by_owner && !origin.scheduled {
        SendWakeTransition::EndRunWake
    } else {
        SendWakeTransition::None
    }
}

/// What the caller does for the send after the transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SendWake {
    /// Do the turn's per-workspace background work (register the
    /// env-provider watcher). False while the workspace is awake only for a
    /// run the user hasn't opened.
    pub background_work: bool,
    /// Poll SCM on the next tick instead of waiting out the interval.
    pub force_scm_poll: bool,
    /// Wake the scheduler loop so it re-reads its deadlines.
    pub notify_scheduler: bool,
}

/// The result of [`run_wake`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunWoken {
    /// The workspace was asleep and is now awake for a run.
    pub woke: bool,
    /// The user had it selected, so the wake counts as opened (background
    /// work on, the return to sleep kept).
    pub opened: bool,
}

/// Wake a sleeping workspace for a scheduled run and, if the user has it
/// selected, record the open.
///
/// `is_selected` is called only after the marker is written. That order is
/// the fix for a selection race: selecting a workspace records the open
/// only when it already sees the marker, so a selection that landed just
/// before the wake would otherwise be lost (the workspace on screen, but
/// not polled).
pub fn run_wake(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    workspace_id: &str,
    is_selected: impl FnOnce() -> bool,
) -> Result<RunWoken, OpsError> {
    let woke = run_wake::wake_for_run(db, hooks, workspace_id)?;
    let opened = woke && is_selected() && run_wake::note_user_opened(db, opens, workspace_id)?;
    Ok(RunWoken { woke, opened })
}

/// Apply [`send_wake_transition`] for a send into `ws` and say what else
/// the caller does for it. `is_selected` is as for [`run_wake`].
pub fn wake_for_send(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    ws: &Workspace,
    origin: SendOrigin,
    is_selected: impl FnOnce() -> bool,
) -> Result<SendWake, OpsError> {
    match send_wake_transition(ws, origin) {
        SendWakeTransition::Full => {
            let woke = workspace_sleep::wake(db, hooks, &ws.id)?;
            Ok(SendWake {
                background_work: true,
                force_scm_poll: woke,
                notify_scheduler: woke,
            })
        }
        SendWakeTransition::ForRun => {
            let woken = run_wake(db, hooks, opens, &ws.id, is_selected)?;
            // When the wake didn't happen (someone woke it first), read the
            // row as it is now.
            let background_work = woken.opened || background_work_now(db, opens, &ws.id)?;
            Ok(SendWake {
                background_work,
                // An open does what selecting does: poll it now.
                force_scm_poll: woken.opened,
                notify_scheduler: false,
            })
        }
        SendWakeTransition::EndRunWake => {
            run_wake::end_run_wake(db, opens, &ws.id)?;
            Ok(SendWake {
                background_work: true,
                ..SendWake::default()
            })
        }
        SendWakeTransition::None => Ok(SendWake {
            background_work: not_quiet_for_run(&ws.id, ws.woken_for_run_at.as_deref(), opens),
            ..SendWake::default()
        }),
    }
}

/// Whether the workspace gets background work as the DB has it now: not
/// asleep, and not awake only for a run the user hasn't opened.
fn background_work_now(
    db: &Database,
    opens: &RunWakeOpens,
    workspace_id: &str,
) -> Result<bool, OpsError> {
    let marker = db.workspace_woken_for_run_at(workspace_id)?;
    Ok(not_quiet_for_run(workspace_id, marker.as_deref(), opens))
}

fn not_quiet_for_run(workspace_id: &str, marker: Option<&str>, opens: &RunWakeOpens) -> bool {
    marker.is_none_or(|m| opens.opened_during(workspace_id, m))
}

/// A scheduled send into a workspace that was asleep failed (the turn never
/// started). Put the workspace back to sleep with the reason it had, rather
/// than leave it awake for a run that isn't happening. Returns `true` when
/// it went back to sleep (one `SleepChanged`).
///
/// Leaves it awake when it wasn't asleep before the send (the user, or an
/// early wake, woke it; a later run or the auto-sleep sweep handles it), when
/// the user has it selected, or when an agent of its own is running (another
/// session's turn). Only a still-set run-wake marker is returned to sleep, so
/// a workspace the user woke or sent into meanwhile stays awake.
pub fn return_after_failed_send(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    workspace_id: &str,
    was_sleeping: bool,
    selected: bool,
    agent_running: bool,
) -> Result<bool, OpsError> {
    if !was_sleeping || selected || agent_running {
        return Ok(false);
    }
    run_wake::return_to_sleep(db, hooks, opens, workspace_id)
}

/// The result of one [`wake_early`] pass.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WakeEarly {
    /// Workspaces woken for a run on this pass.
    pub woken: Vec<String>,
    /// When the next early wake is due, if any. The scheduler loop sleeps
    /// no longer than this.
    pub next_at: Option<DateTime<Utc>>,
}

/// Wake each workspace the idle sweep put to sleep whose next active fire
/// is within the wake-early minutes, ahead of the fire. Does nothing with
/// auto-sleep off or the minutes at 0 (a sleeping workspace then wakes at
/// the fire), and never wakes a workspace slept by hand early.
///
/// A wake that fails is logged and retried on the next pass; it does not
/// stop the others.
pub fn wake_early(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    settings: &SleepSettings,
    now: DateTime<Utc>,
    is_selected: impl Fn(&str) -> bool,
) -> Result<WakeEarly, OpsError> {
    let minutes = settings.effective_wake_early_minutes();
    if minutes == 0 {
        return Ok(WakeEarly::default());
    }
    let window = Duration::minutes(i64::from(minutes));
    let horizon = now + window;
    let mut woken = Vec::new();
    for id in db.auto_slept_workspaces_firing_by(horizon)? {
        match run_wake(db, hooks, opens, &id, || is_selected(&id)) {
            Ok(r) if r.woke => woken.push(id),
            Ok(_) => {}
            Err(error) => tracing::warn!(
                target: "claudette::scheduling",
                workspace_id = %id,
                %error,
                "failed to wake a workspace early for its scheduled run"
            ),
        }
    }
    let next_at = db
        .next_auto_slept_workspace_fire_after(horizon)?
        .and_then(|at| DateTime::parse_from_rfc3339(&at).ok())
        .map(|at| at.with_timezone(&Utc) - window);
    Ok(WakeEarly { woken, next_at })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::db::test_support::{make_repo, make_workspace};
    use crate::model::SleepReason;
    use crate::ops::WorkspaceChangeKind;
    use crate::scheduling::ScheduleTarget;
    use crate::sleep_settings::{
        AUTO_SLEEP_ENABLED_KEY, AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY, SleepSettings,
    };

    #[derive(Default)]
    struct CountingHooks {
        changes: Mutex<Vec<(String, WorkspaceChangeKind)>>,
    }

    impl OpsHooks for CountingHooks {
        fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
            self.changes
                .lock()
                .unwrap()
                .push((workspace_id.to_string(), kind));
        }
    }

    impl CountingHooks {
        fn count(&self) -> usize {
            self.changes.lock().unwrap().len()
        }
    }

    const SCHEDULED: SendOrigin = SendOrigin {
        scheduled: true,
        by_owner: false,
    };
    const OWNER: SendOrigin = SendOrigin {
        scheduled: false,
        by_owner: true,
    };
    /// An app- or agent-originated send that isn't a scheduled fire
    /// (Monitor, factory).
    const APP: SendOrigin = SendOrigin {
        scheduled: false,
        by_owner: false,
    };

    fn db_with(ids: &[&str]) -> Database {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        for id in ids {
            let mut ws = make_workspace(id, "r1", id);
            ws.worktree_path = Some(format!("/tmp/r1-{id}"));
            db.insert_workspace(&ws).unwrap();
        }
        db
    }

    fn row(db: &Database, id: &str) -> Workspace {
        db.list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == id)
            .unwrap()
    }

    fn asleep(reason: SleepReason) -> (Database, CountingHooks) {
        let db = db_with(&["w1"]);
        let hooks = CountingHooks::default();
        workspace_sleep::sleep(&db, &hooks, "w1", reason).unwrap();
        (db, hooks)
    }

    fn quiet() -> SendWake {
        SendWake::default()
    }

    #[test]
    fn transition_table() {
        let db = db_with(&["w1"]);
        let mut ws = row(&db, "w1");
        use SendWakeTransition as T;

        // Awake, plain.
        for origin in [SCHEDULED, OWNER, APP] {
            assert_eq!(send_wake_transition(&ws, origin), T::None);
        }
        // Asleep.
        ws.sleeping = true;
        assert_eq!(send_wake_transition(&ws, SCHEDULED), T::ForRun);
        assert_eq!(send_wake_transition(&ws, OWNER), T::Full);
        assert_eq!(send_wake_transition(&ws, APP), T::Full);
        // Awake for a run.
        ws.sleeping = false;
        ws.woken_for_run_at = Some("2026-12-17T00:00:00Z".into());
        assert_eq!(send_wake_transition(&ws, OWNER), T::EndRunWake);
        // A second fire, or an app send (Monitor), doesn't end it.
        assert_eq!(send_wake_transition(&ws, SCHEDULED), T::None);
        assert_eq!(send_wake_transition(&ws, APP), T::None);
    }

    /// A scheduled fire into a sleeping workspace the user isn't looking
    /// at: awake, marker set, one event, and no env watcher, no forced SCM
    /// poll, no scheduler nudge.
    #[test]
    fn scheduled_send_run_wakes_quietly() {
        let (db, hooks) = asleep(SleepReason::User);
        let opens = RunWakeOpens::default();
        let before = hooks.count();
        let wake =
            wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || false).unwrap();

        assert_eq!(wake, quiet(), "run wake starts no background work");
        let ws = row(&db, "w1");
        assert!(!ws.sleeping);
        assert!(ws.woken_for_run_at.is_some(), "marker set");
        assert_eq!(ws.sleep_reason, SleepReason::User, "reason kept");
        assert_eq!(hooks.count() - before, 1, "one change event");
        assert!(!run_wake::runs_background_work(&ws, &opens));
    }

    /// Later turns in a run-woken workspace (a second fire, a Monitor
    /// send) stay quiet too.
    #[test]
    fn later_sends_in_an_unopened_run_wake_stay_quiet() {
        let (db, hooks) = asleep(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || false).unwrap();
        for origin in [SCHEDULED, APP] {
            let wake =
                wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), origin, || false).unwrap();
            assert_eq!(wake, quiet());
            assert!(row(&db, "w1").woken_for_run_at.is_some());
        }
        // Once opened, turns do background work again, and the marker
        // stays (the return intent survives the open).
        run_wake::note_user_opened(&db, &opens, "w1").unwrap();
        let wake =
            wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || false).unwrap();
        assert!(wake.background_work);
        assert!(row(&db, "w1").woken_for_run_at.is_some());
    }

    /// Selection race: the user selected the workspace just before the
    /// fire woke it. The selection is read after the marker is written, and
    /// the open is recorded, so it gets background work and a poll now.
    #[test]
    fn selection_before_the_run_wake_counts_as_opened() {
        let (db, hooks) = asleep(SleepReason::User);
        let opens = RunWakeOpens::default();
        let mut saw_marker = false;
        let wake = wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || {
            saw_marker = db.workspace_woken_for_run_at("w1").unwrap().is_some();
            true
        })
        .unwrap();
        assert!(saw_marker, "selection must be read after the marker is set");
        assert_eq!(
            wake,
            SendWake {
                background_work: true,
                force_scm_poll: true,
                notify_scheduler: false,
            }
        );
        let ws = row(&db, "w1");
        assert!(run_wake::runs_background_work(&ws, &opens));
        assert!(ws.woken_for_run_at.is_some(), "still returns to sleep");
    }

    /// Any other send into a sleeping workspace is the full wake, as before.
    #[test]
    fn unscheduled_send_wakes_fully() {
        for origin in [OWNER, APP] {
            let (db, hooks) = asleep(SleepReason::User);
            let opens = RunWakeOpens::default();
            let wake =
                wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), origin, || false).unwrap();
            assert_eq!(
                wake,
                SendWake {
                    background_work: true,
                    force_scm_poll: true,
                    notify_scheduler: true,
                }
            );
            let ws = row(&db, "w1");
            assert!(!ws.sleeping && ws.woken_for_run_at.is_none());
        }
    }

    /// The user's own send ends the run wake: awake for good, background
    /// work on, nothing to return to sleep, no event.
    #[test]
    fn owner_send_ends_the_run_wake() {
        let (db, hooks) = asleep(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || false).unwrap();
        let events = hooks.count();

        let wake = wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), OWNER, || false).unwrap();
        assert!(wake.background_work);
        let ws = row(&db, "w1");
        assert!(!ws.sleeping);
        assert_eq!(ws.woken_for_run_at, None, "marker cleared");
        assert!(run_wake::runs_background_work(&ws, &opens));
        assert!(!run_wake::return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(hooks.count(), events, "no event");
    }

    /// The user woke it between the send's read and the run wake: the run
    /// wake does nothing and the send is an ordinary awake one.
    #[test]
    fn run_wake_that_lost_the_race_reads_the_row_as_it_is() {
        let (db, hooks) = asleep(SleepReason::User);
        let opens = RunWakeOpens::default();
        let stale = row(&db, "w1");
        workspace_sleep::wake(&db, &hooks, "w1").unwrap();
        let wake = wake_for_send(&db, &hooks, &opens, &stale, SCHEDULED, || true).unwrap();
        assert_eq!(
            wake,
            SendWake {
                background_work: true,
                ..quiet()
            }
        );
        assert!(row(&db, "w1").woken_for_run_at.is_none());
    }

    #[test]
    fn plain_awake_send_keeps_todays_behaviour() {
        let db = db_with(&["w1"]);
        let hooks = CountingHooks::default();
        let opens = RunWakeOpens::default();
        for origin in [SCHEDULED, OWNER, APP] {
            let wake =
                wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), origin, || false).unwrap();
            assert_eq!(
                wake,
                SendWake {
                    background_work: true,
                    ..quiet()
                }
            );
        }
        assert_eq!(hooks.count(), 0);
    }

    /// A scheduled send that run-woke the workspace and then failed puts it
    /// back to sleep with its original reason; not when it was awake before,
    /// is on screen, or has another agent running, or when the user ended
    /// the run wake meanwhile.
    #[test]
    fn failed_scheduled_send_returns_the_workspace_to_sleep() {
        let (db, hooks) = asleep(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || false).unwrap();

        for (was_sleeping, selected, agent_running) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            assert!(
                !return_after_failed_send(
                    &db,
                    &hooks,
                    &opens,
                    "w1",
                    was_sleeping,
                    selected,
                    agent_running
                )
                .unwrap()
            );
            assert!(!row(&db, "w1").sleeping);
        }
        let events = hooks.count();
        assert!(return_after_failed_send(&db, &hooks, &opens, "w1", true, false, false).unwrap());
        let ws = row(&db, "w1");
        assert!(ws.sleeping);
        assert_eq!(ws.sleep_reason, SleepReason::Auto);
        assert_eq!(ws.woken_for_run_at, None);
        assert_eq!(hooks.count(), events + 1);

        // The user's send ended the run wake first: stays awake.
        let (db, hooks) = asleep(SleepReason::User);
        wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), SCHEDULED, || false).unwrap();
        wake_for_send(&db, &hooks, &opens, &row(&db, "w1"), OWNER, || false).unwrap();
        assert!(!return_after_failed_send(&db, &hooks, &opens, "w1", true, false, false).unwrap());
        assert!(!row(&db, "w1").sleeping);
    }

    // ---- wake early ----

    fn settings(enabled: bool, minutes: &str) -> SleepSettings {
        SleepSettings::from_lookup(|key| match key {
            AUTO_SLEEP_ENABLED_KEY => Some(enabled.to_string()),
            AUTO_SLEEP_WAKE_EARLY_MINUTES_KEY => Some(minutes.to_string()),
            _ => None,
        })
    }

    /// `w1` asleep with `reason`, with a wakeup firing `in_secs` from `now`.
    fn fire_in(reason: SleepReason, now: DateTime<Utc>, in_secs: i64) -> (Database, CountingHooks) {
        let db = db_with(&["w1"]);
        let session = db.create_chat_session("w1").unwrap();
        db.create_agent_wakeup(
            &ScheduleTarget::Session(session.id),
            now + Duration::seconds(in_secs),
            "p",
            None,
            None,
            None,
        )
        .unwrap();
        let hooks = CountingHooks::default();
        workspace_sleep::sleep(&db, &hooks, "w1", reason).unwrap();
        (db, hooks)
    }

    #[test]
    fn wake_early_wakes_an_auto_slept_workspace_n_minutes_before() {
        let now = Utc::now();
        let (db, hooks) = fire_in(SleepReason::Auto, now, 4 * 60);
        let opens = RunWakeOpens::default();

        // 4 minutes out, window 3: not yet; the next pass is at fire - 3.
        let r = wake_early(&db, &hooks, &opens, &settings(true, "3"), now, |_| false).unwrap();
        assert!(r.woken.is_empty());
        assert!(row(&db, "w1").sleeping);
        let next = r.next_at.unwrap();
        let expected = now + Duration::minutes(1);
        assert!(
            (next - expected).num_milliseconds().abs() < 1000,
            "{next} vs {expected}"
        );

        // At fire - 3 it wakes for the run, quietly.
        let r = wake_early(&db, &hooks, &opens, &settings(true, "3"), next, |_| false).unwrap();
        assert_eq!(r.woken, vec!["w1".to_string()]);
        let ws = row(&db, "w1");
        assert!(!ws.sleeping);
        assert!(ws.woken_for_run_at.is_some());
        assert_eq!(ws.sleep_reason, SleepReason::Auto);
        assert!(!run_wake::runs_background_work(&ws, &opens));
        assert_eq!(r.next_at, None);
    }

    #[test]
    fn wake_early_needs_auto_sleep_on_and_an_auto_sleep() {
        let now = Utc::now();
        // Auto-sleep off: no early wake, even with minutes stored.
        let (db, hooks) = fire_in(SleepReason::Auto, now, 60);
        let opens = RunWakeOpens::default();
        let r = wake_early(&db, &hooks, &opens, &settings(false, "5"), now, |_| false).unwrap();
        assert_eq!(r, WakeEarly::default());
        assert!(row(&db, "w1").sleeping);

        // Slept by hand: wakes at the fire, never early.
        let (db, hooks) = fire_in(SleepReason::User, now, 60);
        let r = wake_early(&db, &hooks, &opens, &settings(true, "5"), now, |_| false).unwrap();
        assert!(r.woken.is_empty());
        assert!(row(&db, "w1").sleeping);

        // Minutes 0: wakes at the fire.
        let (db, hooks) = fire_in(SleepReason::Auto, now, 30);
        let r = wake_early(&db, &hooks, &opens, &settings(true, "0"), now, |_| false).unwrap();
        assert_eq!(r, WakeEarly::default());
        assert!(row(&db, "w1").sleeping);
    }

    /// The window is clamped to 0..=5 minutes.
    #[test]
    fn wake_early_window_is_clamped_to_five_minutes() {
        let now = Utc::now();
        let opens = RunWakeOpens::default();
        let (db, hooks) = fire_in(SleepReason::Auto, now, 6 * 60);
        let r = wake_early(&db, &hooks, &opens, &settings(true, "60"), now, |_| false).unwrap();
        assert!(r.woken.is_empty(), "6 minutes out is past the 5-minute cap");
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &settings(true, "60"),
            now + Duration::seconds(61),
            |_| false,
        )
        .unwrap();
        assert_eq!(r.woken.len(), 1);
    }

    /// The selection race fix applies to the early wake too.
    #[test]
    fn wake_early_records_an_open_of_the_selected_workspace() {
        let now = Utc::now();
        let (db, hooks) = fire_in(SleepReason::Auto, now, 60);
        let opens = RunWakeOpens::default();
        wake_early(&db, &hooks, &opens, &settings(true, "2"), now, |id| {
            id == "w1"
        })
        .unwrap();
        let ws = row(&db, "w1");
        assert!(ws.woken_for_run_at.is_some());
        assert!(run_wake::runs_background_work(&ws, &opens));
    }
}
