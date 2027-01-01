//! Review runs. Each reviewer is a FRESH session tab in the worker's
//! workspace, created for the review and sent its first prompt at the
//! role's level, never above `review` (D30). Never reuse a session: a
//! review turn sent to a process spawned `full` keeps full access.
//!
//! A review role with several agents fans out: one reviewer per agent. The
//! round's gates (no worker run on the task, stage, factory status, budget)
//! are checked first; then the members are named and the review group is
//! sealed (`claudette::factory::review_merge`) BEFORE any is planned, so
//! the group always has its full size. A member that cannot be planned is
//! recorded and counts as failed; if none can, the group is abandoned
//! silently. A reviewer that fails to spawn is settled failed and the
//! others carry on. When every member has settled,
//! [`resolve_groups_with`] resolves the group once: a merge run when two or
//! more reports are valid, otherwise the one valid report or a failed
//! group. It runs from every lead-wake trigger (each settle enqueues one)
//! and from the supervisor, so a restart between the last settle and the
//! merge spawn is picked up on the next start or tick.
//!
//! An agent whose backend definitely cannot run (unknown, disabled, no API
//! key, unknown model) is replaced by the role's first usable `fallback`
//! not already reviewing, recorded as a `fallback_used` note; with none,
//! its run settles failed with `backend_unavailable`. A failed send is
//! retried once on such a fallback in a fresh tab; the abandoned tab is
//! archived and stays capped at `review` (D31). That holds as well for a
//! first prompt that waited for a bot (`waiting_sends.rs`).

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;
use tauri::AppHandle;

use claudette::factory::command_prompts;
use claudette::factory::recipe::{
    self, PromptVars, ResolvedRole, describe_standing_permissions_for,
};
use claudette::factory::review_merge::{
    self as groups, GroupOutcome, GroupState, MergeStart, ReviewGroup,
};
use claudette::factory::review_rounds::{self as rounds, RoundOpened};
use claudette::factory::runs::PlanRun;
use claudette::factory::waiting_sends::Standby;
use claudette::factory::{FactoryError, orchestration, state as fstate};
use claudette::model::{Factory, FactoryRun, FactoryTask, RecipeAgent, RoleKind, Workspace};

use super::host::BackendCheck;
use super::host::{Host, SendSpec, TauriHost};
use super::orchestrator::{
    OrchResult, OrchestratorError, SpawnedRun, SpawningGuard, WorkWorkspace, after_restore,
    base_branch, case_insensitive_paths, codes, db_ok, deadline, effective_task_base_branch,
    fail_spawn, open, permission_for, plan_spawning_by, repository_not_found, resolve, restored,
    send_checked, send_spec, start_and_send, task_of, work_workspace,
};
use super::wake;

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

/// The agents that review in this round: every agent of the role.
fn reviewers(role: &ResolvedRole) -> Vec<RecipeAgent> {
    role.agents.clone()
}

/// The agent a run will use, after checking its backend.
#[derive(Debug, Clone)]
struct AgentChoice {
    agent: RecipeAgent,
    /// The recipe's agent this one stands in for, and why.
    fallback_from: Option<(RecipeAgent, String)>,
    /// No usable agent: the run settles failed with this error.
    fail: Option<OrchestratorError>,
    /// Its only usable fallback already reviews: no run, recorded skipped.
    skip: Option<String>,
}

/// `agent` if its backend can run; on a definite cause (D36) the role's
/// first usable fallback not in `taken`; on a transient error, fail that
/// member with its error rather than switch model silently.
async fn choose_agent(
    host: &Host,
    role: &ResolvedRole,
    agent: &RecipeAgent,
    taken: &HashSet<String>,
) -> AgentChoice {
    let reason = match host.check_backend(agent).await {
        BackendCheck::Usable => {
            return AgentChoice {
                agent: agent.clone(),
                fallback_from: None,
                fail: None,
                skip: None,
            };
        }
        BackendCheck::Error(e) => {
            return AgentChoice {
                agent: agent.clone(),
                fallback_from: None,
                fail: Some(OrchestratorError::new(
                    codes::SEND_FAILED,
                    format!("could not check {}: {e}", groups::agent_label(agent)),
                )),
                skip: None,
            };
        }
        BackendCheck::Unavailable(reason) => reason,
    };
    match usable_fallback(host, role, &[agent], taken).await {
        Fallback::Found(fallback) => AgentChoice {
            agent: fallback,
            fallback_from: Some((agent.clone(), reason)),
            fail: None,
            skip: None,
        },
        Fallback::Taken(label) => AgentChoice {
            agent: agent.clone(),
            fallback_from: None,
            fail: None,
            skip: Some(format!("skipped: fallback already used by {label}")),
        },
        Fallback::None => AgentChoice {
            agent: agent.clone(),
            fallback_from: None,
            fail: Some(OrchestratorError::new(codes::BACKEND_UNAVAILABLE, reason)),
            skip: None,
        },
    }
}

enum Fallback {
    Found(RecipeAgent),
    /// The only usable fallbacks already review (this label).
    Taken(String),
    None,
}

