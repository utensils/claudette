//! Lead operations: the board and journal moves a factory's lead makes,
//! shared by the CLI/IPC (T9) and the agent MCP tools (T10) so both have
//! the same checks and side effects.
//!
//! Each operation is a host-generic `*_with(&impl FactoryHost, ..)` (the
//! tested function) plus a thin `*_inner(&AppHandle, &AppState, ..)`.
//! Every call names its `factory_id` and refuses a task or run of another
//! factory with `not_found`, writing nothing. A successful mutation
//! announces the factory once (`FactoryHost::factory_updated`, the
//! `factory-updated` event); reads and refusals announce nothing. Errors
//! are [`CommandError`] (`{code, message}`). There are no Tauri commands
//! here: the UI never moves cards (D4).

use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use claudette::db::Database;
use claudette::factory::routing::{RoleOption, list_role_options};
use claudette::factory::{FactoryError, journal, runs, state};
use claudette::model::{
    Factory, FactoryEvent, FactoryRun, FactoryTask, RoleKind, RunStatus, TaskStage,
};

use super::manage::{CmdResult, CommandError, FactoryHost, TauriHost};
use crate::state::AppState;

fn open(path: &Path) -> CmdResult<Database> {
    Database::open(path).map_err(|e| FactoryError::from(e).into())
}

fn not_found(what: &'static str, id: &str) -> CommandError {
    FactoryError::NotFound {
        what,
        id: id.to_string(),
    }
    .into()
}

fn factory(db: &Database, factory_id: &str) -> CmdResult<Factory> {
    Ok(state::get_factory(db, factory_id)?)
}

/// `task_id`, if it exists and belongs to `factory_id`; `not_found`
/// otherwise (the same answer for a missing task and another factory's).
fn scoped_task(db: &Database, factory_id: &str, task_id: &str) -> CmdResult<FactoryTask> {
    factory(db, factory_id)?;
    match db.get_factory_task(task_id).map_err(FactoryError::from)? {
        Some(t) if t.factory_id == factory_id => Ok(t),
        _ => Err(not_found("task", task_id)),
    }
}

/// As [`scoped_task`], for a run.
fn scoped_run(db: &Database, factory_id: &str, run_id: &str) -> CmdResult<FactoryRun> {
    factory(db, factory_id)?;
    match db.get_factory_run(run_id).map_err(FactoryError::from)? {
        Some(r) if r.factory_id == factory_id => Ok(r),
        _ => Err(not_found("run", run_id)),
    }
}

// ----- tasks -----

/// Move a task between board stages (`state::move_task`). Core refusals
/// keep their codes (`illegal_stage_move`, `stage_conflict`,
/// `dependencies_unmet`, `task_has_active_run`).
pub(crate) fn move_task_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    to: TaskStage,
    reason: Option<&str>,
) -> CmdResult<FactoryTask> {
    let db = open(host.db_path())?;
    scoped_task(&db, factory_id, task_id)?;
    let task = state::move_task(&db, task_id, to, reason)?;
    host.factory_updated(factory_id);
    if to == TaskStage::Done {
        host.wake_lead(factory_id);
    }
    Ok(task)
}

/// [`move_task_with`] as the lead's `task_update` tool makes it: a move to
/// `done` is refused with `approval_required` unless the owner approved the
/// task's current round, or auto-approval stands on a review of `head` (the
/// task branch's commit now), checked in the same transaction as the move
/// (`state::move_task_for_agent`). The CLI and the app call
/// [`move_task_with`]: they are the owner's (D32).
pub(crate) fn move_task_for_agent_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    to: TaskStage,
    reason: Option<&str>,
    head: Option<&str>,
) -> CmdResult<FactoryTask> {
    let db = open(host.db_path())?;
    scoped_task(&db, factory_id, task_id)?;
    let task = state::move_task_for_agent(&db, task_id, to, reason, head)?;
    host.factory_updated(factory_id);
    Ok(task)
}

/// Flag a task as blocked with `reason`, or clear the flag with `None`.
pub(crate) fn set_task_blocked_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    reason: Option<&str>,
) -> CmdResult<FactoryTask> {
    let db = open(host.db_path())?;
    scoped_task(&db, factory_id, task_id)?;
    let task = match reason {
        Some(r) => state::set_blocked(&db, task_id, r)?,
        None => state::clear_blocked(&db, task_id)?,
    };
    host.factory_updated(factory_id);
    Ok(task)
}

/// Issue and PR links for [`link_task_with`]. A field left out (or JSON
/// `null`) leaves that link as it is. A number or URL given alone keeps the
/// other half of the same link.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LinkInput {
    pub issue_number: Option<i64>,
    pub issue_url: Option<String>,
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
}

