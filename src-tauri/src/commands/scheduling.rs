use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use claudette::db::Database;
use claudette::model::{ChatMessage, ChatRole};
use claudette::scheduling::{
    ScheduleTarget, ScheduledTask, ScheduledTaskKind, ScheduledTaskRun, ScheduledTaskUpdate,
    cron_to_human, resume_fire_time,
};

use claudette::remote_work::PromptBy;
use claudette::scheduling_calendar::{ScheduleCalendar, build_calendar, parse_range};
use claudette::workflow::workspace_turn::is_workspace_busy;

use super::remote_work::{fired_for, schedule, send_for};
use crate::state::AppState;

/// Frontend event fired whenever the set of scheduled tasks — or any task's
/// state (next fire, last run, failure, pause) — changes. Payload-less: the
/// listener re-reads `list_scheduled_routines`.
pub const SCHEDULED_TASKS_CHANGED_EVENT: &str = "scheduled-tasks-changed";

/// Wake the scheduler loop (so it re-reads the next fire time) and tell the
/// frontend to refresh. Call after every mutation of `agent_scheduled_tasks`.
pub(crate) fn notify_schedules_changed(app: &AppHandle) {
    app.state::<AppState>().scheduler_notify.notify_waiters();
    let _ = app.emit(SCHEDULED_TASKS_CHANGED_EVENT, ());
}

/// Resolve the GUI/IPC command arguments into a [`ScheduleTarget`].
///
/// `create_new_workspace` requires a `repository_id` (the scheduler allocates
/// a fresh workspace + default session each fire); `create_new_session`
/// requires a `workspace_id` (fresh session per fire in that workspace);
/// otherwise a concrete `session_id` is reused.
fn build_schedule_target(
    session_id: Option<String>,
    workspace_id: Option<String>,
    repository_id: Option<String>,
    create_new_session: Option<bool>,
    create_new_workspace: Option<bool>,
) -> Result<ScheduleTarget, String> {
    if create_new_workspace.unwrap_or(false) {
        let repo = repository_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or("repository_id is required when create_new_workspace is set")?;
        Ok(ScheduleTarget::NewWorkspaceInRepository(repo))
    } else if create_new_session.unwrap_or(false) {
        let ws = workspace_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or("workspace_id is required when create_new_session is set")?;
        Ok(ScheduleTarget::NewSessionInWorkspace(ws))
    } else {
        let sid = session_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match sid {
            Some(sid) => Ok(ScheduleTarget::Session(sid)),
            // A caller that supplied only a repository likely meant new-workspace.
            None if repository_id.is_some() => Err(
                "session_id is required, or set create_new_workspace: true to target a repository"
                    .to_string(),
            ),
            // A caller that supplied only a workspace likely meant new-session.
            None if workspace_id.is_some() => Err(
                "session_id is required, or set create_new_session: true to target a workspace"
                    .to_string(),
            ),
            None => Err("session_id is required".to_string()),
        }
    }
}

/// Build default input values from a repository's declared `required_inputs`
/// schema so unattended workspace creation succeeds whenever every required
/// field has a default. Returns `None` when the repository declares no inputs.
fn default_repository_inputs(
    repo: &claudette::model::Repository,
) -> Option<std::collections::HashMap<String, String>> {
    let schema = repo.required_inputs.as_ref()?;
    if schema.is_empty() {
        return None;
    }
    let mut map = std::collections::HashMap::new();
    for field in schema {
        match field {
            claudette::model::RepositoryInputField::Boolean { key, default, .. } => {
                map.insert(
                    key.clone(),
                    if default.unwrap_or(false) {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    },
                );
            }
            claudette::model::RepositoryInputField::String { key, default, .. } => {
                if let Some(val) = default {
                    map.insert(key.clone(), val.clone());
                }
            }
            claudette::model::RepositoryInputField::Number { key, default, .. } => {
                if let Some(val) = default {
                    map.insert(key.clone(), val.to_string());
                }
            }
        }
    }
    Some(map)
}

