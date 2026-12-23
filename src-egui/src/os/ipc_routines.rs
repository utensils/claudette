//! `schedule_wakeup` and `routine.*` over the CLI socket. The scheduling rules live in
//! `claudette::{db,scheduling}`; the creation note and the new-workspace
//! input check are the Loops & Schedules page's (`backend::scheduler`).

use chrono::{DateTime, Utc};
use claudette::db::Database;
use claudette::scheduling::{
    ScheduleTarget, ScheduledTask, ScheduledTaskKind, ScheduledTaskRun, ScheduledTaskUpdate,
    cron_to_human, resume_fire_time,
};
use serde::Serialize;
use serde_json::{Value, json};

use super::ipc::{Ctx, db, need_string, to_value};
use crate::backend::Event;
use crate::backend::scheduler::{SchedUpdate, post_creation_note, validate_new_workspace_target};
use crate::backend::scheduler_runner::{self, Live, Runner};

pub const METHODS: &[&str] = &[
    "schedule_wakeup",
    "routine.create",
    "routine.update",
    "routine.list",
    "routine.delete",
    "routine.run",
    "routine.pause",
    "routine.resume",
];

/// `ScheduledTaskView`: the task plus its human schedule and last run.
#[derive(Debug, Clone, Serialize)]
struct TaskView {
    #[serde(flatten)]
    task: ScheduledTask,
    human_schedule: Option<String>,
    last_run: Option<ScheduledTaskRun>,
}

fn view(db: &Database, task: ScheduledTask) -> TaskView {
    let last_run = db
        .list_agent_scheduled_task_runs(Some(&task.id), 1)
        .ok()
        .and_then(|runs| runs.into_iter().next());
    TaskView {
        human_schedule: task.cron_expr.as_deref().map(cron_to_human),
        last_run,
        task,
    }
}

/// `build_schedule_target`: new workspace in a repository, new session in a
/// workspace, or an existing session.
fn build_schedule_target(
    session_id: Option<String>,
    workspace_id: Option<String>,
    repository_id: Option<String>,
    create_new_session: Option<bool>,
    create_new_workspace: Option<bool>,
) -> Result<ScheduleTarget, String> {
    let trimmed = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if create_new_workspace.unwrap_or(false) {
        let repo = trimmed(repository_id)
            .ok_or("repository_id is required when create_new_workspace is set")?;
        Ok(ScheduleTarget::NewWorkspaceInRepository(repo))
    } else if create_new_session.unwrap_or(false) {
        let ws = trimmed(workspace_id)
            .ok_or("workspace_id is required when create_new_session is set")?;
        Ok(ScheduleTarget::NewSessionInWorkspace(ws))
    } else {
        match trimmed(session_id) {
            Some(sid) => Ok(ScheduleTarget::Session(sid)),
            None if repository_id.is_some() => Err(
                "session_id is required, or set create_new_workspace: true to target a repository"
                    .to_string(),
            ),
            None if workspace_id.is_some() => Err(
                "session_id is required, or set create_new_session: true to target a workspace"
                    .to_string(),
            ),
            None => Err("session_id is required".to_string()),
        }
    }
}

pub(crate) fn resolve_fire_at(
    delay_seconds: Option<i64>,
    fire_at: Option<&str>,
) -> Result<DateTime<Utc>, String> {
    match (delay_seconds, fire_at) {
        (Some(seconds), _) if seconds <= 0 => Err("delay_seconds must be positive".to_string()),
        (Some(seconds), _) => chrono::Duration::try_seconds(seconds)
            .and_then(|d| Utc::now().checked_add_signed(d))
            .ok_or_else(|| "delay_seconds is out of range".to_string()),
        (None, Some(value)) => DateTime::parse_from_rfc3339(value)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| format!("fire_at must be RFC3339: {e}")),
        (None, None) => Err("delay_seconds or fire_at is required".to_string()),
    }
}

/// The shared params of create / update / wakeup.
struct Common {
    target: ScheduleTarget,
    delay_seconds: Option<i64>,
    fire_at: Option<String>,
    name: Option<String>,
    cron_expr: Option<String>,
    recurring: Option<bool>,
    backend_id: Option<String>,
    model: Option<String>,
    reason: Option<String>,
}

fn s(p: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| p.get(*k).and_then(Value::as_str))
        .map(ToOwned::to_owned)
}

fn b(p: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| p.get(*k).and_then(Value::as_bool))
}

fn common(p: &Value) -> Result<Common, String> {
    let target = build_schedule_target(
        s(p, &["session_id", "chat_session_id", "session"]),
        s(p, &["workspace_id", "workspaceId"]),
        s(p, &["repository_id", "repositoryId", "repo_id"]),
        b(p, &["create_new_session", "createNewSession"]),
        b(p, &["create_new_workspace", "createNewWorkspace"]),
    );
    // The prompt is read before the target is resolved, so its error wins.
    let _ = need_string(p, "prompt")?;
    Ok(Common {
        target: target?,
        delay_seconds: ["delay_seconds", "delaySeconds"]
            .iter()
            .find_map(|k| p.get(*k).and_then(Value::as_i64)),
        fire_at: s(p, &["fire_at", "fireAt"]),
        name: s(p, &["name"]),
        cron_expr: s(p, &["cron_expr", "cron"]),
        recurring: b(p, &["recurring"]),
        backend_id: s(p, &["backend_id", "backendId"]),
        model: s(p, &["model"]),
        reason: s(p, &["reason"]),
    })
}

