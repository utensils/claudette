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

use std::collections::HashMap;
use std::sync::Mutex;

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
    /// This send owns the run wake: it woke the workspace for its run, or
    /// claimed the early wake made ahead of it. Only such a send may put
    /// the workspace back to sleep when it fails
    /// ([`return_after_failed_send`]).
    pub run_woke: bool,
}

/// Scheduled sends per workspace, for deciding whether a failed one may put
/// its workspace back to sleep. One per process (the GUI keeps it in
/// `AppState`); in memory on purpose, like [`RunWakeOpens`].
#[derive(Debug, Default)]
pub struct RunSends {
    inner: Mutex<RunSendsInner>,
}

#[derive(Debug, Default)]
struct RunSendsInner {
    /// Scheduled sends running now, per workspace.
    in_flight: HashMap<String, usize>,
    /// Early wakes not yet claimed by their run's send, keyed by workspace
    /// and holding the wake's marker (a later run wake doesn't match).
    early: HashMap<String, String>,
}

/// Marks one scheduled send in flight until dropped
/// ([`RunSends::enter`]).
#[derive(Debug)]
pub struct InFlight<'a> {
    sends: &'a RunSends,
    workspace_id: String,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut inner = self.sends.lock();
        if let Some(n) = inner.in_flight.get_mut(&self.workspace_id) {
            *n -= 1;
            if *n == 0 {
                inner.in_flight.remove(&self.workspace_id);
            }
        }
    }
}

impl RunSends {
    /// Count a scheduled send into `workspace_id` as in flight until the
    /// returned guard drops.
    pub fn enter(&self, workspace_id: &str) -> InFlight<'_> {
        *self
            .lock()
            .in_flight
            .entry(workspace_id.to_string())
            .or_default() += 1;
        InFlight {
            sends: self,
            workspace_id: workspace_id.to_string(),
        }
    }

    /// Whether a scheduled send other than the caller's (which holds one
    /// [`InFlight`]) is running in `workspace_id`.
    pub fn others_in_flight(&self, workspace_id: &str) -> bool {
        self.lock()
            .in_flight
            .get(workspace_id)
            .is_some_and(|n| *n > 1)
    }

    fn record_early(&self, workspace_id: &str, marker: &str) {
        self.lock()
            .early
            .insert(workspace_id.to_string(), marker.to_string());
    }

    /// Claim the early wake `marker` of `workspace_id` for a send. Only the
    /// first scheduled send after the early wake gets it.
    fn claim_early(&self, workspace_id: &str, marker: &str) -> bool {
        let mut inner = self.lock();
        if inner.early.get(workspace_id).is_some_and(|m| m == marker) {
            inner.early.remove(workspace_id);
            true
        } else {
            false
        }
    }

    /// Drop early wakes whose marker is gone (the run never came: the task
    /// was paused or deleted, the workspace went back to sleep or the run
    /// wake ended), so the record doesn't outlive them.
    fn prune_early(&self, marker_now: impl Fn(&str) -> Option<String>) {
        self.lock()
            .early
            .retain(|id, marker| marker_now(id).as_deref() == Some(marker.as_str()));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RunSendsInner> {
        // Plain counters and strings; recover from poisoning like
        // `RunWakeOpens`.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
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
    sends: &RunSends,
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
                run_woke: false,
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
                run_woke: woken.woke,
            })
        }
        SendWakeTransition::EndRunWake => {
            run_wake::end_run_wake(db, hooks, opens, &ws.id)?;
            Ok(SendWake {
                background_work: true,
                ..SendWake::default()
            })
        }
        SendWakeTransition::None => {
            let marker = ws.woken_for_run_at.as_deref();
            Ok(SendWake {
                background_work: not_quiet_for_run(&ws.id, marker, opens),
                // The first fire after an early wake owns that run wake.
                run_woke: origin.scheduled && marker.is_some_and(|m| sends.claim_early(&ws.id, m)),
                ..SendWake::default()
            })
        }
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

