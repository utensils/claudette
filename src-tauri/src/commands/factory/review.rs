//! Review runs. Each reviewer is a FRESH session tab in the worker's
//! workspace, created for the review and sent its first prompt at the
//! role's level (the default recipe's is `review`). Never reuse a session:
//! a review turn sent to a process spawned `full` keeps full access.
//!
//! T6b spawns one reviewer, the role's first agent. Fan-out and the merged
//! review are T11: [`spawn_review_with`] loops over [`reviewers`], so T11
//! widens that list and adds the merge run after the loop.

use std::path::Path;

use serde::Deserialize;
use tauri::AppHandle;

use claudette::factory::recipe::{PromptVars, ResolvedRole};
use claudette::factory::runs::PlanRun;
use claudette::factory::{FactoryError, state as fstate};
use claudette::model::{Factory, FactoryTask, RecipeAgent, RoleKind};

use super::host::{Host, TauriHost};
use super::orchestrator::{
    OrchResult, OrchestratorError, SpawnedRun, base_branch, case_insensitive_paths, codes, db_ok,
    deadline, fail_spawn, open, permission_for, plan_spawning, render, repository_not_found,
    resolve, reusable_workspace, send_spec, start_and_send, task_of,
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SpawnReviewInput {
    pub factory_id: String,
    pub task_id: String,
    /// A review role id; `None` picks the recipe's first review role.
    pub role_id: Option<String>,
    pub risks: Vec<String>,
    pub decided: Vec<String>,
}

/// The agents that review in this round. T11 returns every agent here.
fn reviewers(role: &ResolvedRole) -> Vec<RecipeAgent> {
    role.agents.iter().take(1).cloned().collect()
}

/// The tab name of a review session.
pub(crate) fn review_session_name(role: &ResolvedRole, agent: &RecipeAgent) -> String {
    let label = if !role.label.trim().is_empty() {
        role.label.trim().to_string()
    } else {
        role.id.clone()
    };
    match agent.model.as_deref().filter(|m| !m.trim().is_empty()) {
        Some(model) if role.agents.len() > 1 => format!("Review · {label} ({model})"),
        _ => format!("Review · {label}"),
    }
}

// Entry point for the MCP tools (T10), IPC/CLI (T9) and resume_factory (T6a).
#[allow(dead_code)]
pub(crate) async fn spawn_review(
    app: &AppHandle,
    input: SpawnReviewInput,
) -> OrchResult<Vec<SpawnedRun>> {
    spawn_review_with(&TauriHost::for_app(app), input).await
}

pub(crate) async fn spawn_review_with(
    host: &Host,
    input: SpawnReviewInput,
) -> OrchResult<Vec<SpawnedRun>> {
    let (factory, task, role, workspace, repo) = {
        let db = open(host)?;
        let factory = fstate::get_factory(&db, &input.factory_id)?;
        let task = task_of(&db, &factory, &input.task_id)?;
        // A workspace that was archived or deleted has nothing to review; it
        // is released so an implement run can start the task again.
        let workspace = reusable_workspace(&db, &task)?.ok_or_else(|| {
            OrchestratorError::new(
                codes::NO_WORKSPACE,
                format!(
                    "task {} has no usable workspace to review; start an implement run",
                    task.id
                ),
            )
        })?;
        let role = resolve(
            &factory,
            &review_role_id(&factory, input.role_id.as_deref())?,
            RoleKind::Review,
        )?;
        let repo = db_ok(db.get_repository(&factory.repository_id))?
            .ok_or_else(|| repository_not_found(&factory.repository_id))?;
        (factory, task, role, workspace, repo)
    };
    let mut vars = PromptVars::for_task(&factory, &task);
    vars.risks = input.risks.clone();
    vars.decided = input.decided.clone();
    vars.worktree_path = workspace.worktree_path.clone().unwrap_or_default();
    vars.branch = workspace.branch_name.clone();
    vars.base_branch = base_branch(&repo).await;
    let skills = host.skills(Path::new(&repo.path));
    let mut prompt = render(&role, &vars, &skills)?;
    if let Some(pr) = pr_line(&task) {
        prompt.push_str(&pr);
    }

    let mut spawned = Vec::new();
    for agent in reviewers(&role) {
        spawned
            .push(spawn_one(host, &factory, &task, &role, &agent, &workspace.id, &prompt).await?);
    }
    Ok(spawned)
}

fn review_role_id(factory: &Factory, role_id: Option<&str>) -> OrchResult<String> {
    match role_id.map(str::trim).filter(|r| !r.is_empty()) {
        Some(id) => Ok(id.to_string()),
        None => factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Review)
            .map(|r| r.id.clone())
            .ok_or_else(|| {
                FactoryError::UnknownRole {
                    role_id: "review".into(),
                    role_kind: RoleKind::Review,
                }
                .into()
            }),
    }
}

/// The prompt has no PR variable, so the PR goes on its own line.
fn pr_line(task: &FactoryTask) -> Option<String> {
    let url = task.pr_url.as_deref().filter(|u| !u.trim().is_empty())?;
    Some(format!("\n\n## Pull request\n\n{url}"))
}

async fn spawn_one(
    host: &Host,
    factory: &Factory,
    task: &FactoryTask,
    role: &ResolvedRole,
    agent: &RecipeAgent,
    workspace_id: &str,
    prompt: &str,
) -> OrchResult<SpawnedRun> {
    let permission = permission_for(role);
    let (run, guard) = {
        let db = open(host)?;
        plan_spawning(
            host,
            &db,
            PlanRun {
                factory_id: factory.id.clone(),
                task_id: Some(task.id.clone()),
                role_kind: RoleKind::Review,
                role_id: role.id.clone(),
                agent: agent.clone(),
                permission: Some(permission.clone()),
                deadline_at: deadline(role.timeout_minutes),
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: case_insensitive_paths(),
            },
        )?
    };
    let mut left_behind = None;
    let result = async {
        let session = host
            .create_session(workspace_id, &review_session_name(role, agent))
            .await
            .map_err(|e| OrchestratorError::new(codes::SESSION_CREATE_FAILED, e))?;
        left_behind = Some(format!("session {session}"));
        let spec = send_spec(agent, permission.clone());
        let started =
            start_and_send(host, &guard, &run, workspace_id, &session, prompt, &spec).await?;
        Ok(SpawnedRun {
            run: started,
            workspace_id: workspace_id.to_string(),
            chat_session_id: session,
        })
    }
    .await;
    match result {
        Ok(spawned) => {
            host.emit_factory_updated(&factory.id);
            Ok(spawned)
        }
        Err(e) => Err(fail_spawn(host, &run, e, left_behind.as_deref())),
    }
}
