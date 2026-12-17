//! Deciding when to put a workspace to sleep without the user asking: the
//! idle auto-sleep sweep, and the return to sleep after a scheduled run.
//!
//! Two parts, both free of IO:
//! - [`decide`]: the eligibility rules, as one pure function over a
//!   [`SweepInputs`] the caller gathers (the GUI's `src-tauri/src/auto_sleep.rs`).
//! - [`ActivityTracker`]: the in-memory facts the rules need that the
//!   database doesn't hold: which chat turns are running or have ended,
//!   when the user last looked at a workspace, and manual "Mark as unread".
//!   Memory on purpose: a restart clears them, as it clears the UI's unread
//!   dots.
//!
//! "Unseen result" (never sleep over one): a turn of the workspace ended
//! after the user last had the workspace open, or the user marked it
//! unread. Opening the workspace sees it.
//!
//! "Idle since": the latest of the workspace's last turn end, the last time
//! the user had it open (selected or left it), the caller's own record of
//! activity (turn starts, selections), and the time this process started.
//! The floor is deliberate: after a restart nothing auto-sleeps until the
//! idle time has passed in this run, however old the workspace's history.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::model::{SleepReason, Workspace, WorkspaceStatus};
use crate::sleep_settings::SleepSettings;

/// How long after a run wake with no turn ending the run counts as over
/// anyway: the longest early wake
/// ([`crate::sleep_settings::MAX_WAKE_EARLY_MINUTES`]) plus ten minutes for
/// the dispatch to start the turn.
pub const RUN_WAKE_GIVE_UP: Duration =
    Duration::from_secs((crate::sleep_settings::MAX_WAKE_EARLY_MINUTES as u64 + 10) * 60);

/// The least idle time before any sleep, the return to sleep included.
///
/// A send stamps the workspace's activity well before its agent counts as
/// busy: between the two it resolves the env (up to two minutes with a
/// slow env provider) and spawns the agent. Sleeping in that window would
/// drop the session the send is about to use. Any activity this recent
/// blocks a sleep, so the window is covered with room to spare.
pub const MIN_IDLE_BEFORE_SLEEP: Duration = Duration::from_secs(3 * 60);

/// Everything [`decide`] needs about one workspace besides its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SweepInputs {
    /// The row comes from this machine's database. Remote workspaces never
    /// auto-sleep.
    pub is_local: bool,
    /// The user has it open (`AppState.selected_workspace_id`).
    pub selected: bool,
    /// A turn is running, or background work of the agent is (background
    /// tasks, child runs).
    pub agent_busy: bool,
    /// The agent waits on the user: a question, plan approval or permission
    /// prompt.
    pub input_pending: bool,
    /// A result the user hasn't seen.
    pub unseen_result: bool,
    /// A terminal runs a foreground command (any live terminal where that
    /// can't be told, e.g. on Windows).
    pub terminal_busy: bool,
    /// How long the workspace has been idle (see the module docs).
    pub idle_for: Duration,
    /// An enabled schedule targets this existing workspace (paused tasks
    /// and tasks that create a new workspace don't count).
    pub waiting_on_schedule: bool,
    /// For a run-woken workspace: the run has happened (a turn ended after
    /// the wake, or the wake predates this process).
    pub run_finished: bool,
}

/// What the sweep does with one workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepAction {
    /// Leave it as it is.
    Stay,
    /// Sleep it with [`SleepReason::Auto`].
    Sleep,
    /// Its scheduled run is done and seen: back to sleep with the reason it
    /// had before the run ([`super::run_wake::return_to_sleep`]).
    ReturnToSleep,
    /// Its scheduled run is done and it should not go back to sleep: clear
    /// the run-wake marker so it is an ordinary awake workspace
    /// ([`super::run_wake::end_run_wake`]).
    EndRunWake,
}

impl SweepAction {
    /// The reason a sleep action records, when it sleeps. Return-to-sleep
    /// keeps the stored reason, so it records none of its own.
    pub fn sleep_reason(self) -> Option<SleepReason> {
        match self {
            Self::Sleep => Some(SleepReason::Auto),
            _ => None,
        }
    }
}