/// Fail fast at schedule creation time if a `NewWorkspaceInRepository` target
/// points at a repository that requires interactive inputs without defaults.
fn validate_new_workspace_target(db: &Database, target: &ScheduleTarget) -> Result<(), String> {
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

#[derive(Debug, Clone, Serialize)]
pub struct ScheduledTaskView {
    #[serde(flatten)]
    pub task: ScheduledTask,
    pub human_schedule: Option<String>,
    /// Most recent fire, if any — lets the UI jump to the session the last
    /// run landed in (a different one each fire for new-session tasks).
    pub last_run: Option<ScheduledTaskRun>,
}

impl From<ScheduledTask> for ScheduledTaskView {
    fn from(task: ScheduledTask) -> Self {
        let human_schedule = task.cron_expr.as_deref().map(cron_to_human);
        Self {
            task,
            human_schedule,
            last_run: None,
        }
    }
}

impl ScheduledTaskView {
    fn with_last_run(task: ScheduledTask, db: &Database) -> Self {
        let last_run = db
            .list_agent_scheduled_task_runs(Some(&task.id), 1)
            .ok()
            .and_then(|runs| runs.into_iter().next());
        Self {
            last_run,
            ..task.into()
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn schedule_wakeup(
    session_id: Option<String>,
    workspace_id: Option<String>,
    repository_id: Option<String>,
    create_new_session: Option<bool>,
    create_new_workspace: Option<bool>,
    delay_seconds: Option<i64>,
    fire_at: Option<String>,
    prompt: String,
    reason: Option<String>,
    backend_id: Option<String>,
    model: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScheduledTaskView, String> {
    if prompt.trim().is_empty() {
        return Err("prompt is required".to_string());
    }
    let target = build_schedule_target(
        session_id,
        workspace_id,
        repository_id,
        create_new_session,
        create_new_workspace,
    )?;
    let fire_at = resolve_fire_at(delay_seconds, fire_at.as_deref())?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    validate_new_workspace_target(&db, &target)?;
    let task = schedule(&db, None, |db| {
        db.create_agent_wakeup(
            &target,
            fire_at,
            prompt.trim(),
            reason.as_deref(),
            backend_id.as_deref(),
            model.as_deref(),
        )
        .map_err(|e| e.to_string())
    })?;
    notify_schedules_changed(&app);
    post_creation_note(
        &app,
        &state.db_path,
        task.workspace_id.as_deref(),
        task.chat_session_id.as_deref(),
        format!(
            "Scheduled wakeup for {}. Manage it from the scheduler (clock icon in the sidebar).",
            fire_at.to_rfc3339()
        ),
    );
    Ok(task.into())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_cron_routine(
    session_id: Option<String>,
    workspace_id: Option<String>,
    repository_id: Option<String>,
    create_new_session: Option<bool>,
    create_new_workspace: Option<bool>,
    name: Option<String>,
    cron_expr: String,
    prompt: String,
    recurring: Option<bool>,
    backend_id: Option<String>,
    model: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScheduledTaskView, String> {
    if prompt.trim().is_empty() {
        return Err("prompt is required".to_string());
    }
    let target = build_schedule_target(
        session_id,
        workspace_id,
        repository_id,
        create_new_session,
        create_new_workspace,
    )?;
    let cron_expr = cron_expr.trim().to_string();
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    validate_new_workspace_target(&db, &target)?;
    let task = schedule(&db, None, |db| {
        db.create_agent_cron_task(
            &target,
            name.as_deref(),
            &cron_expr,
            prompt.trim(),
            recurring.unwrap_or(true),
            backend_id.as_deref(),
            model.as_deref(),
        )
        .map_err(|e| e.to_string())
    })?;
    notify_schedules_changed(&app);
    post_creation_note(
        &app,
        &state.db_path,
        task.workspace_id.as_deref(),
        task.chat_session_id.as_deref(),
        format!(
            "Looping (`{cron_expr}` — {}). Manage it from the scheduler (clock icon in the sidebar).",
            cron_to_human(&cron_expr)
        ),
    );
    Ok(task.into())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_scheduled_routine(
    id: String,
    kind: ScheduledTaskKind,
    session_id: Option<String>,
    workspace_id: Option<String>,
    repository_id: Option<String>,
    create_new_session: Option<bool>,
    create_new_workspace: Option<bool>,
    delay_seconds: Option<i64>,
    fire_at: Option<String>,
    name: Option<String>,
    cron_expr: Option<String>,
    prompt: String,
    recurring: Option<bool>,
    backend_id: Option<String>,
    model: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScheduledTaskView, String> {
    if prompt.trim().is_empty() {
        return Err("prompt is required".to_string());
    }
    let target = build_schedule_target(
        session_id,
        workspace_id,
        repository_id,
        create_new_session,
        create_new_workspace,
    )?;
    let fire_at = match kind {
        ScheduledTaskKind::Wakeup => Some(resolve_fire_at(delay_seconds, fire_at.as_deref())?),
        ScheduledTaskKind::Cron => None,
    };
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    validate_new_workspace_target(&db, &target)?;
    let update = ScheduledTaskUpdate {
        target: &target,
        kind,
        name: name.as_deref(),
        prompt: prompt.trim(),
        fire_at,
        cron_expr: cron_expr.as_deref(),
        recurring: recurring.unwrap_or(true),
        backend_id: backend_id.as_deref(),
        model: model.as_deref(),
    };
    let task = schedule(&db, Some(&id), |db| {
        db.update_agent_scheduled_task(&id, &update)
    })?;
    notify_schedules_changed(&app);
    Ok(ScheduledTaskView::with_last_run(task, &db))
}

#[tauri::command]
pub async fn list_scheduled_routines(
    state: State<'_, AppState>,
) -> Result<Vec<ScheduledTaskView>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let rows = db.list_agent_scheduled_tasks().map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|task| ScheduledTaskView::with_last_run(task, &db))
        .collect())
}

#[tauri::command]
pub async fn delete_scheduled_routine(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let deleted = db
        .delete_agent_scheduled_task(&id)
        .map_err(|e| e.to_string())?;
    notify_schedules_changed(&app);
    Ok(serde_json::json!({ "deleted": deleted }))
}

/// Stop a task from firing until it's resumed. Accepts an id or name.
#[tauri::command]
pub async fn pause_scheduled_routine(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScheduledTaskView, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let task = db
        .pause_agent_scheduled_task(&id, Utc::now())
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("scheduled routine not found: {id}"))?;
    notify_schedules_changed(&app);
    Ok(ScheduledTaskView::with_last_run(task, &db))
}

/// Re-arm a paused or auto-disabled task (clears its failure streak).
#[tauri::command]
pub async fn resume_scheduled_routine(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ScheduledTaskView, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let task = db
        .find_agent_scheduled_task(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("scheduled routine not found: {id}"))?;
    let now = Utc::now();
    let next = resume_fire_time(&task, now)?;
    let task = schedule(&db, Some(&task.id), |db| {
        db.resume_agent_scheduled_task(&task.id, next, now)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("scheduled routine not found: {id}"))
    })?;
    notify_schedules_changed(&app);
    Ok(ScheduledTaskView::with_last_run(task, &db))
}

/// Newest-first fire history for one task, or across every task when
/// `task_id` is omitted.
#[tauri::command]
pub async fn list_scheduled_task_runs(
    task_id: Option<String>,
    limit: Option<u32>,
    state: State<'_, AppState>,
) -> Result<Vec<ScheduledTaskRun>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.list_agent_scheduled_task_runs(task_id.as_deref(), limit.unwrap_or(50).min(500) as usize)
        .map_err(|e| e.to_string())
}

/// Most runs one calendar range returns. A week of every task's history
/// fits easily: each task keeps at most 50.
const CALENDAR_RUNS_LIMIT: usize = 5000;

/// Where every task fires in `[from, to)` (RFC 3339) and the runs already
/// recorded there, for the scheduler's Week and Day views.
#[tauri::command]
pub async fn list_scheduled_calendar(
    from: String,
    to: String,
    state: State<'_, AppState>,
) -> Result<ScheduleCalendar, String> {
    let (from, to) = parse_range(&from, &to)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let tasks = db.list_agent_scheduled_tasks().map_err(|e| e.to_string())?;
    let runs = db
        .list_agent_scheduled_task_runs_between(from, to, CALENDAR_RUNS_LIMIT)
        .map_err(|e| e.to_string())?;
    Ok(build_calendar(&tasks, runs, from, to, Utc::now()))
}

#[tauri::command]
pub async fn run_scheduled_routine(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let task = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        db.list_agent_scheduled_tasks()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|task| task.id == id || task.name.as_deref() == Some(id.as_str()))
            .ok_or_else(|| format!("scheduled routine not found: {id}"))?
    };
    let result = dispatch_task_prompt(app.clone(), task, "manual").await;
    // The run was recorded either way; refresh the "last run" column.
    let _ = app.emit(SCHEDULED_TASKS_CHANGED_EVENT, ());
    result?;
    Ok(serde_json::json!({ "ok": true }))
}

pub fn start_scheduler(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            let wait = run_due_tasks_once(app.clone()).await;
            let notify = app.state::<AppState>().scheduler_notify.clone();
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
        }
    });
}

