//! The scheduler's firing loop and Run now: `start_scheduler`,
//! `run_due_tasks_once`, `mark_and_dispatch_due_task`, `dispatch_task_prompt`
//! and `run_scheduled_routine`.
//!
//! The loop sleeps until the next stored fire time (250 ms to 60 s), or
//! until [`wake`] says the task set changed. Each pass pauses due tasks whose
//! workspace went away, claims every due task with the core's conditional
//! `mark_agent_scheduled_task_fired` (which also computes the next cron fire,
//! so two app instances on one database never double-fire), sends its prompt
//! as a real agent turn, and records the run (plus the failure streak or a
//! terminal disable).
//!
//! A fire never overlaps the task's own previous
//! run (or a turn already running in a reused session). A recurring cron
//! records the fire as skipped and moves on to its next slot; a one-shot
//! (a wakeup, or a non-recurring cron) stays due and is retried every
//! [`DEFER_RETRY`] until the session is free, so it is never lost.
//!
//! The side effects (creating a workspace, starting a turn, telling the UI)
//! sit behind [`Fire`], so tests drive the loop against a tempdir database
//! without spawning an agent.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};
use claudette::db::Database;
use claudette::model::ChatSession;
use claudette::scheduling::{ScheduledTask, ScheduledTaskKind, cron_to_human};

use super::agent_runtime::{BackendGates, backend_lists_model};
use super::scheduler::SchedUpdate;
use super::turn::{SendExtras, TurnOptions};
use super::{Event, Worker};

/// How long a deferred one-shot waits before the next attempt.
pub const DEFER_RETRY: Duration = Duration::from_secs(5);
/// What a skipped recurring fire records as its run error.
pub const SKIPPED_BUSY: &str = "Skipped: the previous run is still in progress";
/// Run now's refusal while the task's previous run is still going.
pub const RUN_NOW_BUSY: &str = "This task's previous run is still in progress";

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Re-read the next fire time now (`notify_schedules_changed`). Call after
/// every create, edit, pause, resume or delete.
pub fn wake() {
    WAKE.notify_one();
}

// ------------------------------------------------------------------- seam

/// One scheduled prompt, ready to send.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledTurn {
    pub task_id: String,
    pub workspace_id: String,
    pub chat_session_id: String,
    pub prompt: String,
    pub options: TurnOptions,
}

/// Everything a fire does outside the database.
#[allow(async_fn_in_trait)]
pub trait Fire: Send + Sync {
    /// A turn is running in this chat session.
    fn session_busy(&self, chat_session_id: &str) -> bool;
    /// Allocate a workspace (worktree + default session) in `repo_id`.
    /// `Ok((workspace_id, default_session_id))`.
    async fn create_workspace(
        &self,
        repo_id: &str,
        inputs: Option<HashMap<String, String>>,
    ) -> Result<(String, String), String>;
    /// Tear down a workspace a failed fire created.
    async fn discard_workspace(&self, workspace_id: &str);
    /// Send the prompt. Resolves once the agent accepted the turn (or
    /// refused it); the turn itself keeps streaming in the background.
    async fn start_turn(&self, turn: ScheduledTurn) -> Result<(), String>;
    /// A fresh session took a fire: show its tab.
    fn session_added(&self, session: ChatSession);
    /// Tasks or runs changed: the scheduler page re-reads.
    fn changed(&self);
}

/// Task ids whose fire is being dispatched (between claiming the task and
/// the agent accepting the turn, when `session_busy` takes over).
#[derive(Default)]
pub struct Runner {
    inflight: Mutex<HashSet<String>>,
    /// Most recently dispatched live chat session per task id, so an arbitrary
    /// number of `skipped_busy` run rows can never push the active session out
    /// of the overlap check window.
    active_sessions: Mutex<HashMap<String, String>>,
}

/// Releases a task's in-flight claim when the dispatch ends.
struct Claim<'a> {
    runner: &'a Runner,
    task_id: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = self.runner.inflight.lock() {
            set.remove(&self.task_id);
        }
    }
}

