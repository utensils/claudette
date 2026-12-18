//! The auto-sleep sweep: puts idle workspaces to sleep and returns
//! run-woken ones to sleep after their run, using the rules in
//! `claudette::ops::auto_sleep::decide`. This module only gathers the
//! inputs from the app's state and applies the decision.
//!
//! Cost per tick (every [`SWEEP_EVERY`]) when auto-sleep is off and no
//! workspace is awake for a run: one database open and one query
//! ([`Database::auto_sleep_gate`]); nothing else.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use chrono::Utc;
use tauri::{AppHandle, Manager};

use claudette::db::Database;
use claudette::model::Workspace;
use claudette::ops::auto_sleep::{ActivityTracker, SweepAction, SweepInputs, decide};
use claudette::ops::{run_wake, workspace_sleep};
use claudette::sleep_settings::SleepSettings;

use crate::commands::workspace_sleep::{
    take_workspace_sessions, teardown_slept_workspace, worktree_path_of,
};
use crate::ops_hooks::TauriHooks;
use crate::state::{AgentSessionState, AppState};

/// How often the sweep runs. Idle times are in minutes, and a return to
/// sleep a few seconds after the user leaves a workspace is fine.
const SWEEP_EVERY: Duration = Duration::from_secs(30);

/// Turn and viewing history for the sweep. A process global so the chat
/// stream paths can record turns without an `AppHandle`.
pub(crate) static ACTIVITY: LazyLock<ActivityTracker> = LazyLock::new(ActivityTracker::default);

/// A running chat turn. Records the turn's start now and its end when
/// dropped, so every way a turn observer goes away (finished, or dropped
/// on an early return) ends the turn. Held by the factory `TurnObserver`,
/// which every chat stream path creates per turn.
#[derive(Debug)]
pub(crate) struct OpenTurn(String);

impl OpenTurn {
    pub(crate) fn begin(chat_session_id: &str) -> Self {
        ACTIVITY.turn_started(chat_session_id);
        Self(chat_session_id.to_string())
    }
}

impl Drop for OpenTurn {
    fn drop(&mut self) {
        ACTIVITY.turn_ended(&self.0, Utc::now());
    }
}

/// Start the sweep next to the scheduler. The first sweep runs one period
/// after launch, so the UI has reported its restored selection by then.
pub(crate) fn start(app: AppHandle) {
    stamp_process_start();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(SWEEP_EVERY).await;
            sweep_once(&app).await;
        }
    });
}

/// Create the tracker now, so its `started_at` is (close to) process start
/// and before the scheduler can run-wake anything. A run wake older than
/// `started_at` counts as finished; were the tracker created lazily at its
/// first use, an early wake at launch would look like one from before the
/// restart and go straight back to sleep.
fn stamp_process_start() -> chrono::DateTime<Utc> {
    LazyLock::force(&ACTIVITY).started_at()
}

/// What the database says, read in one go (a `Database` can't be held
/// across an await).
struct DbView {
    settings: SleepSettings,
    workspaces: Vec<Workspace>,
    waiting: HashSet<String>,
    child_runs: HashSet<String>,
    /// Chat sessions the tracker knows, mapped to their workspace.
    tracked_sessions: HashMap<String, String>,
}

fn read_db(state: &AppState, tracked: &[String]) -> Result<Option<DbView>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    if !db.auto_sleep_gate().map_err(|e| e.to_string())?.has_work() {
        return Ok(None);
    }
    let settings = SleepSettings::load(&db);
    let workspaces: Vec<Workspace> = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|w| !w.sleeping && w.status == claudette::model::WorkspaceStatus::Active)
        .collect();
    if workspaces.is_empty() {
        return Ok(None);
    }
    let waiting = if settings.auto_sleep_enabled && settings.only_when_waiting {
        db.workspaces_waiting_on_schedule()
            .map_err(|e| e.to_string())?
    } else {
        HashSet::new()
    };
    Ok(Some(DbView {
        settings,
        workspaces,
        waiting,
        child_runs: db
            .workspaces_with_running_child_runs()
            .map_err(|e| e.to_string())?,
        tracked_sessions: db
            .chat_session_workspaces(tracked.iter().map(String::as_str))
            .map_err(|e| e.to_string())?,
    }))
}

/// In-memory facts about each workspace's agents.
#[derive(Default)]
struct AgentView {
    sessions: HashMap<String, Vec<String>>,
    busy: HashSet<String>,
    pending: HashSet<String>,
}