async fn run_due_tasks_once(app: AppHandle) -> Duration {
    let state = app.state::<AppState>();
    let now = Utc::now();
    let due = {
        let db = match Database::open(&state.db_path) {
            Ok(db) => db,
            Err(err) => {
                tracing::warn!(target: "claudette::scheduling", error = %err, "failed to open db for scheduler");
                return Duration::from_secs(60);
            }
        };
        match db.disable_due_agent_scheduled_tasks_without_worktrees(
            now,
            "workspace_unavailable",
            "Workspace is archived or has no worktree",
        ) {
            Ok(count) if count > 0 => {
                tracing::info!(
                    target: "claudette::scheduling",
                    count,
                    "paused scheduled tasks for unavailable workspaces"
                );
                let _ = app.emit(SCHEDULED_TASKS_CHANGED_EVENT, ());
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(
                    target: "claudette::scheduling",
                    error = %err,
                    "failed to pause scheduled tasks for unavailable workspaces"
                );
            }
        }
        let due = db.due_agent_scheduled_tasks(now).unwrap_or_else(|err| {
            tracing::warn!(target: "claudette::scheduling", error = %err, "failed to load due scheduled tasks");
            Vec::new()
        });
        due
    };

    let mut held = Vec::new();
    for task in due {
        // It stays due, and fires when the bot is done (`scheduler_notify`) or
        // at the next pass.
        if held_by_bot(&state, &task).await {
            held.push(task.id);
            continue;
        }
        if let Err(err) = mark_and_dispatch_due_task(app.clone(), task, now).await {
            tracing::warn!(target: "claudette::scheduling", error = %err, "failed to fire scheduled task");
        }
    }

    Database::open(&state.db_path).map_or(IDLE_WAIT, |db| next_pass_in(&db, &held))
}

