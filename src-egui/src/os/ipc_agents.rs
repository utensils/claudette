//! Agent, session, directory and workspace-cleanup methods of the CLI IPC
//! socket, with stable params (names, aliases, result shapes,
//! error wording. Every mutation emits the event the GUI path emits so the
//! window stays in sync.

use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

use super::ipc::{Ctx, db, hydrate, need_string, session_id_param, to_value};
use crate::backend::{Event, cleanup, steer, turn};

pub const METHODS: &[&str] = &[
    "get_subagent_runs",
    "resolve_subagent_model",
    "stop_agent_background_task",
    "rename_chat_session",
    "archive_chat_session",
    "reset_agent_session",
    "delete_workspaces_bulk",
    "steer_queued_chat_message",
    "list_session_additional_dirs",
    "add_session_additional_dir",
    "remove_session_additional_dir",
    "clear_session_additional_dirs",
];

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match method {
        "get_subagent_runs" => subagent_runs(ctx, p).await,
        "resolve_subagent_model" => resolve_model(ctx, p).await,
        "stop_agent_background_task" => stop_background_task(ctx, p).await,
        "rename_chat_session" => rename(ctx, p).await,
        "archive_chat_session" => archive(ctx, p).await,
        "reset_agent_session" => reset(ctx, p).await,
        "delete_workspaces_bulk" => bulk_delete(ctx, p).await,
        "steer_queued_chat_message" => steer_queued(ctx, p).await,
        "list_session_additional_dirs"
        | "add_session_additional_dir"
        | "remove_session_additional_dir"
        | "clear_session_additional_dirs" => dirs(ctx, method, p).await,
        _ => return None,
    })
}

async fn subagent_runs(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    db(ctx, move |db| {
        db.list_subagent_runs(&id)
            .map_err(|e| e.to_string())
            .and_then(to_value)
    })
    .await
}

/// `commands::session_dirs::worktree_path_for_session`.
fn worktree_for_session(
    db: &claudette::db::Database,
    session_id: &str,
) -> Option<std::path::PathBuf> {
    let session = db.get_chat_session(session_id).ok().flatten()?;
    let ws = db
        .list_workspaces()
        .ok()?
        .into_iter()
        .find(|w| w.id == session.workspace_id)?;
    ws.worktree_path.map(std::path::PathBuf::from)
}

async fn resolve_model(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    let opt = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_owned);
    let (subagent_type, input_model, parent_model) = (
        opt("subagent_type"),
        opt("input_model"),
        opt("parent_model"),
    );
    db(ctx, move |db| {
        let worktree = worktree_for_session(db, &id);
        to_value(claudette::agent::subagent_model::resolve_for_worktree(
            worktree.as_deref(),
            subagent_type.as_deref(),
            input_model.as_deref(),
            parent_model.as_deref(),
        ))
    })
    .await
}

async fn stop_background_task(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    let task_id = need_string(p, "task_id")?;
    crate::backend::background_tasks::stop(&ctx.worker, id, task_id, false).await?;
    Ok(Value::Null)
}

async fn rename(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    let name = p
        .get("name")
        .and_then(Value::as_str)
        .ok_or("missing name")?
        .to_string();
    crate::backend::data::rename_session(&ctx.worker, id, &name).await?;
    Ok(json!({ "ok": true }))
}

async fn archive(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    // Historical default: always leave a fresh placeholder session behind.
    let auto_replace = p
        .get("autoReplace")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let cs = id.clone();
    let session = db(ctx, move |db| {
        db.get_chat_session(&cs)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Session not found".to_string())
    })
    .await?;
    let workspace_id = session.workspace_id;
    let fresh =
        crate::backend::data::archive_session(&ctx.worker, workspace_id, id, auto_replace).await?;
    let live = ctx.snapshot.lock().map(|s| s.clone()).unwrap_or_default();
    to_value(fresh.map(|s| hydrate(s, &live)))
}

async fn reset(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    turn::reset_session(&ctx.worker, id).await?;
    Ok(json!({ "ok": true }))
}

async fn bulk_delete(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let ids: Vec<String> = match p.get("ids") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("invalid `ids`: {e}"))?,
        None => return Err("missing `ids`".to_string()),
    };
    let report = cleanup::delete(&ctx.worker, &ids, &AtomicBool::new(false), |_, _| {}).await?;
    to_value(report)
}

async fn steer_queued(ctx: &Ctx, p: &Value) -> Result<Value, String> {
    let id = session_id_param(p)?;
    let send = super::ipc_send::parse(p)?;
    let request = steer::Request {
        cli: super::ipc_send::cli(&send),
        prompt: send.content,
        attachments: send.attachments,
        turn: None,
    };
    let checkpoint = steer::steer_with_checkpoint(&ctx.worker, &id, request).await?;
    to_value(checkpoint)
}

async fn dirs(ctx: &Ctx, method: &str, p: &Value) -> Result<Value, String> {
    use claudette::session_dirs as sd;
    let id = session_id_param(p)?;
    let path = match method {
        "add_session_additional_dir" | "remove_session_additional_dir" => {
            Some(need_string(p, "path")?)
        }
        _ => None,
    };
    let mutates = method != "list_session_additional_dirs";
    let method = method.to_string();
    let cs = id.clone();
    let (value, dirs) = db(ctx, move |db| {
        let wt = worktree_for_session(db, &cs);
        let value = match method.as_str() {
            "list_session_additional_dirs" => to_value(sd::list_session_dirs(db, &cs)?)?,
            "add_session_additional_dir" => to_value(sd::add_session_dir(
                db,
                &cs,
                path.as_deref().unwrap_or_default(),
                wt.as_deref(),
            )?)?,
            "remove_session_additional_dir" => to_value(sd::remove_session_dir(
                db,
                &cs,
                path.as_deref().unwrap_or_default(),
                wt.as_deref(),
            )?)?,
            _ => to_value(sd::clear_session_dirs(db, &cs)?)?,
        };
        Ok((value, sd::list_session_dirs(db, &cs)?))
    })
    .await?;
    if mutates {
        ctx.worker.emitter.emit(Event::SessionDirs {
            chat_session_id: id,
            dirs,
        });
    }
    Ok(value)
}