impl Runner {
    /// The live app's runner.
    pub fn global() -> &'static Runner {
        static RUNNER: OnceLock<Runner> = OnceLock::new();
        RUNNER.get_or_init(Runner::default)
    }

    fn claim(&self, task_id: &str) -> Option<Claim<'_>> {
        let mut set = self.inflight.lock().ok()?;
        set.insert(task_id.to_string()).then(|| Claim {
            runner: self,
            task_id: task_id.to_string(),
        })
    }

    fn is_inflight(&self, task_id: &str) -> bool {
        self.inflight
            .lock()
            .map(|s| s.contains(task_id))
            .unwrap_or(false)
    }

    fn record_active_session(&self, task_id: &str, chat_session_id: &str) {
        if let Ok(mut map) = self.active_sessions.lock() {
            map.insert(task_id.to_string(), chat_session_id.to_string());
        }
    }

    fn active_session(&self, task_id: &str) -> Option<String> {
        self.active_sessions.lock().ok()?.get(task_id).cloned()
    }

    fn clear_active_session(&self, task_id: &str, expected: &str) {
        if let Ok(mut map) = self.active_sessions.lock()
            && map.get(task_id).map(String::as_str) == Some(expected)
        {
            map.remove(task_id);
        }
    }
}

// --------------------------------------------------------------- pure bits

/// `build_dispatch_prompt`: the task's prompt behind a header naming the
/// fire, so the agent knows it was woken by a schedule.
pub fn build_dispatch_prompt(task: &ScheduledTask, source: &str) -> String {
    let label = match task.kind {
        ScheduledTaskKind::Wakeup => "Scheduled wakeup fired",
        ScheduledTaskKind::Cron => "Scheduled routine fired",
    };
    let mut prompt = format!("{label} ({source}).");
    if let Some(name) = task.name.as_deref().filter(|s| !s.trim().is_empty()) {
        prompt.push_str(&format!("\nName: {name}"));
    }
    if let Some(reason) = task.reason.as_deref().filter(|s| !s.trim().is_empty()) {
        prompt.push_str(&format!("\nReason: {reason}"));
    }
    if let Some(cron) = task.cron_expr.as_deref() {
        prompt.push_str(&format!("\nSchedule: {cron} ({})", cron_to_human(cron)));
    }
    prompt.push_str("\n\n");
    prompt.push_str(&task.prompt);
    prompt
}

/// `is_terminal_scheduled_task_error`: failures no retry can fix, which
/// disable the task instead of growing its failure streak.
pub fn is_terminal_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("workspace has no worktree")
        || error.contains("workspace not found")
        || error.contains("chat session not found")
        || error.contains("repository not found")
        || error.contains("missing value for required input")
}

/// The sleep until the next pass: the next stored fire, clamped to
/// 250 ms – 60 s, and at least [`DEFER_RETRY`] while a one-shot waits.
/// (A deferred one-shot retries sooner than the 60 s ceiling.)
pub fn next_wait(next_fire: Option<&str>, now: DateTime<Utc>, deferred: bool) -> Duration {
    let wait = next_fire
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|dt| dt.with_timezone(&Utc))
        // A fire already past (a deferred one-shot) retries at the floor.
        .map(|dt| (dt - now).to_std().unwrap_or_default())
        .unwrap_or(Duration::from_secs(60))
        .clamp(Duration::from_millis(250), Duration::from_secs(60));
    if deferred {
        wait.max(DEFER_RETRY)
    } else {
        wait
    }
}

pub(super) fn always_on_alt(kind: AgentBackendKind) -> bool {
    matches!(
        kind,
        AgentBackendKind::CodexNative | AgentBackendKind::Antigravity
    )
}

fn first_model(b: &AgentBackendConfig) -> Option<String> {
    b.default_model.clone().or_else(|| {
        b.discovered_models
            .first()
            .or_else(|| b.manual_models.first())
            .map(|m| m.id.clone())
    })
}