/// How long the scheduler sleeps when nothing is due sooner.
const IDLE_WAIT: Duration = Duration::from_secs(60);

/// How long to sleep until the next task is due. The tasks in `held` are due
/// already and wait for a bot, so they must not hide the next one's time.
fn next_pass_in(db: &Database, held: &[String]) -> Duration {
    db.next_agent_schedule_fire_at(held)
        .ok()
        .flatten()
        .and_then(|value| DateTime::parse_from_rfc3339(&value).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .and_then(|dt| (dt - Utc::now()).to_std().ok())
        .unwrap_or(IDLE_WAIT)
        .clamp(Duration::from_millis(250), IDLE_WAIT)
}

/// Whether the prompt would be refused because a bot edits files where it goes.
async fn held_by_bot(state: &AppState, task: &ScheduledTask) -> bool {
    if task.create_new_workspace {
        return false;
    }
    let Some(workspace_id) = scheduled_workspace(state, task) else {
        return false;
    };
    let editor = crate::commands::workflow::turn::workspace_editor(state, &workspace_id).await;
    // When it cannot be read, the send finds out and says so.
    editor.is_ok_and(|editor| {
        editor.is_some_and(|e| Some(&e.session_id) != task.chat_session_id.as_ref())
    })
}

fn scheduled_workspace(state: &AppState, task: &ScheduledTask) -> Option<String> {
    let session = task.chat_session_id.as_deref();
    let Some(session) = session.filter(|_| !task.create_new_session) else {
        return task.workspace_id.clone();
    };
    let db = Database::open(&state.db_path).ok()?;
    let session = db.get_chat_session(session).ok()??;
    Some(session.workspace_id)
}

/// The source of a run that the scheduler began.
const SCHEDULED: &str = "scheduled";

/// How soon a prompt that a bot kept out is tried again.
const HELD_RETRY: chrono::Duration = chrono::Duration::seconds(15);

async fn mark_and_dispatch_due_task(
    app: AppHandle,
    task: ScheduledTask,
    now: DateTime<Utc>,
) -> Result<(), String> {
    {
        let state = app.state::<AppState>();
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        let updated = db
            .mark_agent_scheduled_task_fired(&task, now)
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Ok(());
        }
    }
    let result = match dispatch_task_prompt(app.clone(), task.clone(), SCHEDULED).await {
        Ok(()) => Ok(()),
        Err(err) => {
            let state = app.state::<AppState>();
            if let Ok(db) = Database::open(&state.db_path) {
                let result = if is_workspace_busy(&err) {
                    // A bot began just now. The task was marked as fired, and a
                    // wakeup fires only once, so it has to be put back.
                    db.put_off_agent_scheduled_task(&task, now, Utc::now() + HELD_RETRY)
                } else if is_terminal_scheduled_task_error(&err) {
                    db.disable_agent_scheduled_task_after_failure(
                        &task.id,
                        Utc::now(),
                        "terminal_dispatch_error",
                        &err,
                    )
                } else {
                    db.record_agent_scheduled_task_failure(&task.id, Utc::now(), &err)
                };
                if let Err(db_err) = result {
                    tracing::warn!(
                        target: "claudette::scheduling",
                        task_id = %task.id,
                        error = %db_err,
                        "failed to record scheduled task dispatch failure"
                    );
                }
            }
            Err(err)
        }
    };
    // After any failure bookkeeping above, so the refresh sees the advanced
    // fire times *and* the updated failure streak / disable reason.
    let _ = app.emit(SCHEDULED_TASKS_CHANGED_EVENT, ());
    result
}

