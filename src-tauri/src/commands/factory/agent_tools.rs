//! The factory tools of the built-in MCP server, as the app runs them.
//!
//! The bridge sink calls [`list`] for `tools/list` and [`call`] for a
//! factory tool call, with the chat session its bridge belongs to. Who may
//! do what is decided in `claudette::agent_mcp::tools::factory`
//! (`authorize`), which also derives the factory from the caller and checks
//! every id. This module only executes the authorized call: one existing
//! factory function per call (T6a `manage`, T6b `orchestrator`/`review`,
//! T6c `lead_ops`), and maps the result to compact JSON.

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use claudette::agent_mcp::protocol::BridgeResponse;
use claudette::agent_mcp::tools::factory::{self as tools, FactoryCall, TaskLink, ToolError};
use claudette::db::Database;
use claudette::factory::runs::SettleResult;
use claudette::model::{FactoryTask, TaskStage};

use super::host::{Host, TauriHost as OrchestratorHost};
use super::lead_ops::{self, LinkInput};
use super::manage::{self, CommandError, FactoryHost as ManageHost};
use super::orchestrator::{self, OrchestratorError, ResumeRunInput, SpawnRunInput, SpawnedRun};
use super::review::{self, SpawnReviewInput};
use crate::state::AppState;

/// `tools/list`: the factory tools `chat_session_id` may use. An error
/// lists none (the grandchild treats a failed reply as "no tools").
pub(crate) fn list(db_path: &Path, chat_session_id: &str) -> BridgeResponse {
    list_with(
        &super::host::app_runtime().membership,
        db_path,
        chat_session_id,
    )
}

/// [`list`] against a given membership. While no factory run was ever
/// written there is nothing to list, and no database is opened.
pub(crate) fn list_with(
    membership: &claudette::factory::membership::Membership,
    db_path: &Path,
    chat_session_id: &str,
) -> BridgeResponse {
    if !membership.may_have_any_run() {
        return BridgeResponse::data("factory tools", Value::Array(Vec::new()));
    }
    let listed = Database::open(db_path)
        .map_err(ToolError::from)
        .and_then(|db| tools::listing(&db, chat_session_id));
    match listed {
        Ok(entries) => BridgeResponse::data("factory tools", Value::Array(entries)),
        Err(e) => {
            tracing::warn!(
                target: "claudette::agent_mcp",
                chat_session_id,
                error = %e,
                "could not list factory tools"
            );
            BridgeResponse::err(e.to_json_string())
        }
    }
}

/// A factory tool call from `chat_session_id`'s bridge.
pub(crate) async fn call(
    app: &AppHandle,
    chat_session_id: &str,
    name: &str,
    arguments: Value,
) -> BridgeResponse {
    let orchestrator = OrchestratorHost::for_app(app);
    let state = app.state::<AppState>();
    let manager = manage::TauriHost { app, state: &state };
    let result = dispatch(&orchestrator, &manager, chat_session_id, name, arguments).await;
    match result {
        Ok(data) => BridgeResponse::data(name.to_string(), data),
        Err(e) => {
            tracing::info!(
                target: "claudette::agent_mcp",
                tool = name,
                chat_session_id,
                code = %e.code,
                "factory tool refused"
            );
            BridgeResponse::err(e.to_json_string())
        }
    }
}

/// Authorize, then execute. The database connection is closed before any
/// await.
pub(crate) async fn dispatch<M: ManageHost>(
    orchestrator: &Host,
    manager: &M,
    chat_session_id: &str,
    name: &str,
    arguments: Value,
) -> Result<Value, ToolError> {
    let call = {
        let db = Database::open(manager.db_path())?;
        tools::authorize(&db, chat_session_id, name, arguments)?
    };
    execute(orchestrator, manager, call).await
}

fn command(e: CommandError) -> ToolError {
    ToolError::new(&e.code, e.message)
}

fn orchestration(e: OrchestratorError) -> ToolError {
    ToolError::new(e.code, e.message)
}

fn value(v: impl Serialize) -> Result<Value, ToolError> {
    serde_json::to_value(v).map_err(|e| ToolError::new("internal", e.to_string()))
}

fn task_line(task: &FactoryTask) -> Value {
    json!({
        "task_id": task.id,
        "title": task.title,
        "stage": task.stage,
        "risk": task.risk,
        "blocked": task.blocked_reason,
    })
}

fn spawned_line(s: &SpawnedRun) -> Value {
    json!({
        "run_id": s.run.id,
        "task_id": s.run.task_id,
        "role_id": s.run.role,
        "status": s.run.status,
        "workspace_id": s.workspace_id,
        "chat_session_id": s.chat_session_id,
    })
}