/// The role's first fallback whose backend can run, that is none of
/// `excluding` and not already reviewing (`taken`, by label).
async fn usable_fallback(
    host: &Host,
    role: &ResolvedRole,
    excluding: &[&RecipeAgent],
    taken: &HashSet<String>,
) -> Fallback {
    let mut taken_label = None;
    for fallback in &role.fallback {
        if excluding.contains(&fallback) {
            continue;
        }
        if host.check_backend(fallback).await != BackendCheck::Usable {
            continue;
        }
        let label = groups::agent_label(fallback);
        if taken.contains(&label) {
            taken_label.get_or_insert(label);
            continue;
        }
        return Fallback::Found(fallback.clone());
    }
    taken_label.map_or(Fallback::None, Fallback::Taken)
}

fn note_fallback(
    host: &Host,
    run: &FactoryRun,
    from: &RecipeAgent,
    reason: &str,
    abandoned_session: Option<&str>,
) {
    if let Err(e) = open(host).and_then(|db| {
        Ok(groups::record_fallback(
            &db,
            run,
            from,
            reason,
            abandoned_session,
        )?)
    }) {
        tracing::warn!(target: "claudette::factory", run_id = %run.id, error = %e, "could not record the fallback");
    }
}

/// The tab name of a review session.
pub(crate) fn review_session_name(host: &Host, role: &ResolvedRole, agent: &RecipeAgent) -> String {
    claudette::factory::session_identity::review_session_name(
        role,
        &super::run_identity::agent_name(host, agent),
    )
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
    // A round whose reviewers settled is resolved before the loop's gate
    // reads it.
    resolve_rounds(host, &input.factory_id).await;
    let (factory, task, role, repo) = {
        let db = open(host)?;
        let factory = fstate::get_factory(&db, &input.factory_id)?;
        let task = task_of(&db, &factory, &input.task_id)?;
        let role = resolve(
            &factory,
            &review_role_id(&factory, input.role_id.as_deref())?,
            RoleKind::Review,
        )?;
        let repo = db_ok(db.get_repository(&factory.repository_id))?
            .ok_or_else(|| repository_not_found(&factory.repository_id))?;
        // The review loop's cap: refused before anything is restored.
        rounds::ensure_review_round_allowed(&db, &factory.recipe, &task, &role.id)?;
        (factory, task, role, repo)
    };
    let ws_id = task.workspace_id.clone().ok_or_else(|| {
        OrchestratorError::new(
            codes::NO_WORKSPACE,
            format!(
                "task {} has no workspace to review; start an implement run",
                task.id
            ),
        )
    })?;
    // A review needs the worker's code as much as a fix round does (D41):
    // an archived workspace is restored, never released.
    let (found, restore_lock) = work_workspace(host, &task, &ws_id, "review").await?;
    let mut vars = PromptVars::for_task(&factory, &task);
    vars.risks = input.risks.clone();
    vars.decided = input.decided.clone();
    vars.worktree_path = found.row().worktree_path.clone().unwrap_or_default();
    vars.branch = found.row().branch_name.clone();
    let repo_base = base_branch(&repo).await;
    vars.base_branch = effective_task_base_branch(&factory, &repo).await;
    vars.target_branch = Some(repo_base.clone());
    vars.standing_permissions = describe_standing_permissions_for(
        &factory.permissions,
        factory.delivery_mode,
        RoleKind::Review,
        factory.integration_branch.as_deref(),
        Some(&repo_base),
    );
    let skills = host.skills(Path::new(&repo.path));
    // Rendered now to refuse a bad prompt before anything is restored.
    let command_text = |name: &str| host.command_text(Path::new(&repo.path), name);
    member_prompts(&role, &vars, &skills, &command_text)?;
    if matches!(found, WorkWorkspace::Archived(_)) {
        // What would refuse the round anyway, read first: nothing is
        // restored for a review that cannot start.
        let db = open(host)?;
        if groups::review_in_progress(&db, &factory.id, &task.id)? {
            return Err(review_in_progress(&task.id));
        }
        groups::ensure_review_can_start(&db, &task)?;
    }
    let (workspace, was_restored) = restored(host, &task, found, "review").await?;
    drop(restore_lock);
    vars.worktree_path = workspace.worktree_path.clone().unwrap_or_default();
    vars.branch = workspace.branch_name.clone();
    let noted = after_restore(was_restored, &workspace);
    let role = if factory.recipe.workflow_lua.is_some() {
        let diff =
            super::lua_workflow::collect_diff_context(&vars.worktree_path, &vars.base_branch).await;
        let db = open(host).map_err(&noted)?;
        let next_round = rounds::task_loop(&db, &factory.recipe, &task, Some(&role.id))
            .map(|s| s.next_round())
            .unwrap_or(1);
        let outcome =
            super::lua_workflow::apply_select_review_hook(&db, &factory, &task, &diff, next_round);
        let resolved_role = if outcome.applied {
            match outcome.resolve_role(&factory, &role.id) {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(
                        target: "claudette::factory",
                        factory_id = %factory.id,
                        task_id = %task.id,
                        error = %e,
                        "could not resolve Lua select_review role; keeping default review role"
                    );
                    role
                }
            }
        } else {
            role
        };
        if let Some(auto_rounds) = outcome.auto_rounds {
            super::lua_workflow::apply_review_auto_rounds_override(
                &db,
                &factory,
                &task,
                &resolved_role,
                auto_rounds,
            );
        }
        resolved_role
    } else {
        role
    };
    // The round's commits, read now: a git failure leaves them unknown.
    let (head_sha, base_sha) = host
        .branch_shas(
            workspace.worktree_path.as_deref().unwrap_or_default(),
            &vars.base_branch,
        )
        .await;
    // From round 2, the ledger and what this round reviews.
    vars.prior_rounds = open(host)
        .and_then(|db| {
            let state = rounds::task_loop(&db, &factory.recipe, &task, Some(&role.id))?;
            Ok(rounds::prior_for_next_round(
                &db,
                &state,
                head_sha.as_deref(),
            )?)
        })
        .map_err(&noted)?;
    let prompts = member_prompts(&role, &vars, &skills, &command_text).map_err(&noted)?;
    let shas = (head_sha, base_sha);
    review_in(host, factory, task, role, &workspace, prompts, shas)
        .await
        .map_err(&noted)
}