/// Whether the scheduler tries the prompt again by itself, because a bot edits
/// files where it goes. That is no run, and no failed one. Whoever pressed
/// "run now" is told instead.
fn is_put_off(source: &str, result: &Result<(), String>) -> bool {
    source == SCHEDULED && result.as_ref().is_err_and(|e| is_workspace_busy(e))
}

pub async fn dispatch_task_prompt(
    app: AppHandle,
    task: ScheduledTask,
    source: &str,
) -> Result<(), String> {
    let task_id = task.id.clone();
    let (workspace_id, session_id, result) =
        dispatch_task_prompt_inner(app.clone(), task, source).await;
    if is_put_off(source, &result) {
        return result;
    }
    let recorded = Database::open(&app.state::<AppState>().db_path).and_then(|db| {
        db.record_agent_scheduled_task_run(
            &task_id,
            workspace_id.as_deref(),
            session_id.as_deref(),
            source,
            Utc::now(),
            result.as_ref().err().map(String::as_str),
        )
    });
    if let Err(err) = recorded {
        tracing::warn!(
            target: "claudette::scheduling",
            task_id = %task_id,
            error = %err,
            "failed to record scheduled task run"
        );
    }
    result
}

/// Fire a task and report which workspace and session took the prompt (`None`
/// when the fire failed before one accepted it).
async fn dispatch_task_prompt_inner(
    app: AppHandle,
    task: ScheduledTask,
    source: &str,
) -> (Option<String>, Option<String>, Result<(), String>) {
    let prompt = build_dispatch_prompt(&task, source);
    let by = match fired_for(&task, source == SCHEDULED) {
        Ok(by) => by,
        Err(e) => return (None, None, Err(e)),
    };
    // Resolve where this fire lands:
    //  1. `create_new_workspace`: allocate a fresh git worktree + default chat
    //     session in `repository_id` on every fire.
    //  2. `create_new_session`: create a fresh chat session in `workspace_id`
    //     on every fire.
    //  3. Reuse: dispatch into the stored `chat_session_id`.
    if task.create_new_workspace {
        let state = app.state::<AppState>();
        let repo = match Database::open(&state.db_path)
            .map_err(|e| e.to_string())
            .and_then(|db| {
                db.get_repository(&task.repository_id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "Repository not found".to_string())
            }) {
            Ok(repo) => repo,
            Err(err) => return (None, None, Err(err)),
        };
        let slug = claudette::names::NameGenerator::new().generate().slug();
        let input_values = default_repository_inputs(&repo);
        let created = match crate::commands::workspace::create_workspace_inner(
            &task.repository_id,
            &slug,
            false,
            false,
            input_values,
            None,
            None,
            false,
            None,
            &app,
            &state,
        )
        .await
        {
            Ok(created) => created,
            Err(err) => return (None, None, Err(err)),
        };
        let workspace_id = created.workspace.id.clone();
        let session_id = created.default_session_id.clone();
        let session = Database::open(&state.db_path)
            .ok()
            .and_then(|db| db.get_chat_session(&session_id).ok().flatten());
        let result = dispatch_prompt_to_session_inner(
            app.clone(),
            session_id.clone(),
            prompt,
            task.backend_id,
            task.model,
            Some((task.id, by)),
            // Announce the workspace's default session so the frontend store
            // tracks live `agent_status` before the user opens the workspace.
            session,
        )
        .await;
        if result.is_err() {
            // The fire never started — tear down the empty workspace we just
            // created so a persistently-failing cron doesn't accrete blank
            // worktrees on disk.
            let supervisor =
                app.state::<std::sync::Arc<claudette::mcp_supervisor::McpSupervisor>>();
            let _ = crate::commands::workspace::delete_workspaces_bulk_inner(
                std::slice::from_ref(&workspace_id),
                None,
                &app,
                &state,
                supervisor.as_ref(),
            )
            .await;
            return (None, None, result);
        }
        (Some(workspace_id), Some(session_id), result)
    } else if task.create_new_session {
        let Some(workspace_id) = task.workspace_id.clone() else {
            return (
                None,
                None,
                Err("scheduled task has no target workspace".to_string()),
            );
        };
        let state = app.state::<AppState>();
        let session = match Database::open(&state.db_path)
            .and_then(|db| db.create_chat_session(&workspace_id))
        {
            Ok(session) => session,
            Err(err) => return (Some(workspace_id), None, Err(err.to_string())),
        };
        let session_id = session.id.clone();
        let result = dispatch_prompt_to_session_inner(
            app.clone(),
            session_id.clone(),
            prompt,
            task.backend_id,
            task.model,
            Some((task.id, by)),
            // Announce the fresh session to the frontend so its tab appears
            // before the live `chat-message` lands.
            Some(session),
        )
        .await;
        if result.is_err()
            && let Ok(db) = Database::open(&app.state::<AppState>().db_path)
        {
            // The fire never started — roll back the empty session we made so
            // a persistently-failing cron doesn't accrete blank tabs.
            let _ = db.archive_chat_session(&session_id);
            return (Some(workspace_id), None, result);
        }
        (Some(workspace_id), Some(session_id), result)
    } else {
        let Some(session_id) = task.chat_session_id.clone() else {
            return (
                task.workspace_id.clone(),
                None,
                Err("scheduled task has no target session".to_string()),
            );
        };
        // Forward the row's pinned backend / model so a cron created from a
        // Codex chat fires on the same runtime it was scheduled under.
        // Either being `None` keeps the existing global-default fallback.
        let result = dispatch_prompt_to_session_inner(
            app,
            session_id.clone(),
            prompt,
            task.backend_id,
            task.model,
            Some((task.id, by)),
            None,
        )
        .await;
        (task.workspace_id.clone(), Some(session_id), result)
    }
}