fn changed(ctx: &Ctx) {
    scheduler_runner::wake();
    ctx.worker
        .emitter
        .emit(Event::Scheduler(Box::new(SchedUpdate::Fired)));
}

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match method {
        "schedule_wakeup" => wakeup(ctx, p).await,
        "routine.create" => create(ctx, p).await,
        "routine.update" => update(ctx, p).await,
        "routine.list" => {
            db(ctx, |db| {
                let rows = db.list_agent_scheduled_tasks().map_err(|e| e.to_string())?;
                to_value(rows.into_iter().map(|t| view(db, t)).collect::<Vec<_>>())
            })
            .await
        }
        "routine.delete" => delete(ctx, p).await,
        "routine.pause" => pause_resume(ctx, p, true).await,
        "routine.resume" => pause_resume(ctx, p, false).await,
        "routine.run" => run(ctx, p).await,
        _ => return None,
    })
}

/// The confirmation the chat got appears in it at once.
fn announce(ctx: &Ctx, out: Value, note: Option<claudette::model::ChatMessage>) -> Value {
    if let Some(note) = note {
        ctx.worker.emitter.emit(Event::SystemMessage(note));
    }
    out
}

async fn wakeup(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let prompt = need_string(p, "prompt")?;
    if prompt.trim().is_empty() {
        return Err("prompt is required".to_string());
    }
    let c = common(p)?;
    let fire_at = resolve_fire_at(c.delay_seconds, c.fire_at.as_deref())?;
    let out = db(ctx, move |db| {
        validate_new_workspace_target(db, &c.target)?;
        let task = db
            .create_agent_wakeup(
                &c.target,
                fire_at,
                prompt.trim(),
                c.reason.as_deref(),
                c.backend_id.as_deref(),
                c.model.as_deref(),
            )
            .map_err(|e| e.to_string())?;
        let note = post_creation_note(db, &task);
        Ok((to_value(view(db, task))?, note))
    })
    .await
    .map(|(out, note)| announce(ctx, out, note))?;
    changed(ctx);
    Ok(out)
}

async fn create(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    // `cron_expr` (alias `cron`) is read before the prompt.
    let cron = s(p, &["cron_expr"])
        .or_else(|| s(p, &["cron"]))
        .ok_or("missing cron_expr")?;
    let prompt = need_string(p, "prompt")?;
    if prompt.trim().is_empty() {
        return Err("prompt is required".to_string());
    }
    let c = common(p)?;
    let cron = cron.trim().to_string();
    let out = db(ctx, move |db| {
        validate_new_workspace_target(db, &c.target)?;
        let task = db
            .create_agent_cron_task(
                &c.target,
                c.name.as_deref(),
                &cron,
                prompt.trim(),
                c.recurring.unwrap_or(true),
                c.backend_id.as_deref(),
                c.model.as_deref(),
            )
            .map_err(|e| e.to_string())?;
        let note = post_creation_note(db, &task);
        Ok((to_value(view(db, task))?, note))
    })
    .await
    .map(|(out, note)| announce(ctx, out, note))?;
    changed(ctx);
    Ok(out)
}

async fn update(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = need_string(p, "id")?;
    let kind: ScheduledTaskKind = need_string(p, "kind")?.parse()?;
    let prompt = need_string(p, "prompt")?;
    if prompt.trim().is_empty() {
        return Err("prompt is required".to_string());
    }
    let c = common(p)?;
    let fire_at = match kind {
        ScheduledTaskKind::Wakeup => Some(resolve_fire_at(c.delay_seconds, c.fire_at.as_deref())?),
        ScheduledTaskKind::Cron => None,
    };
    let out = db(ctx, move |db| {
        validate_new_workspace_target(db, &c.target)?;
        let task = db.update_agent_scheduled_task(
            &id,
            &ScheduledTaskUpdate {
                target: &c.target,
                kind,
                name: c.name.as_deref(),
                prompt: prompt.trim(),
                fire_at,
                cron_expr: c.cron_expr.as_deref(),
                recurring: c.recurring.unwrap_or(true),
                backend_id: c.backend_id.as_deref(),
                model: c.model.as_deref(),
            },
        )?;
        to_value(view(db, task))
    })
    .await?;
    changed(ctx);
    Ok(out)
}

fn id_or_name(p: &Value) -> Result<String, String> {
    need_string(p, "id").or_else(|_| need_string(p, "name"))
}

async fn delete(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = id_or_name(p)?;
    let deleted = db(ctx, move |db| {
        db.delete_agent_scheduled_task(&id)
            .map_err(|e| e.to_string())
    })
    .await?;
    changed(ctx);
    Ok(json!({ "deleted": deleted }))
}

async fn pause_resume(ctx: &Ctx, p: &Value, pause: bool) -> Result<Value, String> {
    let id = id_or_name(p)?;
    let out = db(ctx, move |db| {
        let now = Utc::now();
        let task = if pause {
            db.pause_agent_scheduled_task(&id, now)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("scheduled routine not found: {id}"))?
        } else {
            let task = db
                .find_agent_scheduled_task(&id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("scheduled routine not found: {id}"))?;
            let next = resume_fire_time(&task, now)?;
            db.resume_agent_scheduled_task(&task.id, next, now)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("scheduled routine not found: {id}"))?
        };
        to_value(view(db, task))
    })
    .await?;
    changed(ctx);
    Ok(out)
}

async fn run(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = id_or_name(p)?;
    let live = Live(ctx.worker.clone());
    let result = scheduler_runner::run_now(&ctx.worker.db_path, Runner::global(), &live, &id).await;
    // The run was recorded either way: refresh the "last run" column.
    changed(ctx);
    result?;
    Ok(json!({ "ok": true }))
}