/// One reviewer's first message, and its form for an agent that cannot
/// run slash commands when the prompt is one.
#[derive(Debug, Clone)]
pub(crate) struct MemberPrompt {
    pub text: String,
    pub without_commands: Option<String>,
}

impl MemberPrompt {
    /// What `agent` is sent: an agent whose resolved harness cannot run
    /// slash commands (the member, a fallback standing in for it, or the
    /// merge run's) never gets a bare `/command` line.
    pub fn for_agent(&self, host: &Host, agent: &RecipeAgent) -> &str {
        match &self.without_commands {
            Some(plain) if host.lacks_slash_commands(agent) => plain,
            _ => &self.text,
        }
    }
}

/// Each reviewer's first message, in the role's agent order: the member's
/// own prompt when it has one (`member_prompt`), else the role's. A fallback
/// agent is sent the prompt of the member it stands in for, in the form its
/// harness can run: for a command prompt, the command file's text
/// (`command_text`), else the reviewer brief with the command as its focus.
fn member_prompts(
    role: &ResolvedRole,
    vars: &PromptVars,
    skills: &dyn recipe::SkillLookup,
    command_text: &dyn Fn(&str) -> Option<String>,
) -> OrchResult<Vec<MemberPrompt>> {
    let invalid =
        |e: recipe::RecipeError| OrchestratorError::new(codes::PROMPT_INVALID, e.to_string());
    (0..reviewers(role).len().max(1))
        .map(|i| {
            let text = recipe::render_member_prompt(role, i, vars, skills)
                .map_err(invalid)?
                .text;
            let file = command_prompts::command_name(&recipe::member_prompt(role, i))
                .and_then(|name| command_text(&name));
            let without_commands = command_prompts::render_member_prompt_without_commands(
                role,
                i,
                vars,
                skills,
                file.as_deref(),
            )
            .map_err(invalid)?
            .map(|p| p.text);
            Ok(MemberPrompt {
                text,
                without_commands,
            })
        })
        .collect()
}

