//! Loops & Schedules: reads and edits through `claudette::db::scheduling`,
//! `claudette::scheduling` and `claudette::scheduling_calendar`.
//!
//! The operations are (`list_scheduled_routines`,
//! `list_scheduled_task_runs`, `list_scheduled_calendar`,
//! `schedule_wakeup`, `create_cron_routine`, `update_scheduled_routine`,
//! `pause_scheduled_routine`, `resume_scheduled_routine`,
//! `delete_scheduled_routine`), on a fresh connection. The rules (what may be
//! edited, when a resumed task fires) live in the core. The sync functions
//! take a `&Database` so tests run them against a tempdir database.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use claudette::db::Database;
use claudette::model::{ChatMessage, ChatRole, Repository, RepositoryInputField, SessionStatus};
use claudette::scheduling::{
    ScheduleTarget, ScheduledTask, ScheduledTaskKind, ScheduledTaskRun, ScheduledTaskUpdate,
    cron_to_human, resume_fire_time,
};
use claudette::scheduling_calendar::{ScheduleCalendar, build_calendar, parse_range};

use super::{Event, ToastKind, Worker};

/// Cross-task runs the activity feed keeps (`RECENT_RUNS_LIMIT`).
pub const RECENT_RUNS_LIMIT: usize = 30;
/// Runs an expanded row's history shows (`RUN_HISTORY_LIMIT`).
pub const RUN_HISTORY_LIMIT: usize = 10;
/// Most runs one calendar range returns (`CALENDAR_RUNS_LIMIT`).
const CALENDAR_RUNS_LIMIT: usize = 5000;

/// A task as the page shows it (`ScheduledTaskView` + whether it ever ran).
#[derive(Debug, Clone)]
pub struct TaskView {
    pub task: ScheduledTask,
    pub human_schedule: Option<String>,
    /// Most recent fire, if any.
    pub last_run: Option<ScheduledTaskRun>,
    /// `has_agent_scheduled_task_runs`: a task that ran can't be edited.
    pub has_runs: bool,
}

/// One page load: every task, the activity feed, and session names for the
/// sessions tasks and runs point at (archived ones included).
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub tasks: Vec<TaskView>,
    pub recent_runs: Vec<ScheduledTaskRun>,
    pub sessions: HashMap<String, SessionInfo>,
}

/// A session a task or run points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub name: String,
    pub archived: bool,
}

/// What the create / edit modal submits, already resolved into a target.
#[derive(Debug, Clone, PartialEq)]
pub struct Submit {
    pub target: ScheduleTarget,
    pub kind: ScheduledTaskKind,
    pub name: Option<String>,
    pub prompt: String,
    /// Wakeups only.
    pub fire_at: Option<DateTime<Utc>>,
    /// Crons only.
    pub cron_expr: Option<String>,
    pub recurring: bool,
    pub backend_id: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone)]