/// What the caller knows about a scheduled send that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FailedSend {
    /// The send owned the run wake ([`SendWake::run_woke`]).
    pub run_woke: bool,
    /// The user has the workspace on screen.
    pub selected: bool,
    /// An agent of the workspace is running (another session's turn).
    pub agent_running: bool,
    /// Another scheduled send into the workspace is still running
    /// ([`RunSends::others_in_flight`]): its turn may not have started yet.
    pub other_sends: bool,
    /// The workspace saw activity after this send's wake: another send
    /// (Monitor, factory, an agent's CLI) or a selection stamped it, and its
    /// turn may not have started yet.
    pub activity_since_wake: bool,
}

/// A scheduled send that owned its run wake failed (the turn never
/// started). Put the workspace back to sleep with the reason it had, rather
/// than leave it awake for a run that isn't happening. Returns `true` when
/// it went back to sleep (one `SleepChanged`); the caller then does the
/// hand sleep's teardown.
///
/// Leaves it awake when the send didn't own the run wake, the user has it
/// selected or opened it during the run wake, an agent of its own is
/// running, or another scheduled send into it is still on its way. Only a
/// still-set marker is returned to sleep, so a workspace the user woke or
/// sent into meanwhile stays awake.
pub fn return_after_failed_send(
    db: &Database,
    hooks: &dyn OpsHooks,
    opens: &RunWakeOpens,
    workspace_id: &str,
    failed: FailedSend,
) -> Result<bool, OpsError> {
    if !failed.run_woke
        || failed.selected
        || failed.agent_running
        || failed.other_sends
        || failed.activity_since_wake
    {
        return Ok(false);
    }
    let Some(marker) = db.workspace_woken_for_run_at(workspace_id)? else {
        return Ok(false);
    };
    if opens.opened_during(workspace_id, &marker) {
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
    sends: &RunSends,
    settings: &SleepSettings,
    now: DateTime<Utc>,
    is_selected: impl Fn(&str) -> bool,
) -> Result<WakeEarly, OpsError> {
    sends.prune_early(|id| db.workspace_woken_for_run_at(id).ok().flatten());
    let minutes = settings.effective_wake_early_minutes();
    if minutes == 0 {
        return Ok(WakeEarly::default());
    }
    let window = Duration::minutes(i64::from(minutes));
    let horizon = now + window;
    let mut woken = Vec::new();
    for id in db.auto_slept_workspaces_firing_by(horizon)? {
        match run_wake(db, hooks, opens, &id, || is_selected(&id)) {
            Ok(r) if r.woke => {
                // The run's send claims this wake (see `RunSends`).
                if let Some(marker) = db.workspace_woken_for_run_at(&id)? {
                    sends.record_early(&id, &marker);
                }
                woken.push(id);
            }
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

/// How long the scheduler loop sleeps: until the next fire or the next
/// early wake, whichever is sooner, between 250ms and 60s.
///
/// A next fire already in the past waits the full 60s, as before (a fire
/// the loop couldn't dispatch must not spin it). An early wake whose time
/// passed while tasks dispatched is due now, so it waits only the floor.
pub fn scheduler_wait(
    now: DateTime<Utc>,
    next_fire: Option<DateTime<Utc>>,
    early_wake_at: Option<DateTime<Utc>>,
) -> std::time::Duration {
    let next_fire_in = next_fire.and_then(|at| (at - now).to_std().ok());
    let early_wake_in = early_wake_at.map(|at| (at - now).to_std().unwrap_or_default());
    next_fire_in
        .into_iter()
        .chain(early_wake_in)
        .min()
        .unwrap_or(std::time::Duration::from_secs(60))
        .clamp(
            std::time::Duration::from_millis(250),
            std::time::Duration::from_secs(60),
        )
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
        let wake = wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();

        assert_eq!(
            wake,
            SendWake {
                run_woke: true,
                ..quiet()
            },
            "run wake starts no background work"
        );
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
        wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        for origin in [SCHEDULED, APP] {
            let wake = wake_for_send(
                &db,
                &hooks,
                &opens,
                &RunSends::default(),
                &row(&db, "w1"),
                origin,
                || false,
            )
            .unwrap();
            assert_eq!(wake, quiet());
            assert!(row(&db, "w1").woken_for_run_at.is_some());
        }
        // Once opened, turns do background work again, and the marker
        // stays (the return intent survives the open).
        run_wake::note_user_opened(&db, &opens, "w1").unwrap();
        let wake = wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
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
        let wake = wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            SCHEDULED,
            || {
                saw_marker = db.workspace_woken_for_run_at("w1").unwrap().is_some();
                true
            },
        )
        .unwrap();
        assert!(saw_marker, "selection must be read after the marker is set");
        assert_eq!(
            wake,
            SendWake {
                background_work: true,
                force_scm_poll: true,
                notify_scheduler: false,
                run_woke: true,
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
            let wake = wake_for_send(
                &db,
                &hooks,
                &opens,
                &RunSends::default(),
                &row(&db, "w1"),
                origin,
                || false,
            )
            .unwrap();
            assert_eq!(
                wake,
                SendWake {
                    background_work: true,
                    force_scm_poll: true,
                    notify_scheduler: true,
                    run_woke: false,
                }
            );
            let ws = row(&db, "w1");
            assert!(!ws.sleeping && ws.woken_for_run_at.is_none());
        }
    }

    /// The user's own send ends the run wake: awake for good, background
    /// work on, nothing to return to sleep, one event for the cleared
    /// marker.
    #[test]
    fn owner_send_ends_the_run_wake() {
        let (db, hooks) = asleep(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        let events = hooks.count();

        let wake = wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            OWNER,
            || false,
        )
        .unwrap();
        assert!(wake.background_work);
        let ws = row(&db, "w1");
        assert!(!ws.sleeping);
        assert_eq!(ws.woken_for_run_at, None, "marker cleared");
        assert!(run_wake::runs_background_work(&ws, &opens));
        assert!(!run_wake::return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        assert_eq!(
            hooks.count(),
            events + 1,
            "one event for the cleared marker"
        );
    }

    /// The user woke it between the send's read and the run wake: the run
    /// wake does nothing and the send is an ordinary awake one.
    #[test]
    fn run_wake_that_lost_the_race_reads_the_row_as_it_is() {
        let (db, hooks) = asleep(SleepReason::User);
        let opens = RunWakeOpens::default();
        let stale = row(&db, "w1");
        workspace_sleep::wake(&db, &hooks, "w1").unwrap();
        let wake = wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &stale,
            SCHEDULED,
            || true,
        )
        .unwrap();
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
            let wake = wake_for_send(
                &db,
                &hooks,
                &opens,
                &RunSends::default(),
                &row(&db, "w1"),
                origin,
                || false,
            )
            .unwrap();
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

    const FAILED_OWNER: FailedSend = FailedSend {
        run_woke: true,
        selected: false,
        agent_running: false,
        other_sends: false,
        activity_since_wake: false,
    };

    /// A scheduled send that owned its run wake and then failed puts the
    /// workspace back to sleep with its original reason.
    #[test]
    fn failed_send_that_owned_the_run_wake_returns_it_to_sleep() {
        let (db, hooks) = asleep(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        let sends = RunSends::default();
        let wake = wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        assert!(wake.run_woke);
        let events = hooks.count();
        let failed = FailedSend {
            run_woke: wake.run_woke,
            ..FAILED_OWNER
        };
        assert!(return_after_failed_send(&db, &hooks, &opens, "w1", failed).unwrap());
        let ws = row(&db, "w1");
        assert!(ws.sleeping);
        assert_eq!(ws.sleep_reason, SleepReason::Auto);
        assert_eq!(ws.woken_for_run_at, None);
        assert_eq!(hooks.count(), events + 1);
    }

    /// Each guard keeps the workspace awake on its own.
    #[test]
    fn failed_send_stays_awake_when_any_guard_holds() {
        for failed in [
            FailedSend {
                run_woke: false,
                ..FAILED_OWNER
            },
            FailedSend {
                selected: true,
                ..FAILED_OWNER
            },
            FailedSend {
                agent_running: true,
                ..FAILED_OWNER
            },
            FailedSend {
                other_sends: true,
                ..FAILED_OWNER
            },
            FailedSend {
                activity_since_wake: true,
                ..FAILED_OWNER
            },
        ] {
            let (db, hooks) = asleep(SleepReason::Auto);
            let opens = RunWakeOpens::default();
            wake_for_send(
                &db,
                &hooks,
                &opens,
                &RunSends::default(),
                &row(&db, "w1"),
                SCHEDULED,
                || false,
            )
            .unwrap();
            assert!(
                !return_after_failed_send(&db, &hooks, &opens, "w1", failed).unwrap(),
                "{failed:?}"
            );
            assert!(!row(&db, "w1").sleeping, "{failed:?}");
        }
    }

    /// The user opened it during the run wake (then switched away): their
    /// terminals and commands there must not be killed by a failed send.
    #[test]
    fn failed_send_stays_awake_when_opened_during_the_run_wake() {
        let (db, hooks) = asleep(SleepReason::User);
        let opens = RunWakeOpens::default();
        wake_for_send(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        run_wake::note_user_opened(&db, &opens, "w1").unwrap();
        assert!(!return_after_failed_send(&db, &hooks, &opens, "w1", FAILED_OWNER).unwrap());
        assert!(!row(&db, "w1").sleeping);
    }

    /// The user's send ended the run wake first: stays awake.
    #[test]
    fn failed_send_stays_awake_after_the_owner_ended_the_run_wake() {
        let (db, hooks) = asleep(SleepReason::User);
        let opens = RunWakeOpens::default();
        let sends = RunSends::default();
        wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        wake_for_send(&db, &hooks, &opens, &sends, &row(&db, "w1"), OWNER, || {
            false
        })
        .unwrap();
        assert!(!return_after_failed_send(&db, &hooks, &opens, "w1", FAILED_OWNER).unwrap());
        assert!(!row(&db, "w1").sleeping);
    }

    /// A second send into a workspace another fire already run-woke does
    /// not own the run wake, so its failure can't sleep the workspace
    /// under the first send's turn.
    #[test]
    fn only_the_send_that_woke_it_owns_the_run_wake() {
        let (db, hooks) = asleep(SleepReason::Auto);
        let opens = RunWakeOpens::default();
        let sends = RunSends::default();
        let first = wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        let second = wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        assert!(first.run_woke);
        assert!(!second.run_woke);
    }

    /// After an early wake, the first fire claims the run wake (its failure
    /// may return the workspace to sleep); later sends don't.
    #[test]
    fn the_first_fire_after_an_early_wake_owns_the_run_wake() {
        let now = Utc::now();
        let (db, hooks) = fire_in(SleepReason::Auto, now, 60);
        let opens = RunWakeOpens::default();
        let sends = RunSends::default();
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &sends,
            &settings(true, "2"),
            now,
            |_| false,
        )
        .unwrap();
        assert_eq!(r.woken.len(), 1);

        // An app send (Monitor) doesn't claim it.
        let app =
            wake_for_send(&db, &hooks, &opens, &sends, &row(&db, "w1"), APP, || false).unwrap();
        assert!(!app.run_woke);
        let fire = wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        assert!(fire.run_woke);
        let again = wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        assert!(!again.run_woke);
        // With a separate record (no early wake recorded), nothing claims.
        let (db, hooks) = fire_in(SleepReason::Auto, now, 60);
        wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "2"),
            now,
            |_| false,
        )
        .unwrap();
        let fire = wake_for_send(
            &db,
            &hooks,
            &opens,
            &sends,
            &row(&db, "w1"),
            SCHEDULED,
            || false,
        )
        .unwrap();
        assert!(!fire.run_woke);
    }

    /// An early wake whose fire never comes is forgotten once its marker
    /// is gone, on the next pass.
    #[test]
    fn early_wake_record_is_pruned_when_its_marker_goes() {
        let now = Utc::now();
        let (db, hooks) = fire_in(SleepReason::Auto, now, 60);
        let opens = RunWakeOpens::default();
        let sends = RunSends::default();
        wake_early(
            &db,
            &hooks,
            &opens,
            &sends,
            &settings(true, "2"),
            now,
            |_| false,
        )
        .unwrap();
        assert_eq!(sends.lock().early.len(), 1);
        // A pass with the marker still set keeps it (even with early wakes
        // turned off since).
        wake_early(
            &db,
            &hooks,
            &opens,
            &sends,
            &settings(false, "2"),
            now,
            |_| false,
        )
        .unwrap();
        assert_eq!(sends.lock().early.len(), 1);
        // Back to sleep without a run: the next pass drops it.
        assert!(run_wake::return_to_sleep(&db, &hooks, &opens, "w1").unwrap());
        wake_early(
            &db,
            &hooks,
            &opens,
            &sends,
            &settings(false, "2"),
            now,
            |_| false,
        )
        .unwrap();
        assert!(sends.lock().early.is_empty());
    }

    #[test]
    fn in_flight_counts_other_sends() {
        let sends = RunSends::default();
        let a = sends.enter("w1");
        assert!(!sends.others_in_flight("w1"));
        let b = sends.enter("w1");
        let _other = sends.enter("w2");
        assert!(sends.others_in_flight("w1"));
        drop(b);
        assert!(!sends.others_in_flight("w1"));
        drop(a);
        assert!(!sends.others_in_flight("w1"));
        assert!(!sends.lock().in_flight.contains_key("w1"));
    }

    #[test]
    fn scheduler_wait_takes_the_sooner_deadline() {
        let now = Utc::now();
        let secs = |s: i64| Some(now + Duration::seconds(s));
        let d = std::time::Duration::from_secs;
        let floor = std::time::Duration::from_millis(250);
        // Nothing scheduled: the 60s cap.
        assert_eq!(scheduler_wait(now, None, None), d(60));
        // Only a fire, or only an early wake.
        assert_eq!(scheduler_wait(now, secs(10), None), d(10));
        assert_eq!(scheduler_wait(now, None, secs(20)), d(20));
        // The sooner of the two, either way round.
        assert_eq!(scheduler_wait(now, secs(30), secs(20)), d(20));
        assert_eq!(scheduler_wait(now, secs(15), secs(20)), d(15));
        // Capped at 60s.
        assert_eq!(scheduler_wait(now, secs(600), secs(300)), d(60));
        // An early wake that already passed is due now (the floor).
        assert_eq!(scheduler_wait(now, secs(30), secs(-5)), floor);
        // A past fire keeps today's 60s wait; an early wake still wins.
        assert_eq!(scheduler_wait(now, secs(-5), None), d(60));
        assert_eq!(scheduler_wait(now, secs(-5), secs(12)), d(12));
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
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "3"),
            now,
            |_| false,
        )
        .unwrap();
        assert!(r.woken.is_empty());
        assert!(row(&db, "w1").sleeping);
        let next = r.next_at.unwrap();
        let expected = now + Duration::minutes(1);
        assert!(
            (next - expected).num_milliseconds().abs() < 1000,
            "{next} vs {expected}"
        );

        // At fire - 3 it wakes for the run, quietly.
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "3"),
            next,
            |_| false,
        )
        .unwrap();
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
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(false, "5"),
            now,
            |_| false,
        )
        .unwrap();
        assert_eq!(r, WakeEarly::default());
        assert!(row(&db, "w1").sleeping);

        // Slept by hand: wakes at the fire, never early.
        let (db, hooks) = fire_in(SleepReason::User, now, 60);
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "5"),
            now,
            |_| false,
        )
        .unwrap();
        assert!(r.woken.is_empty());
        assert!(row(&db, "w1").sleeping);

        // Minutes 0: wakes at the fire.
        let (db, hooks) = fire_in(SleepReason::Auto, now, 30);
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "0"),
            now,
            |_| false,
        )
        .unwrap();
        assert_eq!(r, WakeEarly::default());
        assert!(row(&db, "w1").sleeping);
    }

    /// The window is clamped to 0..=5 minutes.
    #[test]
    fn wake_early_window_is_clamped_to_five_minutes() {
        let now = Utc::now();
        let opens = RunWakeOpens::default();
        let (db, hooks) = fire_in(SleepReason::Auto, now, 6 * 60);
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "60"),
            now,
            |_| false,
        )
        .unwrap();
        assert!(r.woken.is_empty(), "6 minutes out is past the 5-minute cap");
        let r = wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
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
        wake_early(
            &db,
            &hooks,
            &opens,
            &RunSends::default(),
            &settings(true, "2"),
            now,
            |id| id == "w1",
        )
        .unwrap();
        let ws = row(&db, "w1");
        assert!(ws.woken_for_run_at.is_some());
        assert!(run_wake::runs_background_work(&ws, &opens));
    }
}