/// Dispatch a backend-originated prompt into a session (used by the agent
/// `Monitor` tool). Renders the injected prompt like any other backend-origin
/// send — see [`dispatch_prompt_to_session_inner`].
pub async fn dispatch_prompt_to_session(
    app: AppHandle,
    chat_session_id: String,
    prompt: String,
) -> Result<(), String> {
    dispatch_prompt_to_session_inner(app, chat_session_id, prompt, None, None, None, None).await
}

/// Run the turn via `send_chat_message` (which persists the user row by the
/// `message_id` we pass, carrying `scheduled_task_id` for the "Scheduled"
/// badge), then — only on success — emit the user message as a `chat-message`
/// so a focused session renders it live, the same way Claude Remote Control
/// surfaces remote-origin prompts that skip the GUI's optimistic insert.
///
/// Emitting *after* `send_chat_message` returns `Ok` (it persists + spawns the
/// stream task, then returns) avoids leaving a phantom badged prompt on screen
/// when send fails before persisting (e.g. an unresolvable pinned backend).
/// When `announce_session` is set (a freshly created new-session fire), its
/// `chat-session-created` event is emitted first so the tab exists before the
/// message arrives.
#[allow(clippy::too_many_arguments)]
async fn dispatch_prompt_to_session_inner(
    app: AppHandle,
    chat_session_id: String,
    prompt: String,
    backend_id: Option<String>,
    model: Option<String>,
    // The routine this fires, and on whose behalf.
    fired: Option<(String, PromptBy)>,
    announce_session: Option<claudette::model::ChatSession>,
) -> Result<(), String> {
    let (scheduled_task_id, by) = fired.unzip();
    let db_path = app.state::<AppState>().db_path.clone();
    let chat = chat_session_id.clone();
    let send = dispatch_prompt_with(
        app,
        chat_session_id,
        prompt,
        DispatchOptions {
            backend_id,
            model,
            scheduled_task_id,
            announce_session,
            ..DispatchOptions::default()
        },
    );
    match by {
        Some(by) => send_for(&db_path, &chat, by, send).await,
        None => send.await,
    }
}

/// Per-send overrides for [`dispatch_prompt_with`]. `None` keeps the app
/// default, exactly as an ordinary send that leaves the field out.
#[derive(Debug, Clone, Default)]
pub(crate) struct DispatchOptions {
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Pass it explicitly for automated sends: a missing level means `full`.
    pub permission_level: Option<String>,
    /// Override plan mode for this turn (`None` defaults to `false`).
    pub plan_mode: Option<bool>,
    pub scheduled_task_id: Option<String>,
    pub announce_session: Option<claudette::model::ChatSession>,
    /// Suppress clean `Finished` completion notifications (still alerts on
    /// `Error`). Used for autonomous factory lead wake turns.
    pub quiet_completion: bool,
    /// Refuse the send when the workspace is asleep, instead of waking it.
    pub never_wakes: bool,
    /// The id the message is saved under (`None`: a new one).
    pub message_id: Option<String>,
}