pub enum SchedCmd {
    Load {
        request: u64,
    },
    /// Projected fires and recorded runs for `[from, to)` (RFC 3339).
    Calendar {
        request: u64,
        from: String,
        to: String,
    },
    /// An expanded row's run history.
    Runs {
        task_id: String,
    },
    /// The modal's session list for a workspace (non-archived).
    Sessions {
        workspace_id: String,
    },
    /// Create (`edit_id: None`) or edit a task.
    Save {
        edit_id: Option<String>,
        submit: Box<Submit>,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    /// Delete one task, or several ("Clear finished").
    Delete {
        ids: Vec<String>,
    },
    /// Fire a task now (`run_scheduled_routine`).
    RunNow {
        id: String,
    },
}

#[derive(Debug, Clone)]
pub enum SchedUpdate {
    Loaded {
        request: u64,
        result: Result<Box<Snapshot>, String>,
    },
    Calendar {
        request: u64,
        result: Result<Box<ScheduleCalendar>, String>,
    },
    Runs {
        task_id: String,
        runs: Vec<ScheduledTaskRun>,
    },
    Sessions {
        workspace_id: String,
        /// `(id, name)` in tab order.
        sessions: Vec<(String, String)>,
    },
    Saved {
        result: Result<(), String>,
    },
    /// A pause / resume / delete / Run now finished: re-read the page.
    Changed {
        id: Option<String>,
        error: Option<String>,
    },
    /// The firing loop fired, skipped or paused a task: re-read the page.
    Fired,
    /// A scheduled fire created this workspace (shown, not selected).
    WorkspaceAdded {
        workspace: Box<claudette::model::Workspace>,
        default_session_id: String,
    },
    /// A scheduled fire opened this session in an existing workspace.
    SessionAdded(Box<claudette::model::ChatSession>),
}

// ------------------------------------------------------------------ reads

pub fn task_view(db: &Database, task: ScheduledTask) -> TaskView {
    let last_run = db
        .list_agent_scheduled_task_runs(Some(&task.id), 1)
        .ok()
        .and_then(|runs| runs.into_iter().next());
    let has_runs = last_run.is_some()
        || db
            .has_agent_scheduled_task_runs(&task.id)
            .unwrap_or_default();
    TaskView {
        human_schedule: task.cron_expr.as_deref().map(cron_to_human),
        last_run,
        has_runs,
        task,
    }
}

pub fn load(db: &Database) -> Result<Snapshot, String> {
    let rows = db.list_agent_scheduled_tasks().map_err(|e| e.to_string())?;
    let tasks: Vec<TaskView> = rows.into_iter().map(|t| task_view(db, t)).collect();
    let recent_runs = db
        .list_agent_scheduled_task_runs(None, RECENT_RUNS_LIMIT)
        .map_err(|e| e.to_string())?;
    let mut workspaces: Vec<&str> = tasks
        .iter()
        .filter_map(|t| t.task.workspace_id.as_deref())
        .chain(
            tasks
                .iter()
                .filter_map(|t| t.last_run.as_ref()?.workspace_id.as_deref()),
        )
        .chain(recent_runs.iter().filter_map(|r| r.workspace_id.as_deref()))
        .collect();
    workspaces.sort_unstable();
    workspaces.dedup();
    let mut sessions = HashMap::new();
    for ws in workspaces {
        // Rows fall back to a short session id; not worth surfacing.
        if let Ok(list) = db.list_chat_sessions_for_workspace(ws, true) {
            sessions.extend(list.into_iter().map(|s| {
                let archived = s.status == SessionStatus::Archived;
                (
                    s.id,
                    SessionInfo {
                        name: s.name,
                        archived,
                    },
                )
            }));
        }
    }
    Ok(Snapshot {
        tasks,
        recent_runs,
        sessions,
    })
}

pub fn calendar(
    db: &Database,
    from: &str,
    to: &str,
    now: DateTime<Utc>,
) -> Result<ScheduleCalendar, String> {
    let (from, to) = parse_range(from, to)?;
    let tasks = db.list_agent_scheduled_tasks().map_err(|e| e.to_string())?;
    let runs = db
        .list_agent_scheduled_task_runs_between(from, to, CALENDAR_RUNS_LIMIT)
        .map_err(|e| e.to_string())?;
    Ok(build_calendar(&tasks, runs, from, to, now))
}

// ----------------------------------------------------------------- writes

/// `default_repository_inputs`: defaults for a repository's declared inputs,
/// so unattended workspace creation succeeds when every required field has one.
pub(crate) fn default_repository_inputs(repo: &Repository) -> Option<HashMap<String, String>> {
    let schema = repo.required_inputs.as_ref()?;
    if schema.is_empty() {
        return None;
    }
    let mut map = HashMap::new();
    for field in schema {
        match field {
            RepositoryInputField::Boolean { key, default, .. } => {
                map.insert(key.clone(), default.unwrap_or(false).to_string());
            }
            RepositoryInputField::String { key, default, .. } => {
                if let Some(v) = default {
                    map.insert(key.clone(), v.clone());
                }
            }
            RepositoryInputField::Number { key, default, .. } => {
                if let Some(v) = default {
                    map.insert(key.clone(), v.to_string());
                }
            }
        }
    }
    Some(map)
}

/// `validate_new_workspace_target`: fail at creation, not at fire time, when
/// the repository needs inputs that have no default.
pub(crate) fn validate_new_workspace_target(
    db: &Database,
    target: &ScheduleTarget,
) -> Result<(), String> {
    let ScheduleTarget::NewWorkspaceInRepository(repo_id) = target else {
        return Ok(());
    };
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Repository not found".to_string())?;
    let defaults = default_repository_inputs(&repo);
    claudette::ops::workspace::validate_repository_inputs(&repo, defaults.as_ref())?;
    Ok(())
}

/// `created_at` in Unix seconds, like every other app-written chat message.
fn now_secs() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}