/// Set the task's issue and/or PR link; only the given fields change. An
/// empty input changes nothing and announces nothing.
pub(crate) fn link_task_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    link: LinkInput,
) -> CmdResult<FactoryTask> {
    let db = open(host.db_path())?;
    let mut task = scoped_task(&db, factory_id, task_id)?;
    let issue = link.issue_number.is_some() || link.issue_url.is_some();
    let pr = link.pr_number.is_some() || link.pr_url.is_some();
    if issue {
        task = state::link_issue(
            &db,
            task_id,
            link.issue_number.or(task.issue_number),
            link.issue_url.as_deref().or(task.issue_url.as_deref()),
        )?;
    }
    if pr {
        task = state::link_pr(
            &db,
            task_id,
            link.pr_number.or(task.pr_number),
            link.pr_url.as_deref().or(task.pr_url.as_deref()),
        )?;
    }
    if issue || pr {
        host.factory_updated(factory_id);
    }
    Ok(task)
}

/// Link the factory's pull request (for integration-branch delivery). Only
/// the given fields change, and `pr_number` is extracted from `pr_url` when
/// omitted. An empty input is refused with `invalid`.
pub(crate) fn link_factory_pr_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    pr_number: Option<i64>,
    pr_url: Option<&str>,
) -> CmdResult<Factory> {
    let trimmed_url = pr_url.map(str::trim).filter(|u| !u.is_empty());
    if pr_number.is_none() && trimmed_url.is_none() {
        return Err(
            FactoryError::Invalid("nothing to link: pass pr_number or pr_url".into()).into(),
        );
    }
    if pr_url.is_some() && trimmed_url.is_none() {
        return Err(FactoryError::Invalid("pr_url is empty".into()).into());
    }
    let db = open(host.db_path())?;
    let current = factory(&db, factory_id)?;
    let effective_url = trimmed_url.or(current.pr_url.as_deref());
    let effective_number = pr_number
        .or_else(|| trimmed_url.and_then(claudette::factory::orchestration::pr_number_from_url))
        .or(current.pr_number);
    let updated = state::link_factory_pr(&db, factory_id, effective_number, effective_url)?;
    host.factory_updated(factory_id);
    Ok(updated)
}

// ----- journal -----
//
// `journal::*` itself refuses an unknown factory (`not_found`) and empty
// text (`invalid`) before writing, so these add only the announcement.

/// `text` trimmed, refused when empty: checked here for decisions because
/// an appended reason would otherwise make an empty decision look filled.
fn non_empty(text: &str) -> CmdResult<&str> {
    let t = text.trim();
    if t.is_empty() {
        return Err(FactoryError::Invalid("text is empty".into()).into());
    }
    Ok(t)
}

/// Record a numbered decision. The core journal has no reason field, so a
/// `reason` is appended to the body as `"\n\nReason: …"`. The returned
/// event's `seq` is the D-number.
pub(crate) fn record_decision_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    text: &str,
    reason: Option<&str>,
) -> CmdResult<FactoryEvent> {
    record_task_decision_with(host, factory_id, None, text, reason)
}

/// [`record_decision_with`], tied to a task of the factory when `task_id`
/// is given: the event carries it, so the task's drawer lists the decision.
/// Core refuses a task of another factory with `not_found`.
pub(crate) fn record_task_decision_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: Option<&str>,
    text: &str,
    reason: Option<&str>,
) -> CmdResult<FactoryEvent> {
    let text = non_empty(text)?;
    let body = match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => format!("{text}\n\nReason: {r}"),
        None => text.to_string(),
    };
    let db = open(host.db_path())?;
    let event = journal::record_decision(&db, factory_id, task_id, &body)?;
    host.factory_updated(factory_id);
    Ok(event)
}

/// Open an owner action (something only the owner can do).
pub(crate) fn add_owner_action_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    text: &str,
) -> CmdResult<FactoryEvent> {
    add_task_owner_action_with(host, factory_id, None, text)
}

/// Open an owner action, linked to a task of the factory when `task_id` is
/// given (an approval request, D32). Core refuses a task of another factory
/// with `not_found`.
pub(crate) fn add_task_owner_action_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: Option<&str>,
    text: &str,
) -> CmdResult<FactoryEvent> {
    let db = open(host.db_path())?;
    let event = journal::add_owner_action(&db, factory_id, task_id, text)?;
    host.factory_updated(factory_id);
    host.notify_owner_action(factory_id, &event.body, task_id.is_some());
    Ok(event)
}

/// Record a lesson for future sessions.
pub(crate) fn record_lesson_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    text: &str,
) -> CmdResult<FactoryEvent> {
    let db = open(host.db_path())?;
    let event = journal::record_lesson(&db, factory_id, None, text)?;
    host.factory_updated(factory_id);
    Ok(event)
}