pub(crate) fn session_busy(s: &AgentSessionState) -> bool {
    s.active_pid.is_some() || !s.running_background_tasks.is_empty() || s.background_wake_active
}

pub(crate) fn session_pending(s: &AgentSessionState) -> bool {
    s.needs_attention || s.attention_kind.is_some() || !s.pending_permissions.is_empty()
}

async fn sweep_once(app: &AppHandle) {
    let state = app.state::<AppState>();
    let gathered = Instant::now();
    let snapshot = ACTIVITY.snapshot();
    let tracked: Vec<String> = snapshot.known_sessions().map(str::to_string).collect();
    let view = match read_db(&state, &tracked) {
        Ok(Some(view)) => view,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(target: "claudette::workspace", %error, "auto-sleep sweep failed to read the database");
            return;
        }
    };

    let mut agents_view = AgentView::default();
    {
        let agents = state.agents.read().await;
        for (sid, s) in agents.iter() {
            agents_view
                .sessions
                .entry(s.workspace_id.clone())
                .or_default()
                .push(sid.clone());
            if session_busy(s) {
                agents_view.busy.insert(s.workspace_id.clone());
            }
            if session_pending(s) {
                agents_view.pending.insert(s.workspace_id.clone());
            }
        }
        for reply in state.mcp_pending_replies.read().await.values() {
            if let Some(s) = agents.get(&reply.chat_session_id) {
                agents_view.pending.insert(s.workspace_id.clone());
            }
        }
    }
    for (sid, ws) in &view.tracked_sessions {
        let list = agents_view.sessions.entry(ws.clone()).or_default();
        if !list.contains(sid) {
            list.push(sid.clone());
        }
    }

    let terminal_busy: HashSet<String> = state
        .ptys
        .read()
        .await
        .values()
        .filter(|h| {
            h.foreground_busy
                .as_ref()
                .is_none_or(|b| b.load(Ordering::Relaxed))
        })
        .map(|h| h.workspace_id.clone())
        .collect();
    let selected = state.selected_workspace_id.read().await.clone();
    let now = Utc::now();
    let activity: HashMap<String, chrono::DateTime<Utc>> = state
        .workspace_activity
        .read()
        .await
        .iter()
        .filter_map(|(id, at)| {
            chrono::Duration::from_std(at.elapsed())
                .ok()
                .map(|ago| (id.clone(), now - ago))
        })
        .collect();

    let no_sessions = Vec::new();
    for ws in &view.workspaces {
        let sessions = agents_view.sessions.get(&ws.id).unwrap_or(&no_sessions);
        let iter = || sessions.iter().map(String::as_str);
        let inputs = SweepInputs {
            // Rows come from this machine's database; remote workspaces
            // are never in it.
            is_local: true,
            selected: selected.as_deref() == Some(ws.id.as_str()),
            agent_busy: agents_view.busy.contains(&ws.id)
                || view.child_runs.contains(&ws.id)
                || snapshot.turn_open(iter()),
            input_pending: agents_view.pending.contains(&ws.id),
            unseen_result: snapshot.unseen_result(&ws.id, iter()),
            terminal_busy: terminal_busy.contains(&ws.id),
            idle_for: snapshot.idle_for(&ws.id, iter(), activity.get(&ws.id).copied(), now),
            waiting_on_schedule: view.waiting.contains(&ws.id),
            run_finished: ws
                .woken_for_run_at
                .as_deref()
                .is_some_and(|m| snapshot.run_finished(m, iter(), now)),
        };
        let action = decide(ws, &inputs, &view.settings);
        if action != SweepAction::Stay
            && let Err(error) = apply(app, &state, &ws.id, sessions, action, gathered).await
        {
            tracing::warn!(
                target: "claudette::workspace",
                workspace_id = %ws.id,
                ?action,
                %error,
                "auto-sleep failed"
            );
        }
    }
}