/// The scheduler's dispatch path with every override exposed, for other
/// app-originated sends (factory briefs). See
/// [`dispatch_prompt_to_session_inner`] for the send-then-emit contract.
pub(crate) async fn dispatch_prompt_with(
    app: AppHandle,
    chat_session_id: String,
    prompt: String,
    opts: DispatchOptions,
) -> Result<(), String> {
    let DispatchOptions {
        backend_id,
        model,
        effort,
        permission_level,
        plan_mode,
        scheduled_task_id,
        announce_session,
        quiet_completion,
        never_wakes,
        message_id,
    } = opts;
    let state = app.state::<AppState>();
    let message_id = message_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    // App-originated: never the owner's message (it must not release a
    // hold on the lead's wakes).
    let result = crate::commands::factory::orchestrator::not_the_owner(
        crate::commands::chat::send::send_chat_message(
            chat_session_id.clone(),
            Some(message_id.clone()),
            prompt.clone(),
            None,
            permission_level,
            model,
            None,
            None,
            plan_mode,
            effort,
            None,
            None,
            backend_id,
            None,
            scheduled_task_id.clone(),
            quiet_completion.then_some(true),
            never_wakes.then_some(true),
            // The scope around it says so.
            None,
            app.clone(),
            state,
        ),
    )
    .await;

    if result.is_ok() {
        if let Some(session) = announce_session {
            let _ = app.emit("chat-session-created", &session);
        }
        // The row is already persisted by `send_chat_message` (via
        // `prepare_user_send`) under `message_id`; this emit just mirrors it
        // into the live store. Best-effort: a focused session renders it, and
        // a reload reads the same persisted row.
        if let Ok(db) = Database::open(&app.state::<AppState>().db_path)
            && let Ok(Some(session)) = db.get_chat_session(&chat_session_id)
        {
            let mut user_msg = ChatMessage {
                id: message_id,
                workspace_id: session.workspace_id,
                chat_session_id,
                role: ChatRole::User,
                content: prompt,
                cost_usd: None,
                duration_ms: None,
                created_at: crate::commands::chat::now_iso(),
                thinking: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id,
                author: None,
            };
            claudette::attribution::attach_authors(&db, std::slice::from_mut(&mut user_msg));
            let _ = app.emit("chat-message", &user_msg);
        }
    }

    result
}

/// Append a system-role chat message announcing that a wakeup / cron was
/// scheduled, and emit `chat-system-message` so the chat panel renders it
/// inline. Persisted to the DB so it survives reloads (and is visible
/// across all backends without any frontend per-backend code) — replaces
/// the prior frontend `addLocalMessage` which evaporated on refresh.
/// Best-effort: a failure here doesn't unwind the scheduling itself.
fn post_creation_note(
    app: &AppHandle,
    db_path: &std::path::Path,
    workspace_id: Option<&str>,
    chat_session_id: Option<&str>,
    content: String,
) {
    // New-session and new-workspace tasks have no session at schedule time —
    // there's nowhere to post the confirmation, so skip it. The task still
    // appears in the scheduler view.
    let (Some(workspace_id), Some(chat_session_id)) = (workspace_id, chat_session_id) else {
        return;
    };
    let message = ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        role: ChatRole::System,
        content,
        cost_usd: None,
        duration_ms: None,
        // Match the format every other Tauri-emitted chat message uses
        // (Unix-seconds string from `now_iso()`). Mixing formats breaks
        // the frontend's string-sort over `created_at`.
        created_at: crate::commands::chat::now_iso(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    };
    match Database::open(db_path).and_then(|db| db.insert_chat_message(&message)) {
        Ok(()) => {
            let _ = app.emit("chat-system-message", &message);
        }
        Err(err) => {
            tracing::warn!(
                target: "claudette::scheduling",
                error = %err,
                "failed to persist schedule confirmation message"
            );
        }
    }
}

fn build_dispatch_prompt(task: &ScheduledTask, source: &str) -> String {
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

fn is_terminal_scheduled_task_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("workspace has no worktree")
        || error.contains("workspace not found")
        || error.contains("chat session not found")
        || error.contains("repository not found")
        || error.contains("missing value for required input")
}