/// `resolve_backend_request_defaults`: the backend and model a scheduled
/// send runs on when the task pinned neither (or only the backend).
pub fn request_defaults(
    backends: &[AgentBackendConfig],
    gates: BackendGates,
    default_backend: Option<&str>,
    default_model: Option<&str>,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<(Option<String>, Option<String>), String> {
    let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let (backend_id, model) = (clean(backend_id), clean(model));
    let default_model = clean(default_model);
    if model.is_some() {
        return Ok((backend_id, model));
    }
    let alias = |id: &str| match id {
        "experimental-codex" | "codex-subscription" => "codex".to_string(),
        other => other.to_string(),
    };
    if let Some(id) = backend_id.as_deref() {
        let id = alias(id);
        let b = backends
            .iter()
            .find(|b| b.id == id)
            .ok_or_else(|| format!("Unknown backend `{id}`"))?;
        if !gates.alternative && !always_on_alt(b.kind) {
            return Ok((backend_id, None));
        }
        let model = (b.kind != AgentBackendKind::Anthropic)
            .then(|| first_model(b))
            .flatten();
        return Ok((Some(b.id.clone()), model));
    }
    let default_id = alias(&clean(default_backend).unwrap_or_else(|| "anthropic".into()));
    let Some(b) = backends.iter().find(|b| b.id == default_id) else {
        return Ok((None, default_model));
    };
    if b.kind == AgentBackendKind::Anthropic {
        return Ok((Some(b.id.clone()), default_model));
    }
    if !gates.alternative && !always_on_alt(b.kind) {
        return Ok((None, default_model));
    }
    // A stored Antigravity default with its switch off falls back to
    // Claude Code; its model goes too, or inference would route back.
    if b.kind == AgentBackendKind::Antigravity && !gates.antigravity {
        let model = default_model.filter(|m| !backend_lists_model(b, m));
        return Ok((None, model));
    }
    let model = default_model
        .filter(|m| backend_lists_model(b, m))
        .or_else(|| first_model(b));
    Ok((Some(b.id.clone()), model))
}

/// The composer options a scheduled send uses: the task's pinned backend
/// and model (or the defaults), `full` permissions and no plan mode. The
/// factory reviewer cap still
/// applies inside the turn (`turn::prepare`).
pub fn scheduled_options(db: &Database, task: &ScheduledTask) -> Result<TurnOptions, String> {
    let (backends, gates) = super::chat_ops::read_backends(db);
    let get = |k: &str| db.get_app_setting(k).ok().flatten();
    let (backend_id, model) = request_defaults(
        &backends,
        gates,
        get("default_agent_backend").as_deref(),
        get("default_model").as_deref(),
        task.backend_id.as_deref(),
        task.model.as_deref(),
    )?;
    Ok(TurnOptions {
        model,
        backend_id,
        effort: None,
        plan_mode: false,
        thinking: false,
        fast: false,
        permission_level: "full".to_string(),
        chrome: false,
        disable_1m_context: false,
    })
}

// ------------------------------------------------------------------ firing

fn open(db_path: &Path) -> Result<Database, String> {
    Database::open(db_path).map_err(|e| e.to_string())
}

/// Whether the task's previous run (or a turn in its reused session) is
/// still going. Fails closed on DB lookup errors so overlap is never caused
/// by a transient read failure.
pub fn task_busy<F: Fire>(db: &Database, runner: &Runner, fire: &F, task: &ScheduledTask) -> bool {
    if runner.is_inflight(&task.id) {
        return true;
    }
    if let Some(sid) = runner.active_session(&task.id) {
        if fire.session_busy(&sid) {
            return true;
        }
        runner.clear_active_session(&task.id, &sid);
    }
    let session = if task.create_new_session || task.create_new_workspace {
        // Fallback across restarts / tests: scan generously and fail closed on
        // DB error so consecutive `skipped_busy` rows cannot mask an active run.
        match db.list_agent_scheduled_task_runs(Some(&task.id), 1000) {
            Ok(runs) => runs.into_iter().find_map(|run| run.chat_session_id),
            Err(_) => return true,
        }
    } else {
        task.chat_session_id.clone()
    };
    session.is_some_and(|sid| fire.session_busy(&sid))
}

/// `dispatch_task_prompt_inner`: send one fire and say which workspace and
/// session took it (`None` when it failed before one did).
async fn dispatch_inner<F: Fire>(
    db_path: &Path,
    fire: &F,
    task: &ScheduledTask,
    source: &str,
) -> (Option<String>, Option<String>, Result<(), String>) {
    let prompt = build_dispatch_prompt(task, source);
    let options = match open(db_path).and_then(|db| scheduled_options(&db, task)) {
        Ok(o) => o,
        Err(e) => return (task.workspace_id.clone(), None, Err(e)),
    };
    let turn = |workspace_id: &str, chat_session_id: &str| ScheduledTurn {
        task_id: task.id.clone(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        prompt: prompt.clone(),
        options: options.clone(),
    };
    if task.create_new_workspace {
        let repo = match open(db_path).and_then(|db| {
            db.get_repository(&task.repository_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Repository not found".to_string())
        }) {
            Ok(r) => r,
            Err(e) => return (None, None, Err(e)),
        };
        let inputs = super::scheduler::default_repository_inputs(&repo);
        let (ws, sid) = match fire.create_workspace(&task.repository_id, inputs).await {
            Ok(created) => created,
            Err(e) => return (None, None, Err(e)),
        };
        let result = fire.start_turn(turn(&ws, &sid)).await;
        if result.is_err() {
            // Never started: don't let a failing cron accrete blank worktrees.
            fire.discard_workspace(&ws).await;
            return (None, None, result);
        }
        (Some(ws), Some(sid), result)
    } else if task.create_new_session {
        let Some(ws) = task.workspace_id.clone() else {
            let e = "scheduled task has no target workspace".to_string();
            return (None, None, Err(e));
        };
        let session = match open(db_path)
            .and_then(|db| db.create_chat_session(&ws).map_err(|e| e.to_string()))
        {
            Ok(s) => s,
            Err(e) => return (Some(ws), None, Err(e)),
        };
        let sid = session.id.clone();
        let result = fire.start_turn(turn(&ws, &sid)).await;
        if result.is_err() {
            // Roll back the empty session so failures don't accrete tabs.
            if let Ok(db) = open(db_path) {
                let _ = db.archive_chat_session(&sid);
            }
            return (Some(ws), None, result);
        }
        fire.session_added(session);
        (Some(ws), Some(sid), result)
    } else {
        let Some(sid) = task.chat_session_id.clone() else {
            let e = "scheduled task has no target session".to_string();
            return (task.workspace_id.clone(), None, Err(e));
        };
        let ws = match task.workspace_id.clone() {
            Some(ws) => ws,
            None => match open(db_path).and_then(|db| {
                db.get_chat_session(&sid)
                    .map_err(|e| e.to_string())?
                    .map(|s| s.workspace_id)
                    .ok_or_else(|| "Chat session not found".to_string())
            }) {
                Ok(ws) => ws,
                Err(e) => return (None, None, Err(e)),
            },
        };
        let result = fire.start_turn(turn(&ws, &sid)).await;
        (Some(ws), Some(sid), result)
    }
}

/// `dispatch_task_prompt`: send one fire and record the run row.
async fn dispatch_tracking<F: Fire>(
    db_path: &Path,
    runner: Option<&Runner>,
    fire: &F,
    task: &ScheduledTask,
    source: &str,
) -> Result<(), String> {
    let (ws, sid, result) = dispatch_inner(db_path, fire, task, source).await;
    if result.is_ok()
        && let (Some(r), Some(cs)) = (runner, sid.as_deref())
    {
        r.record_active_session(&task.id, cs);
    }
    let recorded = open(db_path).and_then(|db| {
        db.record_agent_scheduled_task_run(
            &task.id,
            ws.as_deref(),
            sid.as_deref(),
            source,
            Utc::now(),
            result.as_ref().err().map(String::as_str),
        )
        .map_err(|e| e.to_string())
    });
    if let Err(e) = recorded {
        tracing::warn!(target: "claudette::scheduling", task_id = %task.id, error = %e,
            "failed to record scheduled task run");
    }
    result
}

/// What one pass did with a due task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Fired,
    Failed(String),
    /// A recurring fire skipped because the previous run is still going.
    Skipped,
    /// A one-shot left due until its session is free.
    Deferred,
    /// Another pass (or app instance) claimed it first.
    Raced,
}

/// `mark_and_dispatch_due_task`, plus the overlap rule.
async fn fire_due<F: Fire>(
    db_path: &Path,
    runner: &Runner,
    fire: &F,
    task: ScheduledTask,
    now: DateTime<Utc>,
) -> Outcome {
    let db = match open(db_path) {
        Ok(db) => db,
        Err(e) => return Outcome::Failed(e),
    };
    if task_busy(&db, runner, fire, &task) {
        let recurring = task.kind == ScheduledTaskKind::Cron && task.recurring;
        if !recurring {
            return Outcome::Deferred;
        }
        // Claim the slot (advancing to the next fire), then note the skip.
        if db.mark_agent_scheduled_task_fired(&task, now).unwrap_or(0) == 0 {
            return Outcome::Raced;
        }
        let ws = task.workspace_id.as_deref();
        let _ = db.record_agent_scheduled_task_run(
            &task.id,
            ws,
            None,
            "scheduled",
            now,
            Some(SKIPPED_BUSY),
        );
        fire.changed();
        return Outcome::Skipped;
    }
    let Some(_claim) = runner.claim(&task.id) else {
        return Outcome::Deferred;
    };
    match db.mark_agent_scheduled_task_fired(&task, now) {
        Ok(0) => return Outcome::Raced,
        Ok(_) => {}
        Err(e) => return Outcome::Failed(e.to_string()),
    }
    drop(db);
    let outcome = match dispatch_tracking(db_path, Some(runner), fire, &task, "scheduled").await {
        Ok(()) => Outcome::Fired,
        Err(err) => {
            if let Ok(db) = open(db_path) {
                let result = if is_terminal_error(&err) {
                    db.disable_agent_scheduled_task_after_failure(
                        &task.id,
                        Utc::now(),
                        "terminal_dispatch_error",
                        &err,
                    )
                } else {
                    db.record_agent_scheduled_task_failure(&task.id, Utc::now(), &err)
                };
                if let Err(e) = result {
                    tracing::warn!(target: "claudette::scheduling", task_id = %task.id,
                        error = %e, "failed to record scheduled task dispatch failure");
                }
            }
            Outcome::Failed(err)
        }
    };
    // After the failure bookkeeping, so the refresh sees both.
    fire.changed();
    outcome
}

/// `run_due_tasks_once`: one pass. Returns each due task's outcome and how
/// long to sleep before the next pass.
pub async fn run_due_once<F: Fire>(
    db_path: &Path,
    runner: &Runner,
    fire: &F,
    now: DateTime<Utc>,
) -> (Vec<(String, Outcome)>, Duration) {
    let due = match open(db_path) {
        Ok(db) => {
            match db.disable_due_agent_scheduled_tasks_without_worktrees(
                now,
                "workspace_unavailable",
                "Workspace is archived or has no worktree",
            ) {
                Ok(n) if n > 0 => {
                    tracing::info!(target: "claudette::scheduling", count = n,
                        "paused scheduled tasks for unavailable workspaces");
                    fire.changed();
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(target: "claudette::scheduling", error = %e,
                    "failed to pause scheduled tasks for unavailable workspaces"),
            }
            db.due_agent_scheduled_tasks(now).unwrap_or_else(|e| {
                tracing::warn!(target: "claudette::scheduling", error = %e,
                    "failed to load due scheduled tasks");
                Vec::new()
            })
        }
        Err(e) => {
            tracing::warn!(target: "claudette::scheduling", error = %e,
                "failed to open db for scheduler");
            return (Vec::new(), Duration::from_secs(60));
        }
    };
    let mut outcomes = Vec::with_capacity(due.len());
    for task in due {
        let id = task.id.clone();
        let outcome = fire_due(db_path, runner, fire, task, now).await;
        if let Outcome::Failed(e) = &outcome {
            tracing::warn!(target: "claudette::scheduling", task_id = %id, error = %e,
                "failed to fire scheduled task");
        }
        outcomes.push((id, outcome));
    }
    let deferred = outcomes.iter().any(|(_, o)| *o == Outcome::Deferred);
    let next = open(db_path)
        .ok()
        .and_then(|db| db.next_agent_schedule_fire_at().ok().flatten());
    (outcomes, next_wait(next.as_deref(), Utc::now(), deferred))
}

/// `run_scheduled_routine`: fire a task now (by id or name), whatever its
/// schedule, recording a `manual` run.
pub async fn run_now<F: Fire>(
    db_path: &Path,
    runner: &Runner,
    fire: &F,
    id: &str,
) -> Result<(), String> {
    let db = open(db_path)?;
    let task = db
        .list_agent_scheduled_tasks()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|t| t.id == id || t.name.as_deref() == Some(id))
        .ok_or_else(|| format!("scheduled routine not found: {id}"))?;
    if task_busy(&db, runner, fire, &task) {
        return Err(RUN_NOW_BUSY.to_string());
    }
    drop(db);
    let _claim = runner.claim(&task.id).ok_or(RUN_NOW_BUSY)?;
    dispatch_tracking(db_path, Some(runner), fire, &task, "manual").await
}

// -------------------------------------------------------------------- live

/// [`Fire`] over the running shell: real workspaces and agent turns.
pub struct Live(pub Worker);

impl Fire for Live {
    fn session_busy(&self, chat_session_id: &str) -> bool {
        self.0
            .running
            .lock()
            .map(|r| r.contains_key(chat_session_id))
            .unwrap_or(false)
    }

    async fn create_workspace(
        &self,
        repo_id: &str,
        inputs: Option<HashMap<String, String>>,
    ) -> Result<(String, String), String> {
        // Shown in the sidebar without being selected (a background fire).
        let announce = |w: &Worker, ws: &claudette::model::Workspace, sid: &str| {
            emit(
                w,
                SchedUpdate::WorkspaceAdded {
                    workspace: Box::new(ws.clone()),
                    default_session_id: sid.to_string(),
                },
            )
        };
        let (repo, name) = (repo_id.to_string(), String::new());
        let out = super::data::create_workspace_with(&self.0, repo, name, false, inputs, announce)
            .await?;
        let ws = out["workspace"]["id"].as_str().unwrap_or_default();
        let sid = out["default_session_id"].as_str().unwrap_or_default();
        if ws.is_empty() || sid.is_empty() {
            return Err("Workspace creation returned no default session".to_string());
        }
        Ok((ws.to_string(), sid.to_string()))
    }

    async fn discard_workspace(&self, workspace_id: &str) {
        let cmd = super::lifecycle::LifecycleCmd::Delete {
            workspace_id: workspace_id.to_string(),
        };
        super::lifecycle::dispatch(&self.0, cmd).await;
    }

    async fn start_turn(&self, turn: ScheduledTurn) -> Result<(), String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let w = self.0.clone();
        crate::backend::spawn_detached(async move {
            let extras = SendExtras {
                scheduled_task_id: Some(turn.task_id),
                started: Some(tx),
                ..SendExtras::default()
            };
            super::turn::send_message_with(
                &w,
                turn.workspace_id,
                turn.chat_session_id,
                turn.prompt,
                turn.options,
                Vec::new(),
                extras,
            )
            .await;
        });
        rx.await
            .unwrap_or_else(|_| Err("The agent turn ended before it started".to_string()))
    }

    fn session_added(&self, session: ChatSession) {
        emit(&self.0, SchedUpdate::SessionAdded(Box::new(session)));
    }

    fn changed(&self) {
        emit(&self.0, SchedUpdate::Fired);
    }
}

fn emit(w: &Worker, u: SchedUpdate) {
    w.emitter.emit(Event::Scheduler(Box::new(u)));
}

/// `start_scheduler`: the background loop, for the life of the runtime.
pub async fn run_loop(w: Worker) {
    let live = Live(w);
    loop {
        let db_path = live.0.db_path.clone();
        let (_, wait) = run_due_once(&db_path, Runner::global(), &live, Utc::now()).await;
        tokio::select! {
            _ = WAKE.notified() => {}
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// Run now from the page: fire, then refresh with the outcome.
pub async fn run_now_live(w: &Worker, id: String) {
    let live = Live(w.clone());
    let result = run_now(&w.db_path, Runner::global(), &live, &id).await;
    let error = result.err();
    if let Some(e) = &error {
        w.emitter.toast(super::ToastKind::Error, e.clone());
    }
    emit(
        w,
        SchedUpdate::Changed {
            id: Some(id),
            error,
        },
    );
}

#[cfg(test)]
#[path = "scheduler_runner_tests.rs"]
mod tests;