/// Start the review round for `task` in its usable `workspace`: claim the
/// round, then run its reviewers. A round claimed but never started is
/// closed as abandoned (it does not count).
async fn review_in(
    host: &Host,
    factory: Factory,
    task: FactoryTask,
    role: ResolvedRole,
    workspace: &Workspace,
    prompts: Vec<MemberPrompt>,
    shas: (Option<String>, Option<String>),
) -> OrchResult<Vec<SpawnedRun>> {
    let mut claimed = None;
    let result = review_round(
        host,
        &factory,
        &task,
        &role,
        workspace,
        &prompts,
        shas,
        &mut claimed,
    )
    .await;
    let spawned_any = matches!(&result, Ok(s) if !s.is_empty());
    if let (Some((key, opened)), false) = (&claimed, spawned_any) {
        let reason = match &result {
            Err(e) => e.to_string(),
            Ok(_) => "no reviewer started".to_string(),
        };
        if let Err(e) = open(host).and_then(|db| {
            Ok(rounds::abandon_round(
                &db,
                &factory.id,
                &task.id,
                key,
                opened,
                &reason,
            )?)
        }) {
            tracing::warn!(target: "claudette::factory", error = %e, "could not close an abandoned review round");
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn review_round(
    host: &Host,
    factory: &Factory,
    task: &FactoryTask,
    role: &ResolvedRole,
    workspace: &Workspace,
    prompts: &[MemberPrompt],
    shas: (Option<String>, Option<String>),
    claimed: &mut Option<(String, RoundOpened)>,
) -> OrchResult<Vec<SpawnedRun>> {
    let (factory, task, role) = (factory.clone(), task.clone(), role.clone());
    let agents = reviewers(&role);
    let grouped = agents.len() > 1;
    // D35: one review round per task, a group or a single reviewer.
    if open(host).and_then(|db| Ok(groups::review_in_progress(&db, &factory.id, &task.id)?))? {
        return Err(review_in_progress(&task.id));
    }

    // Choose each member's agent. Two members never review on one model: a
    // fallback already in use is skipped.
    let mut taken: HashSet<String> = agents.iter().map(groups::agent_label).collect();
    let mut choices = Vec::new();
    for agent in &agents {
        let choice = choose_agent(host, &role, agent, &taken).await;
        if choice.fallback_from.is_some() {
            taken.insert(groups::agent_label(&choice.agent));
        }
        choices.push(choice);
    }

    // Name the members and seal the group BEFORE planning any, so the group
    // always has its full size and a refused plan cannot shorten it.
    let member_ids: Vec<String> = agents
        .iter()
        .map(|_| uuid::Uuid::new_v4().to_string())
        .collect();
    let group = grouped.then(|| ReviewGroup {
        group_id: groups::new_group_id(),
        factory_id: factory.id.clone(),
        task_id: Some(task.id.clone()),
        role_id: role.id.clone(),
        members: member_ids.clone(),
        sealed_at: String::new(),
    });
    // The gates a plan would apply, BEFORE sealing: a round that cannot
    // start leaves no group behind.
    open(host).and_then(|db| Ok(groups::ensure_review_can_start(&db, &task)?))?;
    // Claim the round (once per round number, so two racing spawns claim
    // one) with its reviewers and commits, before any is planned.
    {
        let db = open(host)?;
        let state = rounds::ensure_review_round_allowed(&db, &factory.recipe, &task, &role.id)?;
        let opened = RoundOpened {
            round: state.next_round(),
            epoch: state.epoch,
            role_id: role.id.clone(),
            group_id: group.as_ref().map(|g| g.group_id.clone()),
            members: member_ids.clone(),
            labels: choices
                .iter()
                .map(|c| groups::agent_label(&c.agent))
                .collect(),
            head_sha: shas.0.clone(),
            base_sha: shas.1.clone(),
            loop_on: state.is_on(),
        };
        match rounds::claim_round(&db, &factory.id, &task.id, &opened)? {
            Some(key) => *claimed = Some((key, opened)),
            None => return Err(review_in_progress(&task.id)),
        }
    }
    if let Some(group) = &group {
        let sealed = open(host).and_then(|db| Ok(groups::seal_group(&db, group)?))?;
        if sealed == groups::SealOutcome::ReviewInProgress {
            return Err(OrchestratorError::new(
                codes::REVIEW_IN_PROGRESS,
                format!("task {} already has a review in progress", task.id),
            ));
        }
    }

    let mut planned: Vec<(FactoryRun, SpawningGuard<'_>, AgentChoice, &MemberPrompt)> = Vec::new();
    let mut first_error = None;
    for (index, (id, choice)) in member_ids.into_iter().zip(choices).enumerate() {
        if let Some(reason) = &choice.skip {
            if let Some(group) = &group {
                record_unplanned(host, group, &id, &choice.agent, reason);
            }
            first_error.get_or_insert_with(|| {
                OrchestratorError::new(codes::BACKEND_UNAVAILABLE, reason.clone())
            });
            continue;
        }
        match plan_member(
            host,
            &factory,
            &task,
            &role,
            &choice.agent,
            id.clone(),
            !grouped,
        ) {
            Ok((run, guard)) => planned.push((run, guard, choice, &prompts[index])),
            Err(e) => {
                if let Some(group) = &group {
                    record_unplanned(
                        host,
                        group,
                        &id,
                        &choice.agent,
                        &format!("not started: {e}"),
                    );
                }
                first_error.get_or_insert(e);
            }
        }
    }
    if planned.is_empty() {
        let err = first_error.expect("a role has at least one agent");
        if let Some(group) = &group {
            // Nothing started: close the group silently, so the lead gets
            // the error now, no wake line later, and the task stays free.
            let abandoned = groups::GroupOutcome::Abandoned {
                reason: err.to_string(),
            };
            if let Err(e) =
                open(host).and_then(|db| Ok(groups::record_outcome(&db, group, &abandoned)?))
            {
                tracing::warn!(target: "claudette::factory", error = %e, "could not abandon a review group");
            }
        }
        return Err(err);
    }

    let mut spawned = Vec::new();
    let mut last_error = None;
    for (run, guard, choice, prompt) in &planned {
        if let Some((from, reason)) = &choice.fallback_from {
            note_fallback(host, run, from, reason, None);
        }
        if let Some(err) = &choice.fail {
            last_error = Some(fail_spawn(host, run, err.clone(), None));
            continue;
        }
        match spawn_member(
            host,
            guard,
            run,
            &role,
            &choice.agent,
            &workspace.id,
            prompt,
            &mut taken,
        )
        .await
        {
            Ok(s) => spawned.push(s),
            Err(e) => last_error = Some(e),
        }
    }
    match (spawned.is_empty(), last_error.or(first_error)) {
        (true, Some(e)) => Err(e),
        _ => Ok(spawned),
    }
}

fn review_in_progress(task_id: &str) -> OrchestratorError {
    OrchestratorError::new(
        codes::REVIEW_IN_PROGRESS,
        format!("task {task_id} already has a review in progress"),
    )
}

fn record_unplanned(
    host: &Host,
    group: &ReviewGroup,
    member_id: &str,
    agent: &RecipeAgent,
    reason: &str,
) {
    if let Err(e) = open(host).and_then(|db| {
        Ok(groups::record_member_unplanned(
            &db, group, member_id, agent, reason,
        )?)
    }) {
        tracing::warn!(target: "claudette::factory", error = %e, "could not record an unplanned reviewer");
    }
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

fn plan_member<'a>(
    host: &'a Host,
    factory: &Factory,
    task: &FactoryTask,
    role: &ResolvedRole,
    agent: &RecipeAgent,
    run_id: String,
    single: bool,
) -> OrchResult<(FactoryRun, SpawningGuard<'a>)> {
    let db = open(host)?;
    let req = PlanRun {
        factory_id: factory.id.clone(),
        task_id: Some(task.id.clone()),
        role_kind: RoleKind::Review,
        role_id: role.id.clone(),
        agent: agent.clone(),
        permission: Some(permission_for(role)),
        deadline_at: deadline(role.timeout_minutes),
        choice_reason: None,
        parent_run_id: None,
        case_insensitive_paths: case_insensitive_paths(),
    };
    let planned = plan_spawning_by(host, || {
        // Re-checked under the spawning lock, so two single-agent rounds
        // racing past the first check plan one run (a group's seal does
        // this for groups).
        if single && groups::has_unsettled_review(&db, &task.id)? {
            return Err(review_in_progress(&task.id));
        }
        Ok(Some(orchestration::plan_run_guarded_as(&db, req, run_id)?))
    })?;
    Ok(planned.expect("a planned member"))
}

/// A run on its fallback agent, whose new session has no prompt yet.
pub(super) struct MovedRun {
    pub run: FactoryRun,
    pub session: String,
    pub agent: RecipeAgent,
    pub spec: SendSpec,
}

/// The agents a run of this round may not fall back to, before any fell back:
/// the round's reviewers. A merge run may use any.
pub(super) fn taken_at_start(run: &FactoryRun, role: &ResolvedRole) -> HashSet<String> {
    if run.role_kind == RoleKind::MergeReview {
        return HashSet::new();
    }
    reviewers(role).iter().map(groups::agent_label).collect()
}

/// The agents that the other reviewers of the run's group run on now.
fn taken_by_others(host: &Host, run: &FactoryRun) -> OrchResult<Vec<String>> {
    let db = open(host)?;
    let Some(group) = groups::group_of_member(&db, &run.factory_id, &run.id)? else {
        return Ok(Vec::new());
    };
    let mut labels = Vec::new();
    for id in group.members.iter().filter(|id| **id != run.id) {
        // One that was never planned has no run.
        if let Some(other) = db_ok(db.get_factory_run(id))? {
            labels.push(groups::run_label(&other));
        }
    }
    Ok(labels)
}

/// D36: a send that fails (sign-in, quota) is retried once on the role's
/// first usable fallback, in a fresh session at `review`. This moves the run
/// there; the caller sends. `None` when no fallback is usable.
#[allow(clippy::too_many_arguments)]
pub(super) async fn move_to_fallback(
    host: &Host,
    run: &FactoryRun,
    role: &ResolvedRole,
    agent: &RecipeAgent,
    workspace_id: &str,
    session: &str,
    reason: &str,
    taken: &mut HashSet<String>,
    left_behind: &mut Option<String>,
) -> OrchResult<Option<MovedRun>> {
    *left_behind = Some(format!("session {session}"));
    let choosing = host.runtime().falling_back.lock().await;
    taken.extend(taken_by_others(host, run)?);
    let Fallback::Found(fallback) = usable_fallback(host, role, &[agent], taken).await else {
        return Ok(None);
    };
    // No other member may now fall back to it as well.
    taken.insert(groups::agent_label(&fallback));
    let name = if run.role_kind == RoleKind::MergeReview {
        format!(
            "{} · {}",
            claudette::factory::session_identity::merge_session_name(role),
            super::run_identity::agent_name(host, &fallback)
        )
    } else {
        review_session_name(host, role, &fallback)
    };
    let retry = host
        .create_session(workspace_id, &name)
        .await
        .map_err(|e| OrchestratorError::new(codes::SESSION_CREATE_FAILED, e))?;
    *left_behind = Some(format!("sessions {session} and {retry}"));
    host.runtime().membership.bind(&retry);
    let rebound =
        open(host).and_then(|db| Ok(groups::rebind_run(&db, &run.id, &retry, &fallback)?))?;
    drop(choosing);
    // The abandoned tab was sent the review prompt: it stays capped through
    // the note, and is archived.
    note_fallback(host, &rebound, agent, reason, Some(session));
    if let Err(err) = host.archive_session(session).await {
        tracing::warn!(target: "claudette::factory", error = %err, "could not archive the abandoned review tab");
    }
    Ok(Some(MovedRun {
        run: rebound,
        session: retry,
        spec: send_spec(&fallback, permission_for(role)),
        agent: fallback,
    }))
}

/// Create a fresh session for a planned review or merge run and send it
/// its prompt at the role's (capped) level. A failure settles the run.
#[allow(clippy::too_many_arguments)]
async fn spawn_member(
    host: &Host,
    guard: &SpawningGuard<'_>,
    run: &FactoryRun,
    role: &ResolvedRole,
    agent: &RecipeAgent,
    workspace_id: &str,
    prompt: &MemberPrompt,
    taken: &mut HashSet<String>,
) -> OrchResult<SpawnedRun> {
    let name = if run.role_kind == RoleKind::MergeReview {
        claudette::factory::session_identity::merge_session_name(role)
    } else {
        review_session_name(host, role, agent)
    };
    let mut left_behind = None;
    let result = async {
        let session = host
            .create_session(workspace_id, &name)
            .await
            .map_err(|e| OrchestratorError::new(codes::SESSION_CREATE_FAILED, e))?;
        left_behind = Some(format!("session {session}"));
        let spec = send_spec(agent, permission_for(role));
        let first = prompt.for_agent(host, agent);
        let standby = Standby {
            role: role.clone(),
            agent: agent.clone(),
            text: prompt.text.clone(),
            without_commands: prompt.without_commands.clone(),
        };
        match start_and_send(
            host,
            guard,
            run,
            workspace_id,
            &session,
            first,
            &spec,
            Some(&standby),
        )
        .await
        {
            Ok(started) => Ok(SpawnedRun {
                run: started,
                workspace_id: workspace_id.to_string(),
                chat_session_id: session,
            }),
            Err(e) if e.code == codes::SEND_FAILED => {
                let Some(to) = move_to_fallback(
                    host,
                    run,
                    role,
                    agent,
                    workspace_id,
                    &session,
                    &e.message,
                    taken,
                    &mut left_behind,
                )
                .await?
                else {
                    return Err(e);
                };
                let first = prompt.for_agent(host, &to.agent);
                send_checked(host, &to.run, &to.session, first, &to.spec).await?;
                Ok(SpawnedRun {
                    run: to.run,
                    workspace_id: workspace_id.to_string(),
                    chat_session_id: to.session,
                })
            }
            Err(e) => Err(e),
        }
    }
    .await;
    match result {
        Ok(spawned) => {
            host.emit_factory_updated(&run.factory_id);
            Ok(spawned)
        }
        Err(e) => Err(fail_spawn(host, run, e, left_behind.as_deref())),
    }
}

// ----- resolving groups -----

/// Resolve every review group of every factory that is still open: the
/// supervisor's catch-up at startup and on each tick.
/// `include_ended`: also completed and archived factories (once, at
/// launch: a group left open when its factory ended resolves without a
/// merge). The tick looks at active and paused factories only.
pub(crate) async fn resolve_all_groups(host: &Host, include_ended: bool) {
    let factories = match open(host).and_then(|db| db_ok(db.list_factories())) {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(target: "claudette::factory", error = %e, "could not list factories to resolve review groups");
            return;
        }
    };
    for factory in factories {
        if include_ended
            || matches!(
                factory.status,
                claudette::model::FactoryStatus::Active | claudette::model::FactoryStatus::Paused
            )
        {
            resolve_groups_with(host, &factory.id).await;
        }
    }
}

/// Resolve the factory's unresolved review groups whose members have all
/// settled. Never fails; errors are logged and retried on the next trigger.
pub(crate) async fn resolve_groups_with(host: &Host, factory_id: &str) {
    let unresolved = match open(host).and_then(|db| Ok(groups::unresolved_groups(&db, factory_id)?))
    {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!(target: "claudette::factory", factory_id = %factory_id, error = %e, "could not read review groups");
            return;
        }
    };
    for group in unresolved {
        if let Err(e) = resolve_group(host, &group).await {
            tracing::warn!(
                target: "claudette::factory",
                group_id = %group.group_id,
                error = %e,
                "could not resolve a review group; retrying on the next trigger"
            );
        }
    }
    resolve_rounds(host, factory_id).await;
}

/// Resolve the factory's review rounds whose reviewers (and merge run)
/// have settled: after the groups, so a round sees its group's outcome.
/// Wakes the lead when a round with a loop resolved. Never fails; errors
/// are logged and retried on the next trigger.
pub(crate) async fn resolve_rounds(host: &Host, factory_id: &str) {
    let lock = super::review_loop::resolve_rounds_lock(factory_id);
    let _guard = lock.lock().await;
    match rounds::resolve::sweep(host.db_path(), factory_id, chrono::Utc::now()).await {
        Ok(resolved) if !resolved.is_empty() => {
            let effects =
                super::review_loop::apply_lua_after_review_with(host, factory_id, &resolved).await;
            if !effects.suppressed_ask_tasks.is_empty() {
                // Close any loop-opened ask that Lua `after_review` superseded.
                let _ =
                    rounds::resolve::sweep(host.db_path(), factory_id, chrono::Utc::now()).await;
            }
            archive_resolved_round_sessions(host, &resolved).await;
            host.emit_factory_updated(factory_id);
            for r in resolved
                .iter()
                .filter(|r| r.asked && !effects.suppressed_ask_tasks.contains(&r.task_id))
            {
                let title = open(host)
                    .ok()
                    .and_then(|db| db.get_factory_task(&r.task_id).ok().flatten())
                    .map(|t| format!("Review loop needs your call: {}", t.title))
                    .unwrap_or_else(|| "Review loop needs your call".to_string());
                host.notify_owner_action(factory_id, &title, false);
            }
            for (title, is_approval) in effects.owner_notifications {
                host.notify_owner_action(factory_id, &title, is_approval);
            }
            if resolved.iter().any(|r| r.loop_on) || effects.wake_lead {
                wake::enqueue_with(host, factory_id);
            }
        }
        Ok(_) => {
            let notifications =
                super::review_loop::enforce_pending_owner_approvals_with(host, factory_id);
            if !notifications.is_empty() {
                host.emit_factory_updated(factory_id);
                for (title, is_approval) in notifications {
                    host.notify_owner_action(factory_id, &title, is_approval);
                }
            }
        }
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            factory_id = %factory_id,
            error = %e,
            "could not resolve review rounds; retrying on the next trigger"
        ),
    }
}

/// Archive the review and merge-review tabs of every round that just resolved,
/// freeing their UI tabs and any lingering agent state. Transcripts remain
/// persisted and one click away from Factory views (which restore on open).
async fn archive_resolved_round_sessions(host: &Host, resolved: &[rounds::resolve::ResolvedRound]) {
    let mut seen = HashSet::new();
    for round in resolved {
        for session_id in &round.chat_session_ids {
            if !seen.insert(session_id.as_str()) {
                continue;
            }
            archive_round_session(host, session_id).await;
        }
    }
}

/// Archive a single resolved review-round session unless the user currently has
/// it focused or its agent is not idle (a still-wrapping turn is deferred and
/// archived when its turn finishes).
pub(super) async fn archive_round_session(host: &Host, session_id: &str) {
    let busy = async || host.session(session_id).await.is_some_and(|l| !l.idle());
    if host.focused_session_id().as_deref() == Some(session_id) {
        return;
    }
    if busy().await {
        host.runtime()
            .deferred_round_archives
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session_id.to_string());
        // The turn may have ended since it was read, and found nothing
        // deferred. Whoever takes the deferral archives the session.
        if busy().await || !take_deferred_archive(host, session_id) {
            return;
        }
    }
    match open(host).and_then(|db| db_ok(db.get_chat_session(session_id))) {
        Ok(Some(s)) if s.status != claudette::model::SessionStatus::Archived => {}
        Ok(_) => return,
        // Says nothing about the session. Archiving reads it again, and
        // fails by itself when it can't.
        Err(err) => tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %session_id,
            error = %err,
            "could not read whether a review round tab is archived; archiving it"
        ),
    }
    if let Err(err) = host.archive_session(session_id).await {
        tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %session_id,
            error = %err,
            "could not archive resolved review round tab"
        );
    }
}