fn resolve_fire_at(
    delay_seconds: Option<i64>,
    fire_at: Option<&str>,
) -> Result<DateTime<Utc>, String> {
    match (delay_seconds, fire_at) {
        (Some(seconds), _) if seconds <= 0 => Err("delay_seconds must be positive".to_string()),
        (Some(seconds), _) => Ok(Utc::now() + chrono::Duration::seconds(seconds)),
        (None, Some(value)) => DateTime::parse_from_rfc3339(value)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| format!("fire_at must be RFC3339: {e}")),
        (None, None) => Err("delay_seconds or fire_at is required".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scheduled prompt that met a bot leaves no failed entry in the task's
    /// history, and is put off without turning the task on.
    #[test]
    fn a_prompt_that_is_put_off_is_no_failed_run() {
        use claudette::workflow::workspace_turn::WORKSPACE_BUSY;
        let busy = || Err(format!("{WORKSPACE_BUSY} the bot is editing files"));
        assert!(is_put_off(SCHEDULED, &busy()));
        assert!(!is_put_off("manual", &busy()));
        assert!(!is_put_off(SCHEDULED, &Err("gone".into())));
        assert!(!is_put_off(SCHEDULED, &Ok(())));

        let source = include_str!("scheduling.rs");
        let dispatch = &source[source.find("pub async fn dispatch_task_prompt(").unwrap()..];
        let asked = dispatch.find("if is_put_off(source, &result)").unwrap();
        let recorded = dispatch.find("record_agent_scheduled_task_run(").unwrap();
        assert!(asked < recorded);
        let due = &source[source.find("async fn mark_and_dispatch_due_task(").unwrap()..];
        let due = &due[..due.find("fn is_put_off(").unwrap()];
        assert!(due.contains("put_off_agent_scheduled_task("));
        assert!(!due.contains("resume_agent_scheduled_task("));
    }

    fn task(kind: ScheduledTaskKind) -> ScheduledTask {
        ScheduledTask {
            id: "task-1".into(),
            chat_session_id: Some("chat-1".into()),
            workspace_id: Some("ws-1".into()),
            repository_id: "repo-1".into(),
            create_new_session: false,
            create_new_workspace: false,
            kind,
            name: Some("morning".into()),
            prompt: "Check the PR".into(),
            reason: Some("daily review".into()),
            fire_at: None,
            cron_expr: Some("0 9 * * 1-5".into()),
            recurring: true,
            enabled: true,
            created_at: "now".into(),
            updated_at: "now".into(),
            last_fired_at: None,
            next_fire_at: None,
            failure_count: 0,
            last_failed_at: None,
            last_error: None,
            disabled_reason: None,
            backend_id: None,
            model: None,
        }
    }

    #[test]
    fn dispatch_prompt_carries_schedule_context() {
        let prompt = build_dispatch_prompt(&task(ScheduledTaskKind::Cron), "scheduled");
        assert!(prompt.contains("Scheduled routine fired"));
        assert!(prompt.contains("Name: morning"));
        assert!(prompt.contains("Reason: daily review"));
        assert!(prompt.contains("Check the PR"));
    }

    /// A wakeup kept back by a bot stays due. It must not hide the time of one
    /// in another workspace.
    #[test]
    fn a_held_task_does_not_delay_another_workspace() {
        use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: "/tmp/r1".into(),
            name: "r1".into(),
            path_slug: "r1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        for id in ["a", "b"] {
            db.insert_workspace(&Workspace {
                id: id.into(),
                repository_id: "r1".into(),
                name: id.into(),
                branch_name: id.into(),
                worktree_path: Some(format!("/tmp/{id}")),
                status: WorkspaceStatus::Active,
                agent_status: AgentStatus::Idle,
                status_line: String::new(),
                created_at: String::new(),
                sort_order: 0,
                input_values: None,
                sleeping: false,
                code_trust: claudette::model::CodeTrust::Trusted,
            })
            .unwrap();
        }
        let now = Utc::now();
        let wakeup = |workspace: &str, at| {
            let session = db.create_chat_session(workspace).unwrap();
            let target = ScheduleTarget::Session(session.id);
            db.create_agent_wakeup(&target, at, "check", None, None, None)
                .unwrap()
                .id
        };
        let held = [wakeup("a", now - chrono::Duration::seconds(30))];
        // Only the end of the bot matters now, and that wakes the scheduler.
        assert_eq!(next_pass_in(&db, &held), IDLE_WAIT);
        wakeup("b", now + chrono::Duration::seconds(5));
        let wait = next_pass_in(&db, &held);
        assert!(wait <= Duration::from_secs(5), "{wait:?}");
        assert!(wait > Duration::from_secs(1), "{wait:?}");
    }

    #[test]
    fn terminal_scheduler_errors_are_classified() {
        assert!(is_terminal_scheduled_task_error(
            "Workspace has no worktree"
        ));
        assert!(is_terminal_scheduled_task_error("chat session not found"));
        assert!(is_terminal_scheduled_task_error(
            "Missing value for required input \"TICKET\"."
        ));
        assert!(!is_terminal_scheduled_task_error("network timeout"));
    }

    #[test]
    fn build_schedule_target_handles_all_modes() {
        assert_eq!(
            build_schedule_target(Some("s1".into()), None, None, None, None).unwrap(),
            ScheduleTarget::Session("s1".into())
        );
        assert_eq!(
            build_schedule_target(None, Some("w1".into()), None, Some(true), None).unwrap(),
            ScheduleTarget::NewSessionInWorkspace("w1".into())
        );
        assert_eq!(
            build_schedule_target(None, None, Some("r1".into()), None, Some(true)).unwrap(),
            ScheduleTarget::NewWorkspaceInRepository("r1".into())
        );
        assert!(build_schedule_target(None, None, None, None, Some(true)).is_err());
        assert!(build_schedule_target(None, None, Some("r1".into()), None, None).is_err());
    }
}