/// `post_creation_note`: a system message in the target session saying the
/// task was scheduled. New-session / new-workspace tasks have nowhere to
/// post. Best-effort.
pub(crate) fn post_creation_note(db: &Database, task: &ScheduledTask) -> Option<ChatMessage> {
    let (Some(workspace_id), Some(chat_session_id)) = (
        task.workspace_id.as_deref(),
        task.chat_session_id.as_deref(),
    ) else {
        return None;
    };
    let content = match task.kind {
        ScheduledTaskKind::Wakeup => format!(
            "Scheduled wakeup for {}. Manage it from the scheduler (clock icon in the sidebar).",
            task.fire_at.as_deref().unwrap_or_default()
        ),
        ScheduledTaskKind::Cron => {
            let expr = task.cron_expr.as_deref().unwrap_or_default();
            format!(
                "Looping (`{expr}` — {}). Manage it from the scheduler (clock icon in the sidebar).",
                cron_to_human(expr)
            )
        }
    };
    let message = ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        role: ChatRole::System,
        content,
        cost_usd: None,
        duration_ms: None,
        created_at: now_secs(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
    };
    if let Err(e) = db.insert_chat_message(&message) {
        tracing::warn!(
            target: "claudette::egui",
            error = %e,
            "failed to persist schedule confirmation message"
        );
        return None;
    }
    Some(message)
}

/// `schedule_wakeup` / `create_cron_routine` (no `edit_id`) or
/// `update_scheduled_routine`.
pub fn save(db: &Database, edit_id: Option<&str>, s: &Submit) -> Result<ScheduledTask, String> {
    save_noting(db, edit_id, s).map(|(task, _)| task)
}

/// The task, and the confirmation a new one posted into its chat.
pub fn save_noting(
    db: &Database,
    edit_id: Option<&str>,
    s: &Submit,
) -> Result<(ScheduledTask, Option<ChatMessage>), String> {
    let prompt = s.prompt.trim();
    if prompt.is_empty() {
        return Err("prompt is required".to_string());
    }
    let fire_at = match s.kind {
        ScheduledTaskKind::Wakeup => Some(s.fire_at.ok_or("delay_seconds or fire_at is required")?),
        ScheduledTaskKind::Cron => None,
    };
    validate_new_workspace_target(db, &s.target)?;
    let name = s.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let cron = s.cron_expr.as_deref().map(str::trim);
    if let Some(id) = edit_id {
        let task = db.update_agent_scheduled_task(
            id,
            &ScheduledTaskUpdate {
                target: &s.target,
                kind: s.kind,
                name,
                prompt,
                fire_at,
                cron_expr: cron,
                recurring: s.recurring,
                backend_id: s.backend_id.as_deref(),
                model: s.model.as_deref(),
            },
        )?;
        return Ok((task, None));
    }
    let task = match (s.kind, fire_at) {
        (ScheduledTaskKind::Wakeup, Some(at)) => db.create_agent_wakeup(
            &s.target,
            at,
            prompt,
            None,
            s.backend_id.as_deref(),
            s.model.as_deref(),
        ),
        _ => db.create_agent_cron_task(
            &s.target,
            name,
            cron.unwrap_or_default(),
            prompt,
            s.recurring,
            s.backend_id.as_deref(),
            s.model.as_deref(),
        ),
    }
    .map_err(|e| e.to_string())?;
    let note = post_creation_note(db, &task);
    Ok((task, note))
}