/// The in-memory rules again, just before a sleep, under the agents write
/// lock: the workspace isn't open, no session of it is busy or waiting on
/// the user, no turn is open or unseen, and nothing touched it since the
/// sweep gathered its inputs at `gathered`. The last check catches a send
/// in flight: `send_chat_message` stamps `workspace_activity` before it
/// wakes the workspace or registers its agent.
fn still_eligible(
    id: &str,
    selected: Option<&str>,
    agents: &HashMap<String, AgentSessionState>,
    sessions: &[String],
    snapshot: &claudette::ops::auto_sleep::ActivitySnapshot,
    last_activity: Option<Instant>,
    gathered: Instant,
) -> bool {
    if selected == Some(id) || last_activity.is_some_and(|at| at >= gathered) {
        return false;
    }
    if agents
        .values()
        .any(|s| s.workspace_id == id && (session_busy(s) || session_pending(s)))
    {
        return false;
    }
    let mut ids: Vec<&str> = sessions.iter().map(String::as_str).collect();
    ids.extend(
        agents
            .iter()
            .filter(|(_, s)| s.workspace_id == id)
            .map(|(k, _)| k.as_str()),
    );
    !snapshot.turn_open(ids.iter().copied()) && !snapshot.unseen_result(id, ids.iter().copied())
}