/// Take the session's deferred archive, if it has one. The caller that gets
/// it must archive the session.
pub(super) fn take_deferred_archive(host: &Host, session_id: &str) -> bool {
    host.runtime()
        .deferred_round_archives
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(session_id)
}

async fn resolve_group(host: &Host, group: &ReviewGroup) -> OrchResult<()> {
    let state = groups::group_state(&open(host)?, group, chrono::Utc::now())?;
    let (role, valid) = match state {
        GroupState::Resolved | GroupState::Pending => return Ok(()),
        GroupState::Outcome(outcome) => {
            record(host, group, &outcome)?;
            return Ok(());
        }
        GroupState::Merge { role, valid } => (role, valid),
    };
    let none_taken = HashSet::new();
    let choice = choose_agent(host, &role, &groups::merge_agent(&role), &none_taken).await;
    let mut refused = None;
    let planned = plan_spawning_by(host, || {
        let db = open(host)?;
        match groups::start_group_merge(
            &db,
            group,
            &role,
            choice.agent.clone(),
            deadline(role.timeout_minutes),
        )? {
            MergeStart::Started(run) => Ok(Some(*run)),
            MergeStart::Refused(decision) if groups::refusal_is_final(&decision) => {
                refused = Some("budget reached".to_string());
                Ok(None)
            }
            // Paused: wait for resume. Resolved or not ready: nothing to do.
            _ => Ok(None),
        }
    })?;
    if let Some(reason) = refused {
        let outcome = GroupOutcome::MergeRefused {
            valid: valid.iter().map(|r| r.id.clone()).collect(),
            reason,
        };
        record(host, group, &outcome)?;
        return Ok(());
    }
    let Some((run, guard)) = planned else {
        return Ok(());
    };
    if let Some((from, reason)) = &choice.fallback_from {
        note_fallback(host, &run, from, reason, None);
    }
    if let Some(err) = choice.fail.clone().or_else(|| {
        choice
            .skip
            .clone()
            .map(|r| OrchestratorError::new(codes::BACKEND_UNAVAILABLE, r))
    }) {
        fail_spawn(host, &run, err, None);
        return Ok(());
    }
    let result = merge_prompt(host, group, &role, &run).await;
    match result {
        Ok((workspace, prompt)) => {
            // A failure settles the merge run; its settle tells the lead.
            let _ = spawn_member(
                host,
                &guard,
                &run,
                &role,
                &choice.agent,
                &workspace.id,
                &prompt,
                &mut HashSet::new(),
            )
            .await;
        }
        Err(e) => {
            fail_spawn(host, &run, e, None);
        }
    }
    Ok(())
}