fn settled_line(s: &SettleResult) -> Value {
    json!({
        "run_id": s.run.id,
        "status": s.run.status,
        "newly_settled": s.newly_settled,
    })
}

async fn execute<M: ManageHost>(
    orchestrator: &Host,
    manager: &M,
    call: FactoryCall,
) -> Result<Value, ToolError> {
    match call {
        FactoryCall::Status { factory_id } => {
            let mut snap = {
                let db = Database::open(manager.db_path())?;
                manage::get_factory_status_in(&db, &factory_id).map_err(command)?
            };
            snap.pending_requests =
                super::subagent_prompts::pending_summaries_with(orchestrator, &factory_id).await;
            value(snap)
        }
        FactoryCall::TaskCreate { task } => {
            let task = manage::create_factory_task_with(manager, task).map_err(command)?;
            Ok(task_line(&task))
        }
        FactoryCall::TaskUpdate {
            factory_id,
            task_id,
            patch,
            link,
            blocked,
            stage,
        } => {
            let head = match &stage {
                Some((TaskStage::Done, _)) => {
                    super::state_machine::task_head(orchestrator, &task_id).await
                }
                _ => None,
            };
            task_update(
                manager,
                &factory_id,
                &task_id,
                patch,
                link,
                blocked,
                stage,
                head.as_deref(),
            )
        }
        FactoryCall::TaskRestart {
            factory_id,
            task_id,
            reason,
        } => {
            let done = super::task_restart::restart_task_with(
                manager,
                orchestrator,
                &factory_id,
                &task_id,
                &reason,
                claudette::factory::task_restart::RestartBy::Agent,
            )
            .await
            .map_err(command)?;
            Ok(json!({
                "task_id": done.restart.task.id,
                "stage": done.restart.task.stage,
                "decision": done.restart.event.seq.map(|n| format!("D{n}")),
                "detached_workspace": done.restart.workspace,
                "old_workspace": done.old_workspace,
                "archive_error": done.archive_error,
            }))
        }
        FactoryCall::RunSpawn {
            factory_id,
            task_id,
            role_id,
            choice_reason,
            risks,
            decided,
        } => {
            let input = SpawnRunInput {
                factory_id,
                task_id,
                role_id,
                choice_reason,
                risks,
                decided,
            };
            let spawned = orchestrator::spawn_run_with(orchestrator, input)
                .await
                .map_err(orchestration)?;
            Ok(spawned_line(&spawned))
        }
        FactoryCall::RunResume {
            factory_id: _,
            run_id,
            blocking_findings,
            note,
        } => {
            let input = ResumeRunInput {
                run_id,
                blocking_findings,
                note,
            };
            let spawned = orchestrator::resume_run_with(orchestrator, input)
                .await
                .map_err(orchestration)?;
            Ok(spawned_line(&spawned))
        }
        FactoryCall::RunStop {
            factory_id: _,
            run_id,
            reason,
        } => {
            let settled = orchestrator::stop_run_with(orchestrator, &run_id, reason)
                .await
                .map_err(orchestration)?;
            Ok(settled_line(&settled))
        }
        FactoryCall::RunPendingRequests { factory_id, run_id } => {
            let pending = super::subagent_prompts::list_pending_with(
                orchestrator,
                &factory_id,
                run_id.as_deref(),
            )
            .await?;
            Ok(json!({ "requests": pending }))
        }
        FactoryCall::RunRespond {
            factory_id,
            run_id,
            request_id,
            answers,
            approved,
            note,
        } => {
            let outcome = super::subagent_prompts::respond_with(
                orchestrator,
                &factory_id,
                super::subagent_prompts::RespondInput {
                    run_id,
                    request_id,
                    answers,
                    approved,
                    note,
                },
            )
            .await?;
            value(outcome)
        }
        FactoryCall::ReviewSpawn {
            factory_id,
            task_id,
            role_id,
            risks,
            decided,
        } => {
            let input = SpawnReviewInput {
                factory_id,
                task_id,
                role_id,
                risks,
                decided,
            };
            let runs = review::spawn_review_with(orchestrator, input)
                .await
                .map_err(orchestration)?;
            Ok(json!({ "runs": runs.iter().map(spawned_line).collect::<Vec<_>>() }))
        }
        FactoryCall::RunReport { factory_id, run_id } => {
            value(lead_ops::run_report_with(manager, &factory_id, &run_id).map_err(command)?)
        }
        // The tool also carries the recipe's guidance; the CLI's
        // `factory roles` output keeps its shape (a plain list).
        FactoryCall::Roles { factory_id } => {
            value(lead_ops::role_menu_with(manager, &factory_id).map_err(command)?)
        }
        FactoryCall::DecisionRecord {
            factory_id,
            task_id,
            text,
            reason,
        } => {
            let event = lead_ops::record_task_decision_with(
                manager,
                &factory_id,
                task_id.as_deref(),
                &text,
                reason.as_deref(),
            )
            .map_err(command)?;
            Ok(json!({
                "decision": event.seq.map(|n| format!("D{n}")),
                "event_id": event.id,
            }))
        }
        FactoryCall::OwnerActionAdd {
            factory_id,
            task_id,
            text,
        } => {
            let event = lead_ops::add_task_owner_action_with(
                manager,
                &factory_id,
                task_id.as_deref(),
                &text,
            )
            .map_err(command)?;
            Ok(json!({ "action_id": event.id }))
        }
        FactoryCall::LessonRecord { factory_id, text } => {
            let event =
                lead_ops::record_lesson_with(manager, &factory_id, &text).map_err(command)?;
            Ok(json!({ "event_id": event.id }))
        }
        FactoryCall::FactoryLinkPr {
            factory_id,
            pr_number,
            pr_url,
        } => {
            let updated =
                lead_ops::link_factory_pr_with(manager, &factory_id, pr_number, pr_url.as_deref())
                    .map_err(command)?;
            Ok(json!({
                "factory_id": updated.id,
                "pr_number": updated.pr_number,
                "pr_url": updated.pr_url,
            }))
        }
        FactoryCall::ReportSubmit {
            chat_session_id,
            report,
        } => {
            let settled = orchestrator::submit_report_with(orchestrator, &chat_session_id, report)
                .map_err(orchestration)?;
            let mut line = settled_line(&settled);
            // A stop or timeout can settle the run between authorization
            // and this call; then the report was not recorded.
            line["next"] = json!(if settled.newly_settled {
                "Your report is recorded. Stop now."
            } else {
                "Your run had already ended; the report was not recorded. Stop now."
            });
            Ok(line)
        }
    }
}