/// Carry out one decision. A sleep re-checks the in-memory rules under the
/// agents write lock ([`still_eligible`]) and writes the flag under it, so
/// a turn that started since the gather isn't killed by the teardown.
async fn apply(
    app: &AppHandle,
    state: &AppState,
    id: &str,
    sessions: &[String],
    action: SweepAction,
    gathered: Instant,
) -> Result<(), String> {
    if action == SweepAction::EndRunWake {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let hooks = TauriHooks::new(app.clone());
        if run_wake::end_run_wake(&db, hooks.as_ref(), &state.run_wake_opens, id)
            .map_err(|e| e.to_string())?
        {
            tracing::info!(target: "claudette::workspace", workspace_id = %id, "run wake ended; staying awake");
        }
        return Ok(());
    }

    let mut agents = state.agents.write().await;
    let selected = state.selected_workspace_id.read().await.clone();
    let last_activity = state.workspace_activity.read().await.get(id).copied();
    if !still_eligible(
        id,
        selected.as_deref(),
        &agents,
        sessions,
        &ACTIVITY.snapshot(),
        last_activity,
        gathered,
    ) {
        return Ok(());
    }

    let (slept, worktree_path) = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let hooks = TauriHooks::new(app.clone());
        let slept = match action {
            // An awake row without a run-wake marker can't gain one (only a
            // sleeping row is run-woken), so this never overwrites the
            // reason of a run-woken workspace.
            SweepAction::Sleep => {
                workspace_sleep::sleep(&db, hooks.as_ref(), id, claudette::model::SleepReason::Auto)
            }
            _ => run_wake::return_to_sleep(&db, hooks.as_ref(), &state.run_wake_opens, id),
        }
        .map_err(|e| e.to_string())?;
        let path = if slept {
            worktree_path_of(&db, id)?
        } else {
            None
        };
        (slept, path)
    };
    if !slept {
        return Ok(());
    }
    let removed = take_workspace_sessions(&mut agents, id);
    drop(agents);
    tracing::info!(target: "claudette::workspace", workspace_id = %id, ?action, "auto-sleep");
    teardown_slept_workspace(id, worktree_path.as_deref(), removed, app, state).await;
    // The scheduler may now have an early wake to plan for this workspace;
    // let it recompute its deadline instead of waiting out its tick.
    state.scheduler_notify.notify_one();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ClaudeRemoteControlStatus;
    use claudette::ops::auto_sleep::ActivityTracker;

    fn session(workspace_id: &str) -> AgentSessionState {
        AgentSessionState {
            workspace_id: workspace_id.into(),
            session_id: String::new(),
            turn_count: 0,
            active_pid: None,
            custom_instructions: None,
            needs_attention: false,
            attention_kind: None,
            attention_notification_sent: false,
            persistent_session: None,
            claude_remote_control: ClaudeRemoteControlStatus::disabled(),
            claude_remote_control_monitor_pid: None,
            local_user_message_uuids: Default::default(),
            mcp_config_dirty: false,
            session_plan_mode: false,
            session_allowed_tools: Vec::new(),
            session_fast_mode: false,
            session_disable_1m_context: false,
            session_backend_hash: String::new(),
            session_additional_dirs: Vec::new(),
            pending_permissions: HashMap::new(),
            running_background_tasks: Default::default(),
            background_wake_active: false,
            background_task_output_paths: HashMap::new(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    }

    /// Every chat stream path creates a factory `TurnObserver` per turn;
    /// it must mark the turn open until it is dropped, or the sweep can't
    /// see running turns, unseen results or finished runs.
    #[test]
    fn turn_observer_marks_the_turn_open_until_dropped() {
        let sid = format!("auto-sleep-test-{}", uuid::Uuid::new_v4());
        let before = Utc::now();
        let observer = crate::commands::factory::orchestrator::TurnObserver::for_session(&sid);
        assert!(ACTIVITY.snapshot().turn_open(std::iter::once(sid.as_str())));
        drop(observer);
        let snap = ACTIVITY.snapshot();
        assert!(!snap.turn_open(std::iter::once(sid.as_str())));
        // The end is recorded: it finishes a run woken before it.
        let marker = before.to_rfc3339();
        assert!(snap.run_finished(&marker, std::iter::once(sid.as_str()), Utc::now()));
    }

    /// A run wake made after `start` stamped the tracker is not "from
    /// before the restart": it isn't finished until a turn of it ends.
    #[test]
    fn run_wake_after_start_is_not_mistaken_for_a_stale_one() {
        let started = stamp_process_start();
        assert!(started <= Utc::now());
        let marker = Utc::now().to_rfc3339();
        assert!(
            !ACTIVITY
                .snapshot()
                .run_finished(&marker, std::iter::empty(), Utc::now())
        );
    }

    /// The tracker is stamped before the sweep and the scheduler start, so
    /// no run wake of this process can predate `started_at`.
    #[test]
    fn tracker_is_stamped_before_the_scheduler_runs() {
        let me = include_str!("auto_sleep.rs");
        let start = me.find("pub(crate) fn start(app: AppHandle) {").unwrap();
        let body = &me[start..];
        assert!(
            body.find("stamp_process_start();").unwrap()
                < body.find("tauri::async_runtime::spawn").unwrap()
        );
        let sched = include_str!("commands/scheduling.rs");
        let at = sched
            .find("pub fn start_scheduler(app: AppHandle) {")
            .unwrap();
        let body = &sched[at..];
        assert!(
            body.find("crate::auto_sleep::start(app.clone());").unwrap()
                < body.find("run_due_tasks_once").unwrap()
        );
    }

    struct Case {
        agents: HashMap<String, AgentSessionState>,
        tracker: ActivityTracker,
        selected: Option<&'static str>,
        last_activity: Option<Instant>,
        gathered: Instant,
    }

    impl Case {
        fn new() -> Self {
            let gathered = Instant::now();
            let mut agents = HashMap::new();
            agents.insert("s1".to_string(), session("w1"));
            agents.insert("other".to_string(), session("w2"));
            Self {
                agents,
                tracker: ActivityTracker::default(),
                selected: Some("w2"),
                last_activity: gathered.checked_sub(Duration::from_secs(60)),
                gathered,
            }
        }

        fn eligible(&self) -> bool {
            still_eligible(
                "w1",
                self.selected,
                &self.agents,
                &["s1".to_string()],
                &self.tracker.snapshot(),
                self.last_activity,
                self.gathered,
            )
        }
    }

    #[test]
    fn recheck_passes_when_nothing_changed() {
        assert!(Case::new().eligible());
    }

    #[test]
    fn recheck_fails_when_the_user_opened_it() {
        let mut c = Case::new();
        c.selected = Some("w1");
        assert!(!c.eligible());
    }

    #[test]
    fn recheck_fails_on_a_send_in_flight() {
        let mut c = Case::new();
        c.last_activity = Some(Instant::now());
        assert!(!c.eligible());
    }

    #[test]
    fn recheck_fails_when_a_turn_started() {
        let mut c = Case::new();
        c.agents.get_mut("s1").unwrap().active_pid = Some(42);
        assert!(!c.eligible());
        let c = Case::new();
        c.tracker.turn_started("s1");
        assert!(!c.eligible());
    }

    #[test]
    fn recheck_fails_when_the_agent_waits_on_the_user() {
        let mut c = Case::new();
        c.agents.get_mut("s1").unwrap().needs_attention = true;
        assert!(!c.eligible());
    }

    #[test]
    fn recheck_fails_on_an_unseen_result() {
        let c = Case::new();
        c.tracker.turn_ended("s1", Utc::now());
        assert!(!c.eligible());
        let c = Case::new();
        c.tracker.mark_unread("w1");
        assert!(!c.eligible());
    }

    #[test]
    fn other_workspaces_do_not_block() {
        let mut c = Case::new();
        c.agents.get_mut("other").unwrap().active_pid = Some(7);
        c.agents.get_mut("other").unwrap().needs_attention = true;
        assert!(c.eligible());
    }
}