pub fn pause(db: &Database, id: &str, now: DateTime<Utc>) -> Result<ScheduledTask, String> {
    db.pause_agent_scheduled_task(id, now)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("scheduled routine not found: {id}"))
}

pub fn resume(db: &Database, id: &str, now: DateTime<Utc>) -> Result<ScheduledTask, String> {
    let task = db
        .find_agent_scheduled_task(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("scheduled routine not found: {id}"))?;
    let next = resume_fire_time(&task, now)?;
    db.resume_agent_scheduled_task(&task.id, next, now)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("scheduled routine not found: {id}"))
}

pub fn delete(db: &Database, ids: &[String]) -> Result<usize, String> {
    let mut n = 0;
    for id in ids {
        n += db
            .delete_agent_scheduled_task(id)
            .map_err(|e| e.to_string())?;
    }
    Ok(n)
}

// --------------------------------------------------------------- dispatch

fn emit(w: &Worker, u: SchedUpdate) {
    w.emitter.emit(Event::Scheduler(Box::new(u)));
}

async fn changed<T, F>(w: &Worker, id: Option<String>, f: F)
where
    T: Send + 'static,
    F: FnOnce(&Database) -> Result<T, String> + Send + 'static,
{
    let error = super::with_db(w, f).await.err();
    super::scheduler_runner::wake();
    if let Some(e) = &error {
        w.emitter.toast(ToastKind::Error, e.clone());
    }
    emit(w, SchedUpdate::Changed { id, error });
}

pub async fn dispatch(w: &Worker, cmd: SchedCmd) {
    match cmd {
        SchedCmd::Load { request } => {
            let result = super::with_db(w, load).await.map(Box::new);
            emit(w, SchedUpdate::Loaded { request, result });
        }
        SchedCmd::Calendar { request, from, to } => {
            let result = super::with_db(w, move |db| calendar(db, &from, &to, Utc::now()))
                .await
                .map(Box::new);
            emit(w, SchedUpdate::Calendar { request, result });
        }
        SchedCmd::Runs { task_id } => {
            let id = task_id.clone();
            let runs = super::with_db(w, move |db| {
                db.list_agent_scheduled_task_runs(Some(&id), RUN_HISTORY_LIMIT)
                    .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_default();
            emit(w, SchedUpdate::Runs { task_id, runs });
        }
        SchedCmd::Sessions { workspace_id } => {
            let ws = workspace_id.clone();
            let sessions = super::with_db(w, move |db| {
                db.list_chat_sessions_for_workspace(&ws, false)
                    .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.id, s.name))
            .collect();
            emit(
                w,
                SchedUpdate::Sessions {
                    workspace_id,
                    sessions,
                },
            );
        }
        SchedCmd::Save { edit_id, submit } => {
            let result = super::with_db(w, move |db| save_noting(db, edit_id.as_deref(), &submit))
                .await
                .map(|(_, note)| {
                    // The open chat shows it at once.
                    if let Some(note) = note {
                        w.emitter.emit(Event::SystemMessage(note));
                    }
                });
            super::scheduler_runner::wake();
            emit(w, SchedUpdate::Saved { result });
        }
        SchedCmd::Pause { id } => {
            let task = id.clone();
            changed(w, Some(id), move |db| pause(db, &task, Utc::now())).await
        }
        SchedCmd::Resume { id } => {
            let task = id.clone();
            changed(w, Some(id), move |db| resume(db, &task, Utc::now())).await
        }
        SchedCmd::Delete { ids } => {
            let id = (ids.len() == 1).then(|| ids[0].clone());
            changed(w, id, move |db| delete(db, &ids)).await
        }
        SchedCmd::RunNow { id } => super::scheduler_runner::run_now_live(w, id).await,
    }
}

#[cfg(test)]
#[path = "scheduler_tests.rs"]
mod tests;