/// The eligibility rules. Never wakes anything and never touches a sleeping
/// workspace, so a sleep the user set is never changed.
pub fn decide(ws: &Workspace, inputs: &SweepInputs, settings: &SleepSettings) -> SweepAction {
    if !inputs.is_local || ws.status != WorkspaceStatus::Active || ws.sleeping {
        return SweepAction::Stay;
    }

    // Awake for a scheduled run: only the return path applies, so the
    // original sleep reason survives (an Auto sleep would overwrite it).
    if ws.woken_for_run_at.is_some() {
        // Ending the run wake turns background work back on: not while the
        // run (or anything else) still uses the workspace.
        if !inputs.run_finished || in_use(inputs) {
            return SweepAction::Stay;
        }
        if !settings.effective_return_after_run() {
            return SweepAction::EndRunWake;
        }
        return if inputs.idle_for < MIN_IDLE_BEFORE_SLEEP {
            SweepAction::Stay
        } else {
            SweepAction::ReturnToSleep
        };
    }

    let idle_needed =
        Duration::from_secs(u64::from(settings.idle_minutes) * 60).max(MIN_IDLE_BEFORE_SLEEP);
    if !settings.auto_sleep_enabled
        || in_use(inputs)
        || inputs.idle_for < idle_needed
        || (settings.only_when_waiting && !inputs.waiting_on_schedule)
    {
        return SweepAction::Stay;
    }
    SweepAction::Sleep
}

/// Anything that keeps a workspace awake whatever the settings say.
fn in_use(i: &SweepInputs) -> bool {
    i.selected || i.agent_busy || i.input_pending || i.unseen_result || i.terminal_busy
}

/// In-memory turn and viewing history for the sweep. One per process.
///
/// Turns are keyed by chat session; the sweep maps sessions to workspaces
/// when it runs, so recording a turn needs no lookup on the stream path.
#[derive(Debug)]
pub struct ActivityTracker {
    started_at: DateTime<Utc>,
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    /// Running turns per chat session (a count: turn observers can overlap
    /// briefly, e.g. a detached turn next to a foreground one).
    open_turns: HashMap<String, u32>,
    /// When each chat session's last turn ended.
    turn_ended: HashMap<String, DateTime<Utc>>,
    /// The workspace the user has open, as last reported.
    selected: Option<String>,
    /// When the user last had each workspace open (the moment they opened
    /// or left it).
    last_viewed: HashMap<String, DateTime<Utc>>,
    /// Workspaces the user marked unread by hand since last opening them.
    marked_unread: HashSet<String>,
}

impl Default for ActivityTracker {
    fn default() -> Self {
        Self::new(Utc::now())
    }
}

impl ActivityTracker {
    pub fn new(started_at: DateTime<Utc>) -> Self {
        Self {
            started_at,
            inner: Mutex::new(Inner::default()),
        }
    }