fn record(host: &Host, group: &ReviewGroup, outcome: &GroupOutcome) -> OrchResult<()> {
    if groups::record_outcome(&open(host)?, group, outcome)? {
        host.emit_factory_updated(&group.factory_id);
        wake::enqueue_with(host, &group.factory_id);
    }
    Ok(())
}

/// The merge run's workspace and prompt: the brief, then the members'
/// validated reports (never transcripts), every one of them: the input
/// grows with the panel.
async fn merge_prompt(
    host: &Host,
    group: &ReviewGroup,
    role: &ResolvedRole,
    merge_run: &FactoryRun,
) -> OrchResult<(Workspace, MemberPrompt)> {
    let (factory, task, repo) = {
        let db = open(host)?;
        let factory = fstate::get_factory(&db, &group.factory_id)?;
        let task = task_of(&db, &factory, group.task_id.as_deref().unwrap_or_default())?;
        let repo = db_ok(db.get_repository(&factory.repository_id))?
            .ok_or_else(|| repository_not_found(&factory.repository_id))?;
        (factory, task, repo)
    };
    let ws_id = task.workspace_id.clone().ok_or_else(|| {
        OrchestratorError::new(
            codes::NO_WORKSPACE,
            format!("task {} has no usable workspace", task.id),
        )
    })?;
    // Archived while the reviewers ran: restored, never released (D41).
    let (found, restore_lock) = work_workspace(host, &task, &ws_id, "merge review").await?;
    let (workspace, _) = restored(host, &task, found, "merge review").await?;
    drop(restore_lock);
    let mut vars = PromptVars::for_task(&factory, &task);
    vars.worktree_path = workspace.worktree_path.clone().unwrap_or_default();
    vars.branch = workspace.branch_name.clone();
    let repo_base = base_branch(&repo).await;
    vars.base_branch = effective_task_base_branch(&factory, &repo).await;
    vars.target_branch = Some(repo_base.clone());
    vars.standing_permissions = describe_standing_permissions_for(
        &factory.permissions,
        factory.delivery_mode,
        RoleKind::MergeReview,
        factory.integration_branch.as_deref(),
        Some(&repo_base),
    );
    let skills = host.skills(Path::new(&repo.path));
    // From round 2, the merger sees the ledger too.
    vars.prior_rounds = {
        let db = open(host)?;
        let state = rounds::task_loop(&db, &factory.recipe, &task, Some(&group.role_id))?;
        match state
            .rounds
            .iter()
            .rev()
            .find(|r| r.opened.group_id.as_deref() == Some(group.group_id.as_str()))
        {
            Some(r) => {
                rounds::prior_for_round(&db, &state, r.opened.round, r.opened.head_sha.as_deref())?
            }
            None => String::new(),
        }
    };
    // The labels, ids and tallies recorded with the merge run, not a second
    // computation: the merger sees the ids its report is checked against.
    let (inputs, tallies) = groups::planned_merge_inputs(&open(host)?, merge_run)?;
    let invalid =
        |e: recipe::RecipeError| OrchestratorError::new(codes::PROMPT_INVALID, e.to_string());
    // Reviewers are named by backend/model, not `reviewer-N` (D36).
    let finish = |rendered: String| {
        let mut prompt = groups::label_merge_prompt(&rendered, &inputs.labels);
        prompt.push_str("\n\n");
        prompt.push_str(&groups::panel_section(&tallies, &inputs));
        if !inputs.omitted.is_empty() {
            let omitted = format!(
                "These reports are over the report size limit and are not included; say so in \
                 `summary`: {}",
                inputs.omitted.join(", ")
            );
            prompt.push_str("\n\n");
            prompt.push_str(&claudette::factory::xml::block(
                "reports_left_out",
                &omitted,
            ));
        }
        prompt
    };
    let rendered = recipe::render_merge_prompt(role, &vars, &inputs.reports, &skills)
        .map_err(invalid)?
        .text;
    // A merge agent that cannot run slash commands gets the command's text,
    // or the merge brief with the command as its focus.
    let file = command_prompts::merge_command(role)
        .and_then(|name| host.command_text(Path::new(&repo.path), &name));
    let without_commands = command_prompts::render_merge_prompt_without_commands(
        role,
        &vars,
        &inputs.reports,
        &skills,
        file.as_deref(),
    )
    .map_err(invalid)?
    .map(|p| finish(p.text));
    Ok((
        workspace,
        MemberPrompt {
            text: finish(rendered),
            without_commands,
        },
    ))
}