// ----- reads -----

/// A run's outcome as the lead sees it: the validated report only, never
/// transcript text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct RunReport {
    pub run_id: String,
    pub task_id: Option<String>,
    pub role_id: String,
    pub role_kind: RoleKind,
    pub status: RunStatus,
    pub error: Option<String>,
    pub report: Option<serde_json::Value>,
    pub chat_session_id: Option<String>,
    pub workspace_id: Option<String>,
}

pub(crate) fn run_report_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    run_id: &str,
) -> CmdResult<RunReport> {
    let db = open(host.db_path())?;
    let run = scoped_run(&db, factory_id, run_id)?;
    Ok(RunReport {
        run_id: run.id,
        task_id: run.task_id,
        role_id: run.role,
        role_kind: run.role_kind,
        status: run.status,
        error: run.error,
        report: run.report,
        chat_session_id: run.chat_session_id,
        workspace_id: run.workspace_id,
    })
}

/// The roles the lead may spawn runs for, from the factory's own recipe.
pub(crate) fn role_options_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
) -> CmdResult<Vec<RoleOption>> {
    let db = open(host.db_path())?;
    Ok(list_role_options(&factory(&db, factory_id)?.recipe))
}

/// What the lead's `roles` tool returns: the role menu and the factory's
/// current guidance on choosing between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct RoleMenu {
    pub guidance: String,
    pub roles: Vec<RoleOption>,
    /// Each review role's loop, by role id, in one line: how many rounds
    /// run without asking and what happens after. A review role with none
    /// states the no-loop policy (`review_rounds::no_loop_policy`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub review_loops: std::collections::BTreeMap<String, String>,
}

pub(crate) fn role_menu_with<H: FactoryHost>(host: &H, factory_id: &str) -> CmdResult<RoleMenu> {
    let db = open(host.db_path())?;
    let recipe = factory(&db, factory_id)?.recipe;
    Ok(RoleMenu {
        roles: list_role_options(&recipe),
        review_loops: claudette::factory::review_rounds::review_loop_lines(&recipe),
        guidance: recipe.guidance,
    })
}

/// The factory's runs, oldest first; with `task_id`, only that task's.
pub(crate) fn list_runs_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: Option<&str>,
) -> CmdResult<Vec<FactoryRun>> {
    let db = open(host.db_path())?;
    match task_id {
        Some(t) => {
            scoped_task(&db, factory_id, t)?;
            Ok(runs::list_runs_for_task(&db, t)?)
        }
        None => {
            factory(&db, factory_id)?;
            Ok(runs::list_runs(&db, factory_id)?)
        }
    }
}

// ----- app forms (T9/T10 call these; unused until they land) -----

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn move_task_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    task_id: &str,
    to: TaskStage,
    reason: Option<&str>,
) -> CmdResult<FactoryTask> {
    move_task_with(&TauriHost { app, state }, factory_id, task_id, to, reason)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn set_task_blocked_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    task_id: &str,
    reason: Option<&str>,
) -> CmdResult<FactoryTask> {
    set_task_blocked_with(&TauriHost { app, state }, factory_id, task_id, reason)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn link_task_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    task_id: &str,
    link: LinkInput,
) -> CmdResult<FactoryTask> {
    link_task_with(&TauriHost { app, state }, factory_id, task_id, link)
}

pub(crate) fn link_factory_pr_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    pr_number: Option<i64>,
    pr_url: Option<&str>,
) -> CmdResult<Factory> {
    link_factory_pr_with(&TauriHost { app, state }, factory_id, pr_number, pr_url)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn record_decision_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    text: &str,
    reason: Option<&str>,
) -> CmdResult<FactoryEvent> {
    record_decision_with(&TauriHost { app, state }, factory_id, text, reason)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn add_owner_action_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    text: &str,
) -> CmdResult<FactoryEvent> {
    add_owner_action_with(&TauriHost { app, state }, factory_id, text)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn record_lesson_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    text: &str,
) -> CmdResult<FactoryEvent> {
    record_lesson_with(&TauriHost { app, state }, factory_id, text)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn run_report_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    run_id: &str,
) -> CmdResult<RunReport> {
    run_report_with(&TauriHost { app, state }, factory_id, run_id)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn role_options_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
) -> CmdResult<Vec<RoleOption>> {
    role_options_with(&TauriHost { app, state }, factory_id)
}

#[allow(dead_code)] // Called by T9 (IPC/CLI) and T10 (MCP tools).
pub(crate) fn list_runs_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    task_id: Option<&str>,
) -> CmdResult<Vec<FactoryRun>> {
    list_runs_with(&TauriHost { app, state }, factory_id, task_id)
}

#[cfg(test)]
mod tests;