    pub fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }

    pub fn turn_started(&self, chat_session_id: &str) {
        *self
            .lock()
            .open_turns
            .entry(chat_session_id.to_string())
            .or_default() += 1;
    }

    pub fn turn_ended(&self, chat_session_id: &str, at: DateTime<Utc>) {
        let mut inner = self.lock();
        if let Some(n) = inner.open_turns.get_mut(chat_session_id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                inner.open_turns.remove(chat_session_id);
            }
        }
        inner.turn_ended.insert(chat_session_id.to_string(), at);
    }

    /// The user's selection changed to `selected` (`None`: dashboard or a
    /// repository view). Both the workspace left and the one opened count
    /// as viewed now; opening one also clears its manual unread mark.
    pub fn selection_changed(&self, selected: Option<&str>, at: DateTime<Utc>) {
        let mut inner = self.lock();
        if let Some(prev) = inner.selected.take() {
            inner.last_viewed.insert(prev, at);
        }
        if let Some(id) = selected {
            inner.last_viewed.insert(id.to_string(), at);
            inner.marked_unread.remove(id);
            inner.selected = Some(id.to_string());
        }
    }

    /// The user marked the workspace unread by hand.
    pub fn mark_unread(&self, workspace_id: &str) {
        self.lock().marked_unread.insert(workspace_id.to_string());
    }

    /// A consistent copy of the state for one sweep.
    pub fn snapshot(&self) -> ActivitySnapshot {
        let inner = self.lock();
        ActivitySnapshot {
            started_at: self.started_at,
            open_turns: inner.open_turns.keys().cloned().collect(),
            turn_ended: inner.turn_ended.clone(),
            selected: inner.selected.clone(),
            last_viewed: inner.last_viewed.clone(),
            marked_unread: inner.marked_unread.clone(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // Plain maps; a panic mid-update can't leave them inconsistent.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// [`ActivityTracker`] state at one instant, with the per-workspace
/// questions the sweep asks. `sessions` is the workspace's chat session ids.
#[derive(Debug, Clone)]
pub struct ActivitySnapshot {
    started_at: DateTime<Utc>,
    open_turns: HashSet<String>,
    turn_ended: HashMap<String, DateTime<Utc>>,
    selected: Option<String>,
    last_viewed: HashMap<String, DateTime<Utc>>,
    marked_unread: HashSet<String>,
}

impl ActivitySnapshot {
    /// Chat sessions the tracker knows about (to map them to workspaces).
    pub fn known_sessions(&self) -> impl Iterator<Item = &str> {
        self.open_turns
            .iter()
            .chain(self.turn_ended.keys())
            .map(String::as_str)
    }

    pub fn turn_open<'a>(&self, mut sessions: impl Iterator<Item = &'a str>) -> bool {
        sessions.any(|s| self.open_turns.contains(s))
    }

    fn last_turn_end<'a>(&self, sessions: impl Iterator<Item = &'a str>) -> Option<DateTime<Utc>> {
        sessions
            .filter_map(|s| self.turn_ended.get(s))
            .max()
            .copied()
    }

    /// A result the user hasn't seen: marked unread by hand, or a turn
    /// ended after they last had the workspace open. The workspace open now
    /// has nothing unseen except a manual mark.
    pub fn unseen_result<'a>(
        &self,
        workspace_id: &str,
        sessions: impl Iterator<Item = &'a str>,
    ) -> bool {
        if self.marked_unread.contains(workspace_id) {
            return true;
        }
        if self.selected.as_deref() == Some(workspace_id) {
            return false;
        }
        match self.last_turn_end(sessions) {
            Some(ended) => self
                .last_viewed
                .get(workspace_id)
                .is_none_or(|viewed| ended > *viewed),
            None => false,
        }
    }

    /// Whether the scheduled run that woke the workspace at `marker` (RFC
    /// 3339) is over at `now`: one of its turns ended after the wake; or the
    /// wake predates this process (whatever ran then is gone); or
    /// [`RUN_WAKE_GIVE_UP`] passed with no turn ending (the task was paused
    /// or deleted after an early wake, or its dispatch failed). A running
    /// turn still keeps the workspace awake: the caller reports it as busy.
    /// An unreadable marker counts as old, so it can't hold a workspace
    /// awake for good.
    pub fn run_finished<'a>(
        &self,
        marker: &str,
        sessions: impl Iterator<Item = &'a str>,
        now: DateTime<Utc>,
    ) -> bool {
        let Ok(woke) = DateTime::parse_from_rfc3339(marker).map(|d| d.with_timezone(&Utc)) else {
            return true;
        };
        woke < self.started_at
            || (now - woke).to_std().unwrap_or_default() >= RUN_WAKE_GIVE_UP
            || self
                .last_turn_end(sessions)
                .is_some_and(|ended| ended > woke)
    }

    /// How long the workspace has been idle at `now` (see the module docs).
    /// `other_activity` is the caller's own latest activity record.
    pub fn idle_for<'a>(
        &self,
        workspace_id: &str,
        sessions: impl Iterator<Item = &'a str>,
        other_activity: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Duration {
        let since = [
            self.last_turn_end(sessions),
            self.last_viewed.get(workspace_id).copied(),
            other_activity,
            Some(self.started_at),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(self.started_at);
        (now - since).to_std().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::make_workspace;

    const HOUR: Duration = Duration::from_secs(3600);

    fn on() -> SleepSettings {
        SleepSettings {
            auto_sleep_enabled: true,
            idle_minutes: 30,
            only_when_waiting: true,
            wake_early_minutes: 2,
            return_after_run: true,
        }
    }

    fn awake() -> Workspace {
        make_workspace("w1", "r1", "work")
    }

    fn run_woken(reason: SleepReason) -> Workspace {
        let mut ws = awake();
        ws.sleep_reason = reason;
        ws.woken_for_run_at = Some("2026-12-17T10:00:00.000000Z".into());
        ws
    }

    /// Every rule passes: the idle sweep sleeps it.
    fn eligible() -> SweepInputs {
        SweepInputs {
            is_local: true,
            selected: false,
            agent_busy: false,
            input_pending: false,
            unseen_result: false,
            terminal_busy: false,
            idle_for: HOUR,
            waiting_on_schedule: true,
            run_finished: false,
        }
    }

    fn finished_run() -> SweepInputs {
        SweepInputs {
            run_finished: true,
            // Return-to-sleep ignores the idle setting and schedules, but
            // not recent activity.
            idle_for: MIN_IDLE_BEFORE_SLEEP,
            waiting_on_schedule: false,
            ..eligible()
        }
    }

    #[test]
    fn baseline_eligible_workspace_sleeps_with_auto() {
        let action = decide(&awake(), &eligible(), &on());
        assert_eq!(action, SweepAction::Sleep);
        assert_eq!(action.sleep_reason(), Some(SleepReason::Auto));
    }

    // ----- one test per eligibility rule (idle sweep) -----

    #[test]
    fn rule_remote_never_sleeps() {
        let i = SweepInputs {
            is_local: false,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
        // Nor does a run-woken remote row return to sleep.
        let i = SweepInputs {
            is_local: false,
            ..finished_run()
        };
        assert_eq!(
            decide(&run_woken(SleepReason::User), &i, &on()),
            SweepAction::Stay
        );
    }

    #[test]
    fn rule_archived_workspace_never_sleeps() {
        let mut ws = awake();
        ws.status = WorkspaceStatus::Archived;
        assert_eq!(decide(&ws, &eligible(), &on()), SweepAction::Stay);
    }

    #[test]
    fn rule_sleeping_workspace_is_left_alone() {
        // A sleep the user set is never changed: no action at all, so
        // neither the reason nor the flag can move.
        for reason in [SleepReason::User, SleepReason::Auto] {
            let mut ws = awake();
            ws.sleeping = true;
            ws.sleep_reason = reason;
            assert_eq!(decide(&ws, &eligible(), &on()), SweepAction::Stay);
            assert_eq!(decide(&ws, &finished_run(), &on()), SweepAction::Stay);
        }
    }

    #[test]
    fn rule_auto_sleep_off_never_idle_sleeps() {
        let off = SleepSettings {
            auto_sleep_enabled: false,
            ..on()
        };
        assert_eq!(decide(&awake(), &eligible(), &off), SweepAction::Stay);
    }

    #[test]
    fn rule_selected_workspace_never_sleeps() {
        let i = SweepInputs {
            selected: true,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
    }

    #[test]
    fn rule_busy_agent_blocks_sleep() {
        let i = SweepInputs {
            agent_busy: true,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
    }

    #[test]
    fn rule_pending_input_blocks_sleep() {
        let i = SweepInputs {
            input_pending: true,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
    }

    #[test]
    fn rule_unseen_result_blocks_sleep() {
        let i = SweepInputs {
            unseen_result: true,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
    }

    #[test]
    fn rule_running_terminal_command_blocks_sleep() {
        let i = SweepInputs {
            terminal_busy: true,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
    }

    #[test]
    fn rule_idle_time_must_pass() {
        let just_short = SweepInputs {
            idle_for: Duration::from_secs(30 * 60 - 1),
            ..eligible()
        };
        assert_eq!(decide(&awake(), &just_short, &on()), SweepAction::Stay);
        let exactly = SweepInputs {
            idle_for: Duration::from_secs(30 * 60),
            ..eligible()
        };
        assert_eq!(decide(&awake(), &exactly, &on()), SweepAction::Sleep);
    }

    #[test]
    fn rule_only_when_waiting_requires_a_schedule() {
        let i = SweepInputs {
            waiting_on_schedule: false,
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &on()), SweepAction::Stay);
        // With the option off, an unscheduled idle workspace sleeps.
        let any = SleepSettings {
            only_when_waiting: false,
            ..on()
        };
        assert_eq!(decide(&awake(), &i, &any), SweepAction::Sleep);
    }

    // ----- return to sleep after a run -----

    #[test]
    fn return_seen_run_goes_back_to_sleep_keeping_its_reason() {
        for reason in [SleepReason::User, SleepReason::Auto] {
            let action = decide(&run_woken(reason), &finished_run(), &on());
            assert_eq!(action, SweepAction::ReturnToSleep);
            // No reason of its own: `return_to_sleep` keeps the stored one.
            assert_eq!(action.sleep_reason(), None);
        }
    }

    #[test]
    fn return_with_auto_sleep_off_still_returns_a_hand_slept_workspace() {
        let off = SleepSettings {
            auto_sleep_enabled: false,
            return_after_run: false,
            ..on()
        };
        assert_eq!(
            decide(&run_woken(SleepReason::User), &finished_run(), &off),
            SweepAction::ReturnToSleep
        );
    }

    #[test]
    fn return_waits_out_recent_activity() {
        // A send stamped activity just before the tick (its agent isn't
        // registered as busy yet): the return must wait.
        let tr = ActivityTracker::new(t(0));
        let now = t(60);
        let idle = tr.snapshot().idle_for(
            "w1",
            std::iter::empty(),
            Some(now - chrono::Duration::seconds(5)),
            now,
        );
        let i = SweepInputs {
            idle_for: idle,
            ..finished_run()
        };
        assert_eq!(
            decide(&run_woken(SleepReason::User), &i, &on()),
            SweepAction::Stay
        );
        // The idle sweep has the same floor even with a 1-minute setting.
        let quick = SleepSettings {
            idle_minutes: 1,
            ..on()
        };
        let i = SweepInputs {
            idle_for: Duration::from_secs(90),
            ..eligible()
        };
        assert_eq!(decide(&awake(), &i, &quick), SweepAction::Stay);
    }

    #[test]
    fn end_run_wake_waits_while_the_workspace_is_in_use() {
        let keep_awake = SleepSettings {
            return_after_run: false,
            ..on()
        };
        let ws = run_woken(SleepReason::Auto);
        for i in [
            SweepInputs {
                agent_busy: true,
                ..finished_run()
            },
            SweepInputs {
                input_pending: true,
                ..finished_run()
            },
            SweepInputs {
                terminal_busy: true,
                ..finished_run()
            },
        ] {
            assert_eq!(decide(&ws, &i, &keep_awake), SweepAction::Stay, "{i:?}");
        }
    }

    #[test]
    fn return_waits_for_the_run_to_happen() {
        // Woken early, or the run is still starting: no turn has ended.
        let i = SweepInputs {
            run_finished: false,
            ..finished_run()
        };
        assert_eq!(
            decide(&run_woken(SleepReason::User), &i, &on()),
            SweepAction::Stay
        );
    }

    #[test]
    fn return_never_sleeps_over_an_unseen_result() {
        let i = SweepInputs {
            unseen_result: true,
            ..finished_run()
        };
        assert_eq!(
            decide(&run_woken(SleepReason::User), &i, &on()),
            SweepAction::Stay
        );
    }

    #[test]
    fn return_stays_awake_when_the_run_asks_a_question() {
        let i = SweepInputs {
            input_pending: true,
            ..finished_run()
        };
        assert_eq!(
            decide(&run_woken(SleepReason::User), &i, &on()),
            SweepAction::Stay
        );
    }

    #[test]
    fn return_waits_until_the_user_leaves_it() {
        let ws = run_woken(SleepReason::User);
        for i in [
            SweepInputs {
                selected: true,
                ..finished_run()
            },
            SweepInputs {
                agent_busy: true,
                ..finished_run()
            },
            SweepInputs {
                terminal_busy: true,
                ..finished_run()
            },
        ] {
            assert_eq!(decide(&ws, &i, &on()), SweepAction::Stay, "{i:?}");
        }
    }

    #[test]
    fn return_off_ends_the_run_wake_once_the_run_is_done() {
        let keep_awake = SleepSettings {
            return_after_run: false,
            ..on()
        };
        let ws = run_woken(SleepReason::Auto);
        assert_eq!(
            decide(&ws, &finished_run(), &keep_awake),
            SweepAction::EndRunWake
        );
        // Not before the run has happened.
        let early = SweepInputs {
            run_finished: false,
            ..finished_run()
        };
        assert_eq!(decide(&ws, &early, &keep_awake), SweepAction::Stay);
    }

    #[test]
    fn run_woken_workspace_is_never_auto_slept() {
        // Even when it is idle and every idle rule passes, a run-woken
        // workspace whose run hasn't happened stays; it never takes the
        // Auto path that would overwrite its original reason.
        let ws = run_woken(SleepReason::User);
        assert_eq!(decide(&ws, &eligible(), &on()), SweepAction::Stay);
    }

    // ----- tracker -----

    fn t(min: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-17T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + chrono::Duration::minutes(min)
    }

    fn sessions() -> std::array::IntoIter<&'static str, 1> {
        ["s1"].into_iter()
    }

    #[test]
    fn turn_ended_away_from_the_workspace_is_unseen_until_opened() {
        let tr = ActivityTracker::new(t(0));
        tr.selection_changed(Some("other"), t(1));
        tr.turn_started("s1");
        assert!(tr.snapshot().turn_open(sessions()));
        tr.turn_ended("s1", t(2));
        let snap = tr.snapshot();
        assert!(!snap.turn_open(sessions()));
        assert!(snap.unseen_result("w1", sessions()));

        tr.selection_changed(Some("w1"), t(3));
        assert!(!tr.snapshot().unseen_result("w1", sessions()));
        tr.selection_changed(None, t(4));
        assert!(!tr.snapshot().unseen_result("w1", sessions()));
    }

    #[test]
    fn turn_ended_while_open_is_seen() {
        let tr = ActivityTracker::new(t(0));
        tr.selection_changed(Some("w1"), t(1));
        tr.turn_ended("s1", t(2));
        assert!(!tr.snapshot().unseen_result("w1", sessions()));
        tr.selection_changed(Some("other"), t(3));
        assert!(!tr.snapshot().unseen_result("w1", sessions()));
    }

    #[test]
    fn manual_mark_unread_holds_until_opened() {
        let tr = ActivityTracker::new(t(0));
        tr.mark_unread("w1");
        assert!(tr.snapshot().unseen_result("w1", std::iter::empty()));
        tr.selection_changed(Some("w1"), t(1));
        assert!(!tr.snapshot().unseen_result("w1", std::iter::empty()));
    }

    #[test]
    fn run_finished_needs_a_turn_end_after_the_wake_or_a_restart() {
        let tr = ActivityTracker::new(t(0));
        let marker = t(5).to_rfc3339();
        tr.turn_ended("s1", t(4));
        assert!(!tr.snapshot().run_finished(&marker, sessions(), t(7)));
        tr.turn_ended("s1", t(6));
        assert!(tr.snapshot().run_finished(&marker, sessions(), t(7)));

        // A wake from before this process started: the run is gone.
        let fresh = ActivityTracker::new(t(0)).snapshot();
        let old = t(-5).to_rfc3339();
        assert!(fresh.run_finished(&old, std::iter::empty(), t(1)));
        assert!(fresh.run_finished("garbage", std::iter::empty(), t(1)));
    }

    /// Woken early (up to the longest wake-early before the fire), with no
    /// turn yet: the run is not over, so the workspace is neither returned
    /// to sleep nor given up on, including right after launch.
    #[test]
    fn early_woken_workspace_waits_for_its_run() {
        let max_early =
            chrono::Duration::minutes(i64::from(crate::sleep_settings::MAX_WAKE_EARLY_MINUTES));
        let ws = run_woken(SleepReason::Auto);
        let keep_awake = SleepSettings {
            return_after_run: false,
            ..on()
        };
        // Launch at t(0); the scheduler wakes it early a second later.
        let tr = ActivityTracker::new(t(0));
        let woke = t(0) + chrono::Duration::seconds(1);
        let marker = woke.to_rfc3339();
        // A turn of an earlier run, ended before the wake, doesn't count.
        tr.turn_ended("s1", t(0));
        let snap = tr.snapshot();
        for now in [
            woke + chrono::Duration::seconds(30),
            woke + max_early,
            // Through the fire and a slow dispatch, up to the give-up.
            woke + chrono::Duration::from_std(RUN_WAKE_GIVE_UP).unwrap()
                - chrono::Duration::seconds(1),
        ] {
            let i = SweepInputs {
                run_finished: snap.run_finished(&marker, sessions(), now),
                idle_for: snap.idle_for("w1", sessions(), None, now),
                ..finished_run()
            };
            assert!(!i.run_finished, "{now}");
            assert_eq!(decide(&ws, &i, &on()), SweepAction::Stay, "{now}");
            assert_eq!(decide(&ws, &i, &keep_awake), SweepAction::Stay, "{now}");
        }
        // Once its turn ends, it goes back.
        tr.turn_ended("s1", woke + max_early + chrono::Duration::minutes(1));
        let now = woke + max_early + chrono::Duration::minutes(5);
        let snap = tr.snapshot();
        let i = SweepInputs {
            run_finished: snap.run_finished(&marker, sessions(), now),
            idle_for: snap.idle_for("w1", sessions(), None, now),
            ..finished_run()
        };
        assert_eq!(decide(&ws, &i, &on()), SweepAction::ReturnToSleep);
    }

    #[test]
    fn run_wake_with_no_turn_gives_up_after_a_while() {
        // Woken early, then the task was paused: no turn ever ends.
        let snap = ActivityTracker::new(t(0)).snapshot();
        let marker = t(1).to_rfc3339();
        assert!(!snap.run_finished(&marker, std::iter::empty(), t(15)));
        assert!(snap.run_finished(&marker, std::iter::empty(), t(16)));
    }

    #[test]
    fn idle_since_is_the_latest_activity_floored_at_process_start() {
        let tr = ActivityTracker::new(t(0));
        let snap = tr.snapshot();
        assert_eq!(
            snap.idle_for("w1", sessions(), None, t(10)),
            Duration::from_secs(600)
        );
        // Activity from before this process started (history seeded at
        // launch) doesn't make it look idle for longer than the app ran.
        assert_eq!(
            snap.idle_for("w1", sessions(), Some(t(-60)), t(10)),
            Duration::from_secs(600)
        );
        tr.turn_ended("s1", t(8));
        tr.selection_changed(Some("w1"), t(4));
        tr.selection_changed(None, t(9));
        assert_eq!(
            tr.snapshot().idle_for("w1", sessions(), Some(t(2)), t(10)),
            Duration::from_secs(60)
        );
    }

    #[test]
    fn overlapping_turns_keep_the_session_busy_until_both_end() {
        let tr = ActivityTracker::new(t(0));
        tr.turn_started("s1");
        tr.turn_started("s1");
        tr.turn_ended("s1", t(1));
        assert!(tr.snapshot().turn_open(sessions()));
        tr.turn_ended("s1", t(2));
        assert!(!tr.snapshot().turn_open(sessions()));
    }
}