/// `task_update`: definition, links, blocked, stage, in that order. Stops
/// at the first error, whose message then says what was already applied.
///
/// A move to `done` goes first instead: it is the one part that needs the
/// owner's approval, checked inside the move's own transaction, and a
/// refused move must leave nothing of the call behind.
#[allow(clippy::too_many_arguments)]
fn task_update<M: ManageHost>(
    manager: &M,
    factory_id: &str,
    task_id: &str,
    patch: Option<claudette::factory::state::TaskPatch>,
    link: Option<TaskLink>,
    blocked: Option<Option<String>>,
    stage: Option<(TaskStage, Option<String>)>,
    head: Option<&str>,
) -> Result<Value, ToolError> {
    let mut applied: Vec<&str> = Vec::new();
    let mut last = None;
    let partial = |e: CommandError, applied: &[&str]| {
        let mut err = command(e);
        if !applied.is_empty() {
            err.message = format!("{} (already applied: {})", err.message, applied.join(", "));
        }
        err
    };
    let move_to = |(to, reason): (TaskStage, Option<String>)| {
        lead_ops::move_task_for_agent_with(
            manager,
            factory_id,
            task_id,
            to,
            reason.as_deref(),
            head,
        )
    };
    let (finish, stage) = match stage {
        Some((TaskStage::Done, reason)) => (Some((TaskStage::Done, reason)), None),
        other => (None, other),
    };
    if let Some(done) = finish {
        last = Some(move_to(done).map_err(|e| partial(e, &applied))?);
        applied.push("stage");
    }
    if let Some(patch) = patch {
        last = Some(
            manage::update_factory_task_with(manager, task_id, patch)
                .map_err(|e| partial(e, &applied))?,
        );
        applied.push("definition");
    }
    if let Some(link) = link {
        let input = LinkInput {
            issue_number: link.issue_number,
            issue_url: link.issue_url,
            pr_number: link.pr_number,
            pr_url: link.pr_url,
        };
        last = Some(
            lead_ops::link_task_with(manager, factory_id, task_id, input)
                .map_err(|e| partial(e, &applied))?,
        );
        applied.push("links");
    }
    if let Some(reason) = blocked {
        last = Some(
            lead_ops::set_task_blocked_with(manager, factory_id, task_id, reason.as_deref())
                .map_err(|e| partial(e, &applied))?,
        );
        applied.push("blocked");
    }
    if let Some(stage) = stage {
        last = Some(move_to(stage).map_err(|e| partial(e, &applied))?);
    }
    // `authorize` refuses an update that changes nothing.
    last.map(|task| task_line(&task))
        .ok_or_else(|| ToolError::new("invalid", "task_update: nothing to change"))
}

#[cfg(test)]
mod tests;
