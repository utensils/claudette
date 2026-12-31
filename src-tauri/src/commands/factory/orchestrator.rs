//! Run orchestration: spawning worker runs, fix rounds, reports, stops, and
//! what a chat turn end means for a factory run. Reviews are in `review.rs`,
//! waking the lead in `wake.rs`, the periodic checks in `supervisor.rs`.
//!
//! Every public operation has an `&AppHandle` form (for the MCP tools and
//! the IPC/CLI) and a `*_with(&Host, ..)` form the tests drive with a fake
//! host. Policy lives in `claudette::factory`; this module sequences the
//! core calls around workspace, session and send side effects.
//!
//! A spawn, in order: validate and render the prompt (nothing created yet),
//! `plan_run` (leases, gate, stage move), create the workspace or session,
//! `mark_running`, send. From `plan_run` until the send returns the run id
//! is in the runtime's spawning set, which `reconcile` leaves alone. Any
//! failure after `plan_run` settles the run `failed` (which releases its
//! leases) and leaves whatever was created for inspection.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use claudette::agent::{AgentEvent, StreamEvent};
use claudette::agent_host::turn;
use claudette::db::Database;
use claudette::factory::orchestration::{self as orch, TurnEnd, TurnEndAction};
use claudette::factory::recipe::{
    self, PromptVars, ResolvedRole, describe_standing_permissions_for,
};
use claudette::factory::runs::{self, PlanRun, RunOutcome, SettleResult};
use claudette::factory::{FactoryError, state as fstate};
use claudette::model::{
    BlockingFinding, DeliveryMode, Factory, FactoryRun, FactoryTask, PromptSource, RecipeAgent,
    RoleKind, RunStatus, SessionStatus,
};

use super::host::{FactoryRuntime, Host, RestoreError, SendSpec, TauriHost};
pub(super) use super::waiting_sends::send_checked;
use super::waiting_sends::send_first;
use super::wake;
use claudette::factory::waiting_sends::Standby;
use claudette::factory::workspace_hold::WorkspaceHold;

// ----- errors -----

/// Error codes the orchestrator adds to [`FactoryError`]'s. Every error a
/// caller sees is `{code, message}` with a code from one of the two lists.
pub(crate) mod codes {
    /// The role's prompt names an unknown skill, command or builtin (D15).
    pub const PROMPT_INVALID: &str = "prompt_invalid";
    /// The role is not of the kind the operation spawns.
    pub const WRONG_ROLE_KIND: &str = "wrong_role_kind";
    /// Creating the worker workspace failed.
    pub const WORKSPACE_CREATE_FAILED: &str = "workspace_create_failed";
    /// Creating a chat session failed.
    pub const SESSION_CREATE_FAILED: &str = "session_create_failed";
    /// Sending the prompt into the session failed.
    pub const SEND_FAILED: &str = "send_failed";
    /// The session has no unsettled factory run.
    pub const NO_ACTIVE_RUN: &str = "no_active_run";
    /// The task has no workspace attached, so there is nothing to review.
    pub const NO_WORKSPACE: &str = "no_workspace";
    /// The task's workspace cannot be used and was not replaced (D41): it
    /// is archived and its branch is gone or the restore failed, it has no
    /// worktree, or a fix round's task has none. Any spawn kind.
    pub const WORKSPACE_UNRECOVERABLE: &str = "workspace_unrecoverable";
    /// The run to resume is not settled yet.
    pub const PARENT_NOT_SETTLED: &str = "parent_not_settled";
    /// The agent's backend is not usable (not configured, disabled) and the
    /// role names no usable fallback.
    pub const BACKEND_UNAVAILABLE: &str = "backend_unavailable";
    /// The task already has an open review group (D35).
    pub const REVIEW_IN_PROGRESS: &str = "review_in_progress";

    /// Every code above, for callers that document or match them (T9, T10).
    #[allow(dead_code)]
    pub const ALL: &[&str] = &[
        PROMPT_INVALID,
        WRONG_ROLE_KIND,
        WORKSPACE_CREATE_FAILED,
        SESSION_CREATE_FAILED,
        SEND_FAILED,
        NO_ACTIVE_RUN,
        NO_WORKSPACE,
        WORKSPACE_UNRECOVERABLE,
        PARENT_NOT_SETTLED,
        BACKEND_UNAVAILABLE,
        REVIEW_IN_PROGRESS,
    ];
}

/// An orchestration error: a stable code (from [`FactoryError::CODES`] or
/// [`codes::ALL`]) and a message for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct OrchestratorError {
    pub code: &'static str,
    pub message: String,
}

impl OrchestratorError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for OrchestratorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl From<FactoryError> for OrchestratorError {
    fn from(e: FactoryError) -> Self {
        let body = e.to_body();
        Self {
            code: body.code,
            message: body.message,
        }
    }
}

pub(crate) type OrchResult<T> = Result<T, OrchestratorError>;

/// Lift a raw `Database` result (a `rusqlite` error) into an orchestrator
/// error with the core's `db` code.
pub(super) fn db_ok<T, E: Into<FactoryError>>(result: Result<T, E>) -> OrchResult<T> {
    result.map_err(|e| e.into().into())
}

pub(super) fn repository_not_found(id: &str) -> OrchestratorError {
    FactoryError::NotFound {
        what: "repository",
        id: id.to_string(),
    }
    .into()
}

// ----- inputs and outputs -----

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SpawnRunInput {
    pub factory_id: String,
    pub task_id: String,
    pub role_id: String,
    pub choice_reason: Option<String>,
    pub risks: Vec<String>,
    pub decided: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ResumeRunInput {
    pub run_id: String,
    pub blocking_findings: Vec<BlockingFinding>,
    pub note: Option<String>,
}

/// A run that was started: its row after `mark_running`, and where it runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct SpawnedRun {
    pub run: FactoryRun,
    pub workspace_id: String,
    pub chat_session_id: String,
}

// ----- shared helpers -----

pub(super) fn open(host: &Host) -> OrchResult<Database> {
    db_ok(Database::open(host.db_path()))
}

/// The level a role's runs are sent at: the recipe's, except that review
/// and merge-review roles never get more than `review` (D30), whatever a
/// repository's `.claudette.json` says.
pub(super) fn permission_for(role: &ResolvedRole) -> String {
    orch::clamp_role_level(role.kind, &role.permission)
}

/// The send settings stored on a run row, with the same ceiling.
pub(super) fn send_spec_for_run(run: &FactoryRun) -> SendSpec {
    SendSpec {
        permission: orch::clamp_role_level(
            run.role_kind,
            run.permission.as_deref().unwrap_or_default(),
        ),
        backend_id: run.backend_id.clone(),
        model: run.model.clone(),
        effort: run.effort.clone(),
        quiet_completion: false,
        plan_mode: None,
        never_wakes: false,
    }
}

/// `Implement · <task>` or `Fix · <task>`, plus the agent when the role
/// has more than one it could run on.
fn worker_session_name(
    host: &Host,
    kind: RoleKind,
    role: &ResolvedRole,
    task: &FactoryTask,
    agent: &RecipeAgent,
) -> String {
    claudette::factory::session_identity::worker_session_name(
        kind,
        &task.title,
        role,
        &super::run_identity::agent_name(host, agent),
    )
}

pub(super) fn send_spec(agent: &RecipeAgent, permission: String) -> SendSpec {
    SendSpec {
        permission,
        backend_id: agent.backend_id.clone(),
        model: agent.model.clone(),
        effort: agent.effort.clone(),
        quiet_completion: false,
        plan_mode: None,
        never_wakes: false,
    }
}

/// `now + minutes`, RFC 3339, for `PlanRun.deadline_at`.
pub(super) fn deadline(timeout_minutes: Option<u32>) -> Option<String> {
    claudette::agent_host::deadline::deadline_after(timeout_minutes, chrono::Utc::now())
}

/// Hot-file keys fold case on the platforms whose default filesystems do.
pub(super) fn case_insensitive_paths() -> bool {
    cfg!(any(target_os = "macos", windows))
}

pub(super) fn render(
    role: &ResolvedRole,
    vars: &PromptVars,
    skills: &dyn recipe::SkillLookup,
) -> OrchResult<String> {
    recipe::render_prompt(role, vars, skills)
        .map(|p| p.text)
        .map_err(|e| OrchestratorError::new(codes::PROMPT_INVALID, e.to_string()))
}

pub(super) fn resolve(
    factory: &Factory,
    role_id: &str,
    kind: RoleKind,
) -> OrchResult<ResolvedRole> {
    let role = recipe::resolve_role(&factory.recipe, role_id).map_err(|e| match e {
        recipe::RecipeError::UnknownRole(_) => {
            let unknown: OrchestratorError = FactoryError::UnknownRole {
                role_id: role_id.to_string(),
                role_kind: kind,
            }
            .into();
            unknown
        }
        other => OrchestratorError::new(codes::PROMPT_INVALID, other.to_string()),
    })?;
    if role.kind != kind {
        return Err(OrchestratorError::new(
            codes::WRONG_ROLE_KIND,
            format!("role {role_id} is a {} role, not {kind}", role.kind),
        ));
    }
    Ok(role)
}

/// The repository's base branch: its setting, else what git reports.
pub(super) async fn base_branch(repo: &claudette::model::Repository) -> String {
    match repo.base_branch.as_deref() {
        Some(b) if !b.trim().is_empty() => b.to_string(),
        _ => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .unwrap_or_else(|_| "main".to_string()),
    }
}

/// The branch worker and reviewer runs target: the factory's integration
/// branch in `IntegrationBranch` mode, else the repository's base branch.
pub(super) async fn effective_task_base_branch(
    factory: &Factory,
    repo: &claudette::model::Repository,
) -> String {
    if let Some(branch) = worker_base_branch_override(factory) {
        return branch.to_string();
    }
    base_branch(repo).await
}

/// The `base_branch_override` to pass to `create_workspace` when spawning a
/// fresh worker workspace: `Some(integration_branch)` in `IntegrationBranch`
/// mode, else `None` (which uses `repo.base_branch`).
fn worker_base_branch_override(factory: &Factory) -> Option<&str> {
    (factory.delivery_mode == DeliveryMode::IntegrationBranch)
        .then(|| {
            factory
                .integration_branch
                .as_deref()
                .map(str::trim)
                .filter(|b| !b.is_empty())
        })
        .flatten()
}

/// Removes a run id from the spawning set when dropped.
pub(super) struct SpawningGuard<'a> {
    runtime: &'a FactoryRuntime,
    run_id: String,
}

impl Drop for SpawningGuard<'_> {
    fn drop(&mut self) {
        self.runtime
            .spawning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.run_id);
    }
}

/// Plan a run behind the orchestrator's guards and put it in the spawning
/// set before anyone else can see the lock released: reconcile reads the
/// set under the same lock, so it never sees the new run outside it.
pub(super) fn plan_spawning<'a>(
    host: &'a Host,
    db: &Database,
    req: PlanRun,
) -> OrchResult<(FactoryRun, SpawningGuard<'a>)> {
    let planned = plan_spawning_by(host, || Ok(Some(orch::plan_run_guarded(db, req)?)))?;
    Ok(planned.expect("plan_run_guarded always plans or fails"))
}

/// [`plan_spawning`] for a run planned some other way (a group's merge
/// run): `plan` runs under the spawning-set lock, and the run it returns,
/// if any, enters the set before the lock is released.
pub(super) fn plan_spawning_by<'a>(
    host: &'a Host,
    plan: impl FnOnce() -> OrchResult<Option<FactoryRun>>,
) -> OrchResult<Option<(FactoryRun, SpawningGuard<'a>)>> {
    let runtime = host.runtime();
    let mut set = runtime.spawning.lock().unwrap_or_else(|e| e.into_inner());
    let Some(run) = plan()? else {
        return Ok(None);
    };
    set.insert(run.id.clone());
    drop(set);
    let guard = SpawningGuard {
        runtime,
        run_id: run.id.clone(),
    };
    // Whose it is, before anything of it starts.
    let recorded = open(host).and_then(|db| {
        claudette::remote_work::run_planned(&db, &run.id)
            .map_err(|e| OrchestratorError::new(codes::SEND_FAILED, e))
    });
    if let Err(e) = recorded {
        return Err(fail_spawn(host, &run, e, None));
    }
    Ok(Some((run, guard)))
}

/// Settle a run whose spawn failed after `plan_run`, release its leases,
/// tell the board and the lead, and hand the error back. Call it before the
/// run's [`SpawningGuard`] drops.
pub(super) fn fail_spawn(
    host: &Host,
    run: &FactoryRun,
    err: OrchestratorError,
    left_behind: Option<&str>,
) -> OrchestratorError {
    let mut error = format!("spawn failed: {err}");
    if let Some(what) = left_behind {
        error.push_str(&format!(" ({what} left for inspection)"));
    }
    match open(host).and_then(|db| {
        claudette::remote_work::run_failed(&db, &run.id);
        Ok(runs::settle_run(
            &db,
            &run.id,
            RunOutcome::Failed { error },
        )?)
    }) {
        Ok(_) => {}
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            run_id = %run.id,
            error = %e,
            "could not settle a run whose spawn failed; reconcile will"
        ),
    }
    host.emit_factory_updated(&run.factory_id);
    wake::enqueue_with(host, &run.factory_id);
    err
}

/// Link a workspace still being set up to its run's task and tell the
/// board. Best effort: `mark_running` attaches it, or refuses the run, once
/// setup is done.
fn link_provisioning(host: &Host, run: &FactoryRun, workspace_id: &str) {
    match open(host).and_then(|db| Ok(runs::attach_provisioning(&db, &run.id, workspace_id)?)) {
        Ok(_) => host.emit_factory_updated(&run.factory_id),
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            run_id = %run.id,
            workspace_id = %workspace_id,
            error = %e,
            "could not link a worker workspace to its task before setup"
        ),
    }
}

/// `mark_running`, then send, refusing to send if the run was settled in
/// the meantime (a stop or timeout during a slow setup). Takes the run's
/// [`SpawningGuard`] so it cannot be dropped before the session is live.
/// `standby`: see [`send_first`].
#[allow(clippy::too_many_arguments)]
pub(super) async fn start_and_send(
    host: &Host,
    guard: &SpawningGuard<'_>,
    run: &FactoryRun,
    workspace_id: &str,
    chat_session_id: &str,
    prompt: &str,
    spec: &SendSpec,
    standby: Option<&Standby>,
) -> OrchResult<FactoryRun> {
    debug_assert_eq!(guard.run_id, run.id, "the guard belongs to this run");
    // A member before the run names it, so its hooks never skip it.
    host.runtime().membership.bind(chat_session_id);
    let started = {
        let db = open(host)?;
        runs::mark_running(&db, &run.id, workspace_id, chat_session_id)?
    };
    send_first(host, &started, chat_session_id, prompt, spec, standby).await?;
    Ok(started)
}

/// A task's attached workspace as a run finds it. One rule for every kind
/// of run (D41): an attached workspace is used, restored if archived, or
/// the run is refused. A fresh workspace from the base branch is only for
/// a task with none attached, and nothing here detaches one: that happens
/// when the owner deletes the workspace.
pub(super) enum WorkWorkspace {
    Usable(claudette::model::Workspace),
    /// Archived: restored before the run starts.
    Archived(claudette::model::Workspace),
}

impl WorkWorkspace {
    pub(super) fn row(&self) -> &claudette::model::Workspace {
        let (Self::Usable(ws) | Self::Archived(ws)) = self;
        ws
    }
}

/// Held from the look at a task's workspace until it is restored. The
/// second of two runs on one archived workspace waits and finds it usable.
pub(super) type Restoring = tokio::sync::OwnedMutexGuard<()>;

async fn restoring(host: &Host, workspace_id: &str) -> Restoring {
    host.runtime().restore_lock(workspace_id).lock_owned().await
}

/// Refuse `what` ("fix round", "review", "implement run"), changing
/// nothing. Says whether the earlier work is gone or only out of reach for
/// now, and what lets the task start again from the base branch: the owner
/// deleting the attached workspace `attached` (which clears the task's
/// link), or nothing more when the task has none.
pub(super) fn unrecoverable(
    task: &FactoryTask,
    what: &str,
    why: &RestoreError,
    attached: Option<&claudette::model::Workspace>,
) -> OrchestratorError {
    let (why, state) = match why {
        RestoreError::Lost(why) => (why, "Its earlier work cannot be continued."),
        RestoreError::Failed(why) => (
            why,
            "The workspace and its branch were left as they are: try again once the cause is \
             cleared.",
        ),
    };
    let start_over = match attached {
        Some(ws) => format!(
            "To start the task again from the base branch, without the earlier work, call \
             `task_restart` with the reason (the workspace and its branch are kept, detached), \
             or ask the owner to delete its workspace `{}`: the task then has none, and an \
             implement run gets a fresh one.",
            ws.name
        ),
        None => "An implement run for the task gets a fresh workspace from the base branch, \
                 without the earlier work."
            .to_string(),
    };
    OrchestratorError::new(
        codes::WORKSPACE_UNRECOVERABLE,
        format!(
            "the {what} for task {} ({}) was not started: {why}. {state} {start_over}",
            task.id, task.title
        ),
    )
}

/// What `plan_run` would refuse an implement or fix run for, apart from
/// leases, read before a workspace is restored for it: the task's stage, a
/// worker run still open on the task, and the spawn gate (status, worker
/// limit, budget). A run that cannot be planned restores nothing.
fn ensure_plannable(
    host: &Host,
    kind: RoleKind,
    factory: &Factory,
    task: &FactoryTask,
) -> OrchResult<()> {
    let db = open(host)?;
    runs::stage_rule(kind, task)?;
    if let Some(run) = orch::active_worker_run(&db, &task.id)? {
        return Err(FactoryError::TaskHasActiveRun {
            task_id: task.id.clone(),
            run_id: run.id,
        }
        .into());
    }
    let gate = runs::can_spawn(&db, &factory.id)?;
    if !gate.allowed {
        return Err(FactoryError::SpawnRefused(gate).into());
    }
    Ok(())
}

/// A refusal that came after the task's workspace was restored says so:
/// the restore is not undone.
pub(super) fn after_restore(
    restored: bool,
    workspace: &claudette::model::Workspace,
) -> impl Fn(OrchestratorError) -> OrchestratorError + '_ {
    move |mut err| {
        if restored {
            err.message.push_str(&format!(
                " (The task's archived workspace `{}` was restored first and stays active.)",
                workspace.name
            ));
        }
        err
    }
}

/// The task's workspace `ws_id` as a run finds it, with the restore lock
/// taken. Nothing is released. Refused (`stage_conflict`) when the task
/// was started over while this call waited for the lock.
pub(super) async fn work_workspace(
    host: &Host,
    task: &FactoryTask,
    ws_id: &str,
    what: &str,
) -> OrchResult<(WorkWorkspace, Restoring)> {
    use claudette::model::WorkspaceStatus;
    let lock = restoring(host, ws_id).await;
    let ws = db_ok(open(host)?.list_workspaces())?
        .into_iter()
        .find(|w| w.id == ws_id)
        .ok_or_else(|| {
            unrecoverable(
                task,
                what,
                &RestoreError::Lost(format!("its workspace {ws_id} was deleted")),
                None,
            )
        })?;
    // Under the lock: a `task_restart` that held it detached the workspace.
    still_attached(host, task, ws_id)?;
    let found = match ws.status {
        WorkspaceStatus::Archived => WorkWorkspace::Archived(ws),
        WorkspaceStatus::Active if ws.worktree_path.is_some() => WorkWorkspace::Usable(ws),
        WorkspaceStatus::Active => {
            return Err(unrecoverable(
                task,
                what,
                &RestoreError::Failed(format!(
                    "its workspace {ws_id} has no worktree (a restore may be under way)"
                )),
                Some(&ws),
            ));
        }
    };
    Ok((found, lock))
}

/// Refuse the run when, read again under the restore lock, the task's
/// workspace is no longer `ws_id`: the task was started over (or its
/// workspace deleted) while this spawn waited for the lock.
fn still_attached(host: &Host, task: &FactoryTask, ws_id: &str) -> OrchResult<()> {
    let now = fstate::get_task(&open(host)?, &task.id)?;
    if now.workspace_id.as_deref() == Some(ws_id) {
        return Ok(());
    }
    Err(OrchestratorError::new(
        "stage_conflict",
        format!(
            "task {} changed while the run was starting (it was started over, or its workspace \
             was deleted); read factory_status and try again",
            task.id
        ),
    ))
}

/// The workspace ready to run in, and whether this call restored it. An
/// archived one is restored in place (same row, same branch). Call it
/// before the run is planned, after the gates a plan would apply: a
/// workspace that cannot be restored then leaves no run and no lease.
pub(super) async fn restored(
    host: &Host,
    task: &FactoryTask,
    found: WorkWorkspace,
    what: &str,
) -> OrchResult<(claudette::model::Workspace, bool)> {
    let mut ws = match found {
        WorkWorkspace::Usable(ws) => return Ok((ws, false)),
        WorkWorkspace::Archived(ws) => ws,
    };
    let back = host
        .restore_workspace(&ws.id)
        .await
        .map_err(|why| unrecoverable(task, what, &why, Some(&ws)))?;
    tracing::info!(
        target: "claudette::factory",
        task_id = %task.id,
        workspace_id = %ws.id,
        branch = %back.branch_name,
        adopted = back.adopted,
        "restored an archived workspace for a {what}"
    );
    ws.status = claudette::model::WorkspaceStatus::Active;
    ws.worktree_path = Some(back.worktree_path);
    ws.branch_name = back.branch_name;
    Ok((ws, true))
}

fn slug(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= max {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// `<factory-slug>-<task-slug>`. The workspace name validator allows only
/// ASCII letters, digits and inner hyphens, so the design's `/` form is
/// not possible.
pub(crate) fn worker_workspace_name(factory_name: &str, task_title: &str) -> String {
    let factory = slug(factory_name, 24);
    let task = slug(task_title, 32);
    match (factory.is_empty(), task.is_empty()) {
        (false, false) => format!("{factory}-{task}"),
        (false, true) => format!("{factory}-task"),
        (true, false) => format!("factory-{task}"),
        (true, true) => "factory-task".to_string(),
    }
}

// ----- spawn_run -----

/// Spawn an implement run for a task. See the module docs for the order.
// Entry point for the MCP tools (T10), IPC/CLI (T9) and resume_factory (T6a).
#[allow(dead_code)]
pub(crate) async fn spawn_run(app: &AppHandle, input: SpawnRunInput) -> OrchResult<SpawnedRun> {
    spawn_run_with(&TauriHost::for_app(app), input).await
}

pub(crate) async fn spawn_run_with(host: &Host, input: SpawnRunInput) -> OrchResult<SpawnedRun> {
    let (factory, task, role, agent, choice_reason, repo) = {
        let db = open(host)?;
        let factory = fstate::get_factory(&db, &input.factory_id)?;
        let task = task_of(&db, &factory, &input.task_id)?;
        let (role, agent, choice_reason) = if factory.recipe.workflow_lua.is_some() {
            // While the task's review loop waits on the owner, no implement
            // run (a fix the loop never allowed): `review_round_cap`.
            claudette::factory::review_rounds::ensure_no_owner_wait(&db, &factory.recipe, &task)?;
            let requested_role_id =
                (!input.role_id.trim().is_empty()).then_some(input.role_id.as_str());
            let attempt = u32::try_from(
                runs::list_runs_for_task(&db, &task.id)?
                    .iter()
                    .filter(|r| r.role_kind == RoleKind::Implement)
                    .count()
                    .saturating_add(1),
            )
            .unwrap_or(u32::MAX);
            let worker_hook = super::lua_workflow::apply_select_worker_hook(
                &db,
                &factory,
                &task,
                requested_role_id,
                attempt,
            );
            let pinned_role = task
                .implement_role
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let effective_role_id = match (pinned_role, worker_hook.role_id.as_deref()) {
                (None, Some(lua_role)) => lua_role,
                _ => input.role_id.as_str(),
            };
            let role = resolve(&factory, effective_role_id, RoleKind::Implement)?;
            let mut agent = role.agents.first().cloned().unwrap_or_default();
            worker_hook.apply_to_agent(&mut agent);
            let choice_reason = match (&input.choice_reason, &worker_hook.reason) {
                (Some(existing), Some(lua_reason)) => {
                    Some(format!("{existing} (Lua select_worker: {lua_reason})"))
                }
                (None, Some(lua_reason)) => Some(format!("Lua select_worker: {lua_reason}")),
                (existing, None) => existing.clone(),
            };
            (role, agent, choice_reason)
        } else {
            let role = resolve(&factory, &input.role_id, RoleKind::Implement)?;
            // While the task's review loop waits on the owner, no implement
            // run (a fix the loop never allowed): `review_round_cap`.
            claudette::factory::review_rounds::ensure_no_owner_wait(&db, &factory.recipe, &task)?;
            let agent = role.agents.first().cloned().unwrap_or_default();
            (role, agent, input.choice_reason.clone())
        };
        let repo = db_ok(db.get_repository(&factory.repository_id))?
            .ok_or_else(|| repository_not_found(&factory.repository_id))?;
        (factory, task, role, agent, choice_reason, repo)
    };
    let mut vars = PromptVars::for_task(&factory, &task);
    vars.risks = input.risks.clone();
    vars.decided = input.decided.clone();
    let repo_base = base_branch(&repo).await;
    vars.base_branch = effective_task_base_branch(&factory, &repo).await;
    vars.target_branch = Some(repo_base.clone());
    vars.standing_permissions = describe_standing_permissions_for(
        &factory.permissions,
        factory.delivery_mode,
        RoleKind::Implement,
        factory.integration_branch.as_deref(),
        Some(&repo_base),
    );
    let skills = host.skills(Path::new(&repo.path));
    // Render before anything exists, so a bad prompt creates nothing.
    render(&role, &vars, &skills)?;

    // A task keeps its workspace across retries: reuse it with a fresh
    // session rather than creating a second one. An archived one is
    // restored, or the run is refused; only a task with no workspace gets a
    // fresh one, created after the plan.
    // The restore lock is kept until the run is planned: a `task_restart`
    // of this task (which takes the same lock) then either ran before the
    // look below, or finds the planned run and is refused.
    let (existing, was_restored, restore_lock) = match task.workspace_id.as_deref() {
        None => (None, false, None),
        Some(ws_id) => {
            let (found, restore_lock) = work_workspace(host, &task, ws_id, "implement run").await?;
            if matches!(found, WorkWorkspace::Archived(_)) {
                ensure_plannable(host, RoleKind::Implement, &factory, &task)?;
            }
            let (ws, was_restored) = restored(host, &task, found, "implement run").await?;
            (Some(ws), was_restored, Some(restore_lock))
        }
    };
    let noting = existing.as_ref().map(|ws| after_restore(was_restored, ws));
    let noted = |e: OrchestratorError| match &noting {
        Some(note) => note(e),
        None => e,
    };
    let (run, guard) = {
        let db = open(host)?;
        plan_spawning(
            host,
            &db,
            PlanRun {
                factory_id: factory.id.clone(),
                task_id: Some(task.id.clone()),
                role_kind: RoleKind::Implement,
                role_id: role.id.clone(),
                agent: agent.clone(),
                permission: Some(permission_for(&role)),
                deadline_at: deadline(role.timeout_minutes),
                choice_reason,
                parent_run_id: None,
                case_insensitive_paths: case_insensitive_paths(),
            },
        )
        .map_err(noted)?
    };
    drop(restore_lock);

    let mut left_behind = None;
    let result = async {
        // A fresh workspace's chat exists, while the setup script runs,
        // before the run names it: held as the factory's until then.
        let mut hold = None;
        let (workspace_id, session_id, worktree, branch) = match &existing {
            Some(ws) => {
                let session = host
                    .create_session(
                        &ws.id,
                        &worker_session_name(host, RoleKind::Implement, &role, &task, &agent),
                    )
                    .await
                    .map_err(|e| OrchestratorError::new(codes::SESSION_CREATE_FAILED, e))?;
                left_behind = Some(format!("session {session}"));
                (
                    ws.id.clone(),
                    session,
                    ws.worktree_path.clone().unwrap_or_default(),
                    ws.branch_name.clone(),
                )
            }
            None => {
                let name = worker_workspace_name(&factory.name, &task.title);
                let hold = hold.insert(WorkspaceHold::begin(
                    host.db_path(),
                    &factory.repository_id,
                )?);
                // Setup can take a minute: link the workspace to its task
                // first, so the sidebar nests it in the factory throughout.
                let link = |ws_id: &str| link_provisioning(host, &run, ws_id);
                let ws = host
                    .create_workspace(hold, &name, worker_base_branch_override(&factory), &link)
                    .await
                    .map_err(|e| OrchestratorError::new(codes::WORKSPACE_CREATE_FAILED, e))?;
                left_behind = Some(format!("workspace {}", ws.workspace_id));
                (
                    ws.workspace_id,
                    ws.default_session_id,
                    ws.worktree_path,
                    ws.branch_name,
                )
            }
        };
        vars.worktree_path = worktree;
        vars.branch = branch;
        let prompt = render(&role, &vars, &skills)?;
        let spec = send_spec(&agent, permission_for(&role));
        let started = start_and_send(
            host,
            &guard,
            &run,
            &workspace_id,
            &session_id,
            &prompt,
            &spec,
            None,
        )
        .await?;
        drop(hold);
        Ok(SpawnedRun {
            run: started,
            workspace_id,
            chat_session_id: session_id,
        })
    }
    .await;
    match result {
        Ok(spawned) => {
            host.emit_factory_updated(&factory.id);
            Ok(spawned)
        }
        Err(e) => Err(noted(fail_spawn(host, &run, e, left_behind.as_deref()))),
    }
}

pub(super) fn task_of(db: &Database, factory: &Factory, task_id: &str) -> OrchResult<FactoryTask> {
    let task = fstate::get_task(db, task_id)?;
    if task.factory_id != factory.id {
        return Err(
            FactoryError::Invalid(format!("task {task_id} belongs to another factory")).into(),
        );
    }
    Ok(task)
}

// ----- resume_run (fix round) -----

/// Start a fix round on a settled implement or fix run. The fix prompt goes
/// into the parent's session when it is still open and idle; otherwise into
/// a fresh session in the same workspace with the resume brief. An archived
/// workspace is restored first (same row, same branch) and gets the resume
/// brief; one that cannot be restored refuses the fix round with
/// `workspace_unrecoverable` before any run is planned (D41).
// Entry point for the MCP tools (T10), IPC/CLI (T9) and resume_factory (T6a).
#[allow(dead_code)]
pub(crate) async fn resume_run(app: &AppHandle, input: ResumeRunInput) -> OrchResult<SpawnedRun> {
    resume_run_with(&TauriHost::for_app(app), input).await
}

pub(crate) async fn resume_run_with(host: &Host, input: ResumeRunInput) -> OrchResult<SpawnedRun> {
    let (parent, factory, task, fix_role, repo) = {
        let db = open(host)?;
        let parent = runs::get_run(&db, &input.run_id)?;
        if !matches!(parent.role_kind, RoleKind::Implement | RoleKind::Fix) {
            return Err(OrchestratorError::new(
                codes::WRONG_ROLE_KIND,
                format!(
                    "run {} is a {} run; only implement and fix runs resume",
                    parent.id, parent.role_kind
                ),
            ));
        }
        if matches!(
            parent.status,
            RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
        ) {
            return Err(OrchestratorError::new(
                codes::PARENT_NOT_SETTLED,
                format!("run {} is still {}", parent.id, parent.status),
            ));
        }
        let factory = fstate::get_factory(&db, &parent.factory_id)?;
        let task_id = parent.task_id.clone().unwrap_or_default();
        let task = task_of(&db, &factory, &task_id)?;
        let fix_id = factory
            .recipe
            .roles
            .iter()
            .find(|r| r.kind == RoleKind::Fix)
            .map(|r| r.id.clone())
            .ok_or_else(|| FactoryError::UnknownRole {
                role_id: "fix".into(),
                role_kind: RoleKind::Fix,
            })?;
        let fix_role = resolve(&factory, &fix_id, RoleKind::Fix)?;
        let repo = db_ok(db.get_repository(&factory.repository_id))?
            .ok_or_else(|| repository_not_found(&factory.repository_id))?;
        (parent, factory, task, fix_role, repo)
    };
    // The review loop's gate: with a loop in progress the findings come
    // from its ledger, and a fix needs the last round to ask for one. A
    // round whose reviewers settled is resolved first, so the gate never
    // reads a round the sweep has not reached yet.
    super::review::resolve_rounds(host, &factory.id).await;
    let (fix, fix_override) = {
        let db = open(host)?;
        if super::lua_workflow::has_open_lua_ask(&db, &factory, &task)? {
            return Err(FactoryError::ReviewRoundCap {
                task_id: task.id.clone(),
                why: "Lua workflow after_review asked the owner what to do; wait for their answer"
                    .into(),
            }
            .into());
        }
        let fix = claudette::factory::review_rounds::fix_findings(
            &db,
            &factory.recipe,
            &task,
            &input.blocking_findings,
        )?;
        let fix_override = super::lua_workflow::latest_fix_override_for_task(&db, &factory, &task);
        (fix, fix_override)
    };
    let fix_role = match fix_override.as_ref().and_then(|ov| ov.role_id.as_deref()) {
        Some(override_role_id) => resolve(&factory, override_role_id, RoleKind::Fix)?,
        None => fix_role,
    };
    let ws_id = task
        .workspace_id
        .clone()
        // Deleting a workspace clears the task's link, as releasing one does.
        .ok_or_else(|| {
            unrecoverable(
                &task,
                "fix round",
                &RestoreError::Lost("it no longer has a workspace (it was deleted)".into()),
                None,
            )
        })?;
    let (found, restore_lock) = work_workspace(host, &task, &ws_id, "fix round").await?;
    // After an archive the agent was stopped and the worktree removed, so
    // the parent's session is not continued: a fresh one gets the resume
    // brief.
    let parent_session_open = match &found {
        WorkWorkspace::Archived(_) => None,
        WorkWorkspace::Usable(ws) => parent
            .chat_session_id
            .as_deref()
            .map(|s| db_ok(open(host)?.get_chat_session(s)))
            .transpose()?
            .flatten()
            .filter(|s| s.status == SessionStatus::Active && s.workspace_id == ws.id)
            .map(|s| s.id),
    };
    // The fix round continues the parent's work in its session, so it keeps
    // the parent's backend and model unless a Lua `after_review` hook
    // escalated/overrode them; the level is the fix role's.
    let mut agent = RecipeAgent {
        backend_id: parent.backend_id.clone(),
        model: parent.model.clone(),
        effort: parent.effort.clone(),
        prompt: None,
    };
    if let Some(ov) = &fix_override {
        if ov.role_id.is_some()
            && let Some(role_agent) = fix_role.agents.first()
        {
            if role_agent.backend_id.is_some() {
                agent.backend_id = role_agent.backend_id.clone();
            }
            if role_agent.model.is_some() {
                agent.model = role_agent.model.clone();
            }
            if role_agent.effort.is_some() {
                agent.effort = role_agent.effort.clone();
            }
        }
        if let Some(b) = &ov.backend_id {
            agent.backend_id = Some(b.clone());
        }
        if let Some(m) = &ov.model {
            agent.model = Some(m.clone());
        }
        if let Some(e) = &ov.effort {
            agent.effort = Some(e.clone());
        }
    }
    // `fix: fresh`, or a Lua backend switch: a fresh session with the resume brief.
    let parent_session_open =
        parent_session_open.filter(|_| !fix.fresh && agent.backend_id == parent.backend_id);
    let reuse = match parent_session_open {
        Some(session) => match host.session(&session).await {
            // No live agent entry (say, after a restart) is idle too.
            None => Some(session),
            Some(live) if live.idle() => Some(session),
            Some(_) => None,
        },
        None => None,
    };

    let mut vars = PromptVars::for_task(&factory, &task);
    vars.blocking_findings = fix.findings.clone();
    vars.blocking_finding_ids = fix.ids.clone();
    vars.worktree_path = found.row().worktree_path.clone().unwrap_or_default();
    vars.branch = found.row().branch_name.clone();
    let repo_base = base_branch(&repo).await;
    vars.base_branch = effective_task_base_branch(&factory, &repo).await;
    vars.target_branch = Some(repo_base.clone());
    vars.standing_permissions = describe_standing_permissions_for(
        &factory.permissions,
        factory.delivery_mode,
        RoleKind::Fix,
        factory.integration_branch.as_deref(),
        Some(&repo_base),
    );
    let skills = host.skills(Path::new(&repo.path));
    let prompt_role = if reuse.is_some() {
        fix_role.clone()
    } else {
        ResolvedRole {
            prompt: PromptSource {
                builtin: Some("resume".into()),
                ..Default::default()
            },
            ..fix_role.clone()
        }
    };
    let note = input
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|note| format!("\n\n{}", claudette::factory::xml::block("lead_note", note)))
        .unwrap_or_default()
        + &claudette::factory::review_rounds::fix_ids_note(&fix.ids);
    // Rendered now to refuse a bad prompt before anything exists.
    render(&prompt_role, &vars, &skills)?;

    // Restored before the run is planned: a workspace that cannot be
    // restored leaves no run and no lease. If a later step fails, the
    // workspace stays restored.
    if matches!(found, WorkWorkspace::Archived(_)) {
        ensure_plannable(host, RoleKind::Fix, &factory, &task)?;
    }
    let (workspace, was_restored) = restored(host, &task, found, "fix round").await?;
    let noted = after_restore(was_restored, &workspace);
    vars.worktree_path = workspace.worktree_path.clone().unwrap_or_default();
    vars.branch = workspace.branch_name.clone();
    drop(restore_lock);

    let choice_reason = match fix_override.as_ref().and_then(|ov| ov.reason.as_deref()) {
        Some(r) => Some(format!(
            "fix round for run {} (Lua after_review: {r})",
            parent.id
        )),
        None => Some(format!("fix round for run {}", parent.id)),
    };
    let (run, guard) = {
        let db = open(host)?;
        plan_spawning(
            host,
            &db,
            PlanRun {
                factory_id: factory.id.clone(),
                task_id: Some(task.id.clone()),
                role_kind: RoleKind::Fix,
                role_id: fix_role.id.clone(),
                agent: agent.clone(),
                permission: Some(permission_for(&fix_role)),
                deadline_at: deadline(fix_role.timeout_minutes),
                choice_reason,
                parent_run_id: Some(parent.id.clone()),
                case_insensitive_paths: case_insensitive_paths(),
            },
        )
        .map_err(&noted)?
    };

    let mut left_behind = was_restored.then(|| format!("restored workspace {}", workspace.id));
    let result = async {
        let workspace_id = workspace.id.clone();
        let session = match reuse {
            Some(session) => session,
            None => {
                let session = host
                    .create_session(
                        &workspace_id,
                        &worker_session_name(host, RoleKind::Fix, &fix_role, &task, &agent),
                    )
                    .await
                    .map_err(|e| OrchestratorError::new(codes::SESSION_CREATE_FAILED, e))?;
                left_behind = Some(match &left_behind {
                    Some(ws) => format!("{ws} and session {session}"),
                    None => format!("session {session}"),
                });
                session
            }
        };
        let prompt = render(&prompt_role, &vars, &skills)? + &note;
        let spec = send_spec(&agent, permission_for(&fix_role));
        let started = start_and_send(
            host,
            &guard,
            &run,
            &workspace_id,
            &session,
            &prompt,
            &spec,
            None,
        )
        .await?;
        Ok(SpawnedRun {
            run: started,
            workspace_id,
            chat_session_id: session,
        })
    }
    .await;
    match result {
        Ok(spawned) => {
            host.emit_factory_updated(&factory.id);
            Ok(spawned)
        }
        Err(e) => Err(noted(fail_spawn(host, &run, e, left_behind.as_deref()))),
    }
}

// ----- submit_report -----

/// Settle the session's newest unsettled run with `report`. An invalid or
/// oversized report is refused WITHOUT settling (`invalid_report` /
/// `invalid`), so the agent can correct it and call again; a run that ends
/// its turn without a valid report gets one reminder, then settles
/// `missing_report` (see [`on_turn_end`]).
// Entry point for the MCP tools (T10), IPC/CLI (T9) and resume_factory (T6a).
#[allow(dead_code)]
pub(crate) async fn submit_report(
    app: &AppHandle,
    chat_session_id: &str,
    report: serde_json::Value,
) -> OrchResult<SettleResult> {
    submit_report_with(&TauriHost::for_app(app), chat_session_id, report)
}

pub(crate) fn submit_report_with(
    host: &Host,
    chat_session_id: &str,
    report: serde_json::Value,
) -> OrchResult<SettleResult> {
    let db = open(host)?;
    let run = runs::run_for_session(&db, chat_session_id)?.ok_or_else(|| {
        OrchestratorError::new(
            codes::NO_ACTIVE_RUN,
            format!("session {chat_session_id} has no unsettled factory run"),
        )
    })?;
    let result = orch::submit_report(&db, &run, report)?;
    drop(db);
    if result.newly_settled {
        host.emit_factory_updated(&run.factory_id);
        wake::enqueue_with(host, &run.factory_id);
    }
    Ok(result)
}

// ----- stop_run -----

/// Stop a run: settle it `stopped` first (so the turn end the stop causes
/// finds it settled and does nothing), then stop the session's agent.
/// A lead run ends only with its factory (D22) and is refused.
// Entry point for the MCP tools (T10), IPC/CLI (T9) and resume_factory (T6a).
#[allow(dead_code)]
pub(crate) async fn stop_run(
    app: &AppHandle,
    run_id: &str,
    reason: Option<String>,
) -> OrchResult<SettleResult> {
    stop_run_with(&TauriHost::for_app(app), run_id, reason).await
}

pub(crate) async fn stop_run_with(
    host: &Host,
    run_id: &str,
    reason: Option<String>,
) -> OrchResult<SettleResult> {
    settle_and_stop(host, run_id, RunOutcome::Stopped { reason }).await
}

/// Settle `run_id` with `outcome`, then stop its agent if this call settled
/// it. Used by [`stop_run`] and the supervisor's deadlines.
pub(super) async fn settle_and_stop(
    host: &Host,
    run_id: &str,
    outcome: RunOutcome,
) -> OrchResult<SettleResult> {
    let result = {
        let db = open(host)?;
        let run = runs::get_run(&db, run_id)?;
        if run.role_kind == RoleKind::Lead {
            return Err(FactoryError::Invalid(
                "the lead's run ends with its factory; pause, complete or archive the factory"
                    .into(),
            )
            .into());
        }
        runs::settle_run(&db, run_id, outcome)?
    };
    if result.newly_settled {
        // A send that passed its check before the settle may be starting
        // the agent: wait for it, or the stop finds nothing to stop. Not
        // held across the stop, which re-enters through the Stop command.
        if let Some(session) = result.run.chat_session_id.as_deref() {
            host.runtime().wait_for_send(session).await;
        }
        if let Some(session) = result.run.chat_session_id.as_deref()
            && let Err(e) = SEND_WAITED.scope((), host.stop_agent(session)).await
        {
            tracing::warn!(
                target: "claudette::factory",
                run_id = %run_id,
                error = %e,
                "could not stop the agent of a settled run"
            );
        }
        if let Some(session) = result.run.chat_session_id.as_deref() {
            release_if_settled_review(host, &result.run, session).await;
        }
        host.emit_factory_updated(&result.run.factory_id);
        wake::enqueue_with(host, &result.run.factory_id);
    }
    Ok(result)
}

// ----- turn ends and attention -----

/// The hook the chat stream calls once per turn. Spawned by
/// [`TurnObserver::finish`]; never fails the turn, errors are logged.
// The stream loops report through `TurnObserver`; this is the named entry
// for other callers.
#[allow(dead_code)]
pub(crate) async fn on_turn_end(app: &AppHandle, chat_session_id: &str, end: TurnEnd) {
    on_turn_end_with(&TauriHost::for_app(app), chat_session_id, end).await;
}

/// For a session that is in no factory this does nothing (see
/// [`is_member`]); for one with no unsettled run, one indexed read.
pub(crate) async fn on_turn_end_with(host: &Host, chat_session_id: &str, end: TurnEnd) {
    if let Err(e) = handle_turn_end(host, chat_session_id, end).await {
        tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %chat_session_id,
            error = %e,
            "factory turn-end handling failed"
        );
    }
}

async fn handle_turn_end(host: &Host, chat_session_id: &str, end: TurnEnd) -> OrchResult<()> {
    // The cheap checks first: an ordinary session stops here.
    if !is_member(host.runtime(), chat_session_id) {
        return Ok(());
    }
    if runs::run_for_session(&open(host)?, chat_session_id)?.is_none() {
        // A reviewer or merge run that submitted its report mid-turn is already
        // settled by the time its turn ends. Release its idle persistent
        // process now, and finish any round-resolve archive that waited for the
        // turn to wrap up.
        release_settled_review_session(host, chat_session_id).await?;
        finish_deferred_round_archive(host, chat_session_id).await;
        return Ok(());
    }
    // Two stream loops can end on one result. Act on one turn end at a time
    // per session, and decide only once the lock is held, so the second sees
    // what the first did (its reminder sent, the session busy).
    let lock = host.runtime().turn_end_lock(chat_session_id);
    let _turn_end = lock.lock().await;
    let (run, plan) = {
        let db = open(host)?;
        let run = runs::run_for_session(&db, chat_session_id)?;
        let plan = orch::decide_turn_end(run.as_ref(), end);
        (run, plan)
    };
    let Some(run) = run else {
        release_settled_review_session(host, chat_session_id).await?;
        finish_deferred_round_archive(host, chat_session_id).await;
        return Ok(());
    };
    match plan.action {
        TurnEndAction::Ignore => Ok(()),
        TurnEndAction::WakeLead => {
            wake::enqueue_with(host, &run.factory_id);
            Ok(())
        }
        TurnEndAction::MarkAttention => {
            if orch::set_attention(&open(host)?, &run.id, true)?.is_some() {
                host.emit_factory_updated(&run.factory_id);
                wake::enqueue_with(host, &run.factory_id);
            }
            Ok(())
        }
        // A turn of somebody else's: the run's own prompt still waits for a bot.
        action
            if action != TurnEndAction::SettleStopped
                && super::waiting_sends::is_waiting(host, &run.id)? =>
        {
            Ok(())
        }
        action => {
            if plan.clear_attention {
                orch::set_attention(&open(host)?, &run.id, false)?;
            }
            if action == TurnEndAction::RemindOrSettle
                && remind(host, &run, chat_session_id).await?
            {
                return Ok(());
            }
            // Two stream loops can end on one shared result (a second send
            // into a mid-turn session). If a turn is running now, its own
            // end decides; never settle a run that is still working.
            if action != TurnEndAction::SettleStopped && session_busy(host, chat_session_id).await {
                return Ok(());
            }
            let outcome = orch::turn_end_outcome(action).unwrap_or(RunOutcome::Failed {
                error: orch::TURN_ERROR.into(),
            });
            let settled = runs::settle_run(&open(host)?, &run.id, outcome)?;
            release_if_settled_review(host, &settled.run, chat_session_id).await;
            if settled.newly_settled || plan.clear_attention {
                host.emit_factory_updated(&run.factory_id);
                wake::enqueue_with(host, &run.factory_id);
            }
            Ok(())
        }
    }
}

/// Tear down the idle persistent process of a single-shot `review` or
/// `merge_review` run once it has settled. Tracked per run id so a manual
/// follow-up chat in the same tab keeps its warm process.
async fn release_if_settled_review(host: &Host, run: &FactoryRun, chat_session_id: &str) {
    if !matches!(run.role_kind, RoleKind::Review | RoleKind::MergeReview)
        || matches!(
            run.status,
            RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
        )
    {
        return;
    }
    let newly_marked = host
        .runtime()
        .released_review_runs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(run.id.clone());
    if !newly_marked {
        return;
    }
    if let Err(e) = host.release_idle_session(chat_session_id).await {
        tracing::warn!(
            target: "claudette::factory",
            run_id = %run.id,
            chat_session_id = %chat_session_id,
            error = %e,
            "could not release idle agent process for settled review run"
        );
    }
}

/// If `chat_session_id`'s newest run is a settled review / merge-review run,
/// release its idle persistent process once.
async fn release_settled_review_session(host: &Host, chat_session_id: &str) -> OrchResult<()> {
    let newest = {
        let db = open(host)?;
        db_ok(db.list_factory_runs_for_session(chat_session_id))?
            .into_iter()
            .next()
    };
    if let Some(run) = newest {
        release_if_settled_review(host, &run, chat_session_id).await;
    }
    Ok(())
}

/// Archive a review-round session that was deferred because its turn was still
/// finishing when the round resolved.
async fn finish_deferred_round_archive(host: &Host, chat_session_id: &str) {
    let deferred = host
        .runtime()
        .deferred_round_archives
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(chat_session_id);
    if !deferred {
        return;
    }
    super::review::archive_round_session(host, chat_session_id).await;
}

/// A turn is in flight in the session right now.
async fn session_busy(host: &Host, chat_session_id: &str) -> bool {
    turn::newer_turn_running(host.session(chat_session_id).await)
}

/// Send the one report reminder. Returns `true` when the run should stay
/// open (the reminder went out or waits for a bot, or another turn already started), `false`
/// when it should settle now.
async fn remind(host: &Host, run: &FactoryRun, chat_session_id: &str) -> OrchResult<bool> {
    if !turn::may_remind(host.session(chat_session_id).await) {
        // A newer turn is already running; its end decides.
        return Ok(true);
    }
    if !orch::claim_reminder(&open(host)?, run)? {
        return Ok(false);
    }
    let prompt = orch::reminder_prompt(run.role_kind);
    match send_checked(host, run, chat_session_id, &prompt, &send_spec_for_run(run)).await {
        Ok(()) => {
            host.emit_factory_updated(&run.factory_id);
            Ok(true)
        }
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                run_id = %run.id,
                error = %e,
                "report reminder could not be sent; settling the run"
            );
            Ok(false)
        }
    }
}

/// Legacy attention hook without prompt metadata, retained for tests.
#[cfg(test)]
pub(crate) async fn on_attention_with(host: &Host, chat_session_id: &str) {
    if !is_member(host.runtime(), chat_session_id) {
        return;
    }
    let result: OrchResult<()> = async {
        let db = open(host)?;
        let Some(run) = runs::run_for_session(&db, chat_session_id)? else {
            return Ok(());
        };
        if run.role_kind == RoleKind::Lead || run.status != RunStatus::Running {
            return Ok(());
        }
        if orch::set_attention(&db, &run.id, true)?.is_some() {
            drop(db);
            host.emit_factory_updated(&run.factory_id);
            wake::enqueue_with(host, &run.factory_id);
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %chat_session_id,
            error = %e,
            "factory attention handling failed"
        );
    }
}

/// The chat stream or MCP bridge raised a specific question, plan, or approval
/// prompt in a session. Spawned; never blocks the stream or bridge.
pub(crate) fn on_attention_prompt(
    app: &AppHandle,
    chat_session_id: &str,
    prompt: orch::AttentionPrompt,
) {
    if !is_member(super::host::app_runtime(), chat_session_id) {
        return;
    }
    let host = TauriHost::for_app(app);
    let session = chat_session_id.to_string();
    tauri::async_runtime::spawn(async move {
        on_attention_prompt_with(&host, &session, &prompt).await;
    });
}

pub(crate) async fn on_attention_prompt_with(
    host: &Host,
    chat_session_id: &str,
    prompt: &orch::AttentionPrompt,
) {
    if !is_member(host.runtime(), chat_session_id) {
        return;
    }
    let result: OrchResult<()> = async {
        // `on_attention_prompt` runs asynchronously on a spawned task: if the
        // prompt was already answered, drained, or cancelled before this task
        // ran, do not flip `Running` back to `NeedsAttention` or enqueue a
        // stale wake.
        if !host
            .has_pending_request(chat_session_id, &prompt.request_id)
            .await
        {
            return Ok(());
        }
        let db = open(host)?;
        let Some(run) = runs::run_for_session(&db, chat_session_id)? else {
            return Ok(());
        };
        if run.role_kind == RoleKind::Lead
            || !matches!(run.status, RunStatus::Running | RunStatus::NeedsAttention)
        {
            return Ok(());
        }
        if orch::set_attention_for_prompt(&db, &run.id, prompt)?.is_some() {
            drop(db);
            host.emit_factory_updated(&run.factory_id);
            wake::enqueue_with(host, &run.factory_id);
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %chat_session_id,
            error = %e,
            "factory prompt attention handling failed"
        );
    }
}

/// A session's pending prompts have all been answered or attention was cleared.
/// Immediately clears the run's `NeedsAttention` status back to `Running`
/// instead of waiting for the 30s supervisor tick. Spawned; never blocks.
pub(crate) fn on_attention_cleared(app: &AppHandle, chat_session_id: &str) {
    if !is_member(super::host::app_runtime(), chat_session_id) {
        return;
    }
    let host = TauriHost::for_app(app);
    let session = chat_session_id.to_string();
    tauri::async_runtime::spawn(async move {
        on_attention_cleared_with(&host, &session).await;
    });
}

pub(crate) async fn on_attention_cleared_with(host: &Host, chat_session_id: &str) {
    if !is_member(host.runtime(), chat_session_id) {
        return;
    }
    let result: OrchResult<()> = async {
        let db = open(host)?;
        let Some(run) = runs::run_for_session(&db, chat_session_id)? else {
            return Ok(());
        };
        if run.role_kind == RoleKind::Lead || run.status != RunStatus::NeedsAttention {
            return Ok(());
        }
        if orch::set_attention(&db, &run.id, false)?.is_some() {
            drop(db);
            host.emit_factory_updated(&run.factory_id);
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %chat_session_id,
            error = %e,
            "factory attention clear handling failed"
        );
    }
}

/// Called from the Stop command before it reads what to stop: an
/// orchestrator send that is starting the session's agent finishes first,
/// so the Stop sees the agent and stops it.
pub(crate) async fn wait_for_send(app: &AppHandle, chat_session_id: &str) {
    wait_for_send_with(&TauriHost::for_app(app), chat_session_id).await;
}

tokio::task_local! {
    /// Set while [`settle_and_stop`] stops an agent it already waited for,
    /// so the Stop command does not wait a second time.
    static SEND_WAITED: ();
}

/// [`wait_for_send`] on a host: at most one bounded wait per stop.
pub(crate) async fn wait_for_send_with(host: &Host, chat_session_id: &str) {
    if SEND_WAITED.try_with(|_| ()).is_ok() {
        return;
    }
    host.runtime().wait_for_send(chat_session_id).await;
}

/// Called from the Stop command before it interrupts the agent, so the
/// run settles `stopped` before the turn end the stop causes arrives.
pub(crate) async fn on_user_stop(app: &AppHandle, chat_session_id: &str) {
    on_user_stop_with(&TauriHost::for_app(app), chat_session_id).await;
}

pub(crate) async fn on_user_stop_with(host: &Host, chat_session_id: &str) {
    // A session in no factory stops exactly as it would without factories:
    // no database work in front of the interrupt.
    if !is_member(host.runtime(), chat_session_id) {
        return;
    }
    hold_lead_wakes(host, chat_session_id);
    let stopped = TurnEnd {
        stopped_by_user: true,
        ..Default::default()
    };
    on_turn_end_with(host, chat_session_id, stopped).await;
}

tokio::task_local! {
    /// Set while a send or stop that is not the owner's own runs: one the
    /// app makes (scheduler, Monitor, the factory's wake and reminders),
    /// or one from an agent's shell (the D34 caller hint).
    static NOT_THE_OWNER: ();
}

/// Run `fut` (a send or a stop) as not the owner's: it neither releases
/// nor starts a hold on the lead's wakes. Every `dispatch_prompt_with`
/// send and the orchestrator's own stops run inside it.
pub(crate) async fn not_the_owner<F: std::future::Future>(fut: F) -> F::Output {
    NOT_THE_OWNER.scope((), fut).await
}

/// [`not_the_owner`] for an IPC call that carries the D34 caller hint
/// (`caller_session_id`, set by the CLI in an agent's shell); without it,
/// the call is the owner's (their terminal or paired device).
pub(crate) async fn as_ipc_caller<F: std::future::Future>(
    params: &serde_json::Value,
    fut: F,
) -> F::Output {
    let agent = params
        .get(super::ipc::CALLER_PARAM)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match agent {
        Some(chat) => not_the_owner(super::started_by::for_agent(chat, fut)).await,
        None => fut.await,
    }
}

/// [`not_the_owner`] for a call from a paired or relayed device, decided
/// from the role it was authorized with: only an Owner of the whole
/// machine acts as the owner (and may hold or release a lead's wakes). A
/// Collaborator's send, an Approver's stop and the relay's revoke cleanup
/// ([`claudette::remote_access::CallerContext::host_cleanup`], whatever
/// its role) do not. `caller_session_id` can still mark an
/// Owner's call as an agent's ([`as_ipc_caller`]), never the reverse.
/// Whatever the role, a factory `fut` creates or resumes is `caller`'s
/// ([`super::started_by`]).
pub(crate) async fn as_remote_caller<F: std::future::Future>(
    caller: &claudette::remote_access::CallerContext,
    fut: F,
) -> F::Output {
    let fut = super::started_by::for_caller(caller, fut);
    if caller.is_owner_acting() {
        fut.await
    } else {
        not_the_owner(fut).await
    }
}

/// Whether the send or stop running now is the owner's own.
pub(crate) fn by_the_owner() -> bool {
    NOT_THE_OWNER.try_with(|_| ()).is_err()
}

/// A Stop in a lead's session holds the factory's wakes until the owner
/// next messages the lead or resumes the factory (`lead_hold`). Other
/// sessions, and a factory that has ended, are left alone. Errors are
/// logged: a Stop never fails for this.
fn hold_lead_wakes(host: &Host, chat_session_id: &str) {
    if !by_the_owner() {
        return;
    }
    let held = open(host).and_then(|db| {
        let Some(factory) = lead_factory(&db, chat_session_id)? else {
            return Ok(None);
        };
        Ok(claudette::factory::lead_hold::hold_wakes(&db, &factory)?.then_some(factory.id))
    });
    match held {
        Ok(Some(factory_id)) => host.emit_factory_updated(&factory_id),
        Ok(None) => {}
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            chat_session_id = %chat_session_id,
            error = %e,
            "could not hold the lead's wakes after a stop"
        ),
    }
}

/// The active or paused factory whose lead runs in `chat_session_id`.
fn lead_factory(db: &Database, chat_session_id: &str) -> OrchResult<Option<Factory>> {
    let info = db_ok(orch::session_info(db, chat_session_id))?;
    lead_factory_of(db, &info)
}

fn lead_factory_of(db: &Database, info: &orch::SessionFactoryInfo) -> OrchResult<Option<Factory>> {
    let Some(run) = info
        .active_run
        .as_ref()
        .filter(|r| r.role_kind == RoleKind::Lead)
    else {
        return Ok(None);
    };
    let factory = fstate::get_factory(db, &run.factory_id)?;
    Ok(matches!(
        factory.status,
        claudette::model::FactoryStatus::Active | claudette::model::FactoryStatus::Paused
    )
    .then_some(factory))
}

/// The owner sent a message in a session: if it is a lead whose wakes are
/// held, release them. A scheduled prompt (one the lead set itself) is not
/// the owner. Uses the factory read `send_chat_message` already made, so an
/// ordinary session costs nothing more. Never fails the send.
pub(crate) fn on_owner_send(
    app: &AppHandle,
    db: &Database,
    info: &orch::SessionFactoryInfo,
    scheduled: bool,
) {
    match release_on_owner_send(db, info, scheduled) {
        Ok(Some(factory_id)) => TauriHost::for_app(app).emit_factory_updated(&factory_id),
        Ok(None) => {}
        Err(e) => tracing::warn!(
            target: "claudette::factory",
            error = %e,
            "could not release the lead's held wakes"
        ),
    }
}

/// [`on_owner_send`]'s decision: the factory whose held wakes were
/// released, if any.
pub(crate) fn release_on_owner_send(
    db: &Database,
    info: &orch::SessionFactoryInfo,
    scheduled: bool,
) -> OrchResult<Option<String>> {
    if scheduled || !by_the_owner() {
        return Ok(None);
    }
    let Some(factory) = lead_factory_of(db, info)? else {
        return Ok(None);
    };
    Ok(
        claudette::factory::lead_hold::release_wakes(db, &factory, "message")?
            .then_some(factory.id),
    )
}

/// Watches one chat turn's events and calls [`on_turn_end`] once when the
/// turn's event stream closes: a turn can emit a `Result` and then exit,
/// and two calls would look like two turn ends.
///
/// Bound to its session ([`Self::for_session`]), it also records the
/// session's last activity in memory for stall detection: no database work
/// on the stream path, and none at all for a session in no factory.
#[derive(Debug)]
pub(crate) struct TurnObserver {
    /// When the turn began, or a moment later.
    began: std::time::Instant,
    result_ok: Option<bool>,
    session: Option<String>,
    /// When this turn last recorded activity, to record at most once per
    /// [`super::stall::ACTIVITY_EVERY`].
    last_noted: Option<std::time::Instant>,
    /// The pull request review this turn carries out, if any.
    review: Option<crate::commands::review_workspace::ReviewTurn>,
}

impl Default for TurnObserver {
    fn default() -> Self {
        Self {
            began: std::time::Instant::now(),
            result_ok: None,
            session: None,
            last_noted: None,
            review: None,
        }
    }
}

impl TurnObserver {
    pub(crate) fn began(&self) -> std::time::Instant {
        self.began
    }

    /// An observer for a turn in `chat_session_id`. The turn starting is
    /// activity: a turn whose first event is slow is not silent.
    pub(crate) fn for_session(chat_session_id: &str) -> Self {
        Self::for_session_in(
            super::host::app_runtime(),
            chat_session_id,
            chrono::Utc::now(),
        )
    }

    /// [`Self::for_session`] against `runtime` at `now` (tests).
    pub(crate) fn for_session_in(
        runtime: &FactoryRuntime,
        chat_session_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        if is_member(runtime, chat_session_id) {
            runtime.stall.note_activity(chat_session_id, now);
        }
        Self {
            session: Some(chat_session_id.to_string()),
            review: crate::commands::review_workspace::ReviewTurn::claim(chat_session_id),
            ..Default::default()
        }
    }

    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        self.observe_in(super::host::app_runtime(), event, chrono::Utc::now());
    }

    /// [`Self::observe`] against `runtime` at `now` (tests).
    pub(crate) fn observe_in(
        &mut self,
        runtime: &FactoryRuntime,
        event: &AgentEvent,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        if let Some(review) = self.review.as_mut() {
            review.observe(event);
        }
        if let AgentEvent::Stream(StreamEvent::Result { subtype, .. }) = event
            && self.result_ok.is_none()
        {
            self.result_ok = Some(subtype == "success");
        }
        if let Some(session) = self.session.as_deref()
            && self
                .last_noted
                .is_none_or(|t| t.elapsed() >= super::stall::ACTIVITY_EVERY)
        {
            self.last_noted = Some(std::time::Instant::now());
            if is_member(runtime, session) {
                runtime.stall.note_activity(session, now);
            }
        }
    }

    /// The turn end this observer saw. A stream that closed without a
    /// `Result` (the process exited mid-turn) ended in an error.
    pub(crate) fn turn_end(&self, needs_attention: bool) -> TurnEnd {
        TurnEnd {
            completed_ok: self.result_ok.unwrap_or(false),
            stopped_by_user: false,
            needs_attention,
        }
    }

    /// Report the turn end in the background; never blocks the stream. A
    /// session in no factory spawns nothing.
    pub(crate) fn finish(mut self, app: &AppHandle, chat_session_id: &str) {
        if let Some(review) = self.review.take() {
            review.finish(app);
        }
        crate::commands::workflow::on_turn_end(app, chat_session_id, &self);
        if !is_member(super::host::app_runtime(), chat_session_id) {
            return;
        }
        let host = TauriHost::for_app(app);
        let session = chat_session_id.to_string();
        tauri::async_runtime::spawn(async move {
            self.finish_with(&host, &session).await;
        });
    }

    /// Report the turn end, reading whether the session waits on a person.
    pub(crate) async fn finish_with(self, host: &Host, chat_session_id: &str) {
        let needs_attention = host
            .session(chat_session_id)
            .await
            .is_some_and(|s| s.needs_attention);
        on_turn_end_with(host, chat_session_id, self.turn_end(needs_attention)).await;
    }
}

/// Whether `chat_session_id` may have an unsettled factory run, from
/// memory: `false` only once the membership is loaded and the session was
/// never bound to a run (then every factory hook is a no-op for it).
pub(crate) fn is_member(runtime: &super::host::FactoryRuntime, chat_session_id: &str) -> bool {
    runtime.membership.may_have_run(chat_session_id)
}

/// A send's factory read found an unsettled run in this session: make it a
/// member, so a run another process wrote gets its hooks from this send on.
/// One call line in `send_chat_message`; no extra read.
pub(crate) fn note_factory_session(info: &orch::SessionFactoryInfo, chat_session_id: &str) {
    note_factory_session_in(
        &super::host::app_runtime().membership,
        info,
        chat_session_id,
    );
}

pub(crate) fn note_factory_session_in(
    membership: &claudette::factory::membership::Membership,
    info: &orch::SessionFactoryInfo,
    chat_session_id: &str,
) {
    if info.active_run.is_some() {
        membership.bind(chat_session_id);
    }
}

// ----- environment -----

/// What `send_chat_message` needs to know about the session it sends into,
/// from indexed reads: the level ceiling (D31: a session that has had a
/// review run is capped at `review` for every send, from anyone; a bot's
/// session at the bot's own level) and the run for the environment. A failed
/// read fails the send rather than risk an uncapped reviewer or bot.
pub(crate) fn factory_session(
    db: &Database,
    chat_session_id: &str,
) -> Result<orch::SessionFactoryInfo, String> {
    let info = orch::session_info(db, chat_session_id).map_err(|e| e.to_string())?;
    if info.bot.is_some() {
        crate::commands::workflow::note_bot_session(chat_session_id);
    }
    Ok(info)
}

/// The level a send into the session runs at: the requested one (`full`
/// when none), except in a session that has had a review run, where it is
/// `review` (or `readonly` if asked) whatever was requested (D31).
pub(crate) fn effective_level<'a>(
    info: &orch::SessionFactoryInfo,
    requested: Option<&'a str>,
) -> &'a str {
    info.effective_level(requested)
}

/// [`effective_level`] for a send that does not go through
/// `send_chat_message` (Claude Remote Control's own launch): one indexed
/// read, failing closed.
pub(crate) fn session_level(
    db_path: &Path,
    chat_session_id: &str,
    requested: Option<&str>,
) -> Result<String, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let info = factory_session(&db, chat_session_id)?;
    Ok(effective_level(&info, requested).to_string())
}

/// The error for an agent's scheduling tool call (`ScheduleWakeup`,
/// `Cron*`) in a reviewer's session, or `None` to handle it. Any other
/// payload is `None`. A failed read refuses (fail closed, like the cap).
pub(crate) fn scheduling_refusal(
    payload: &claudette::agent_mcp::protocol::BridgePayload,
    db_path: &Path,
    chat_session_id: &str,
) -> Option<String> {
    use claudette::agent_mcp::protocol::BridgePayload as P;
    if !matches!(
        payload,
        P::ScheduleWakeup { .. } | P::CronCreate { .. } | P::CronList | P::CronDelete { .. }
    ) {
        return None;
    }
    match Database::open(db_path)
        .map_err(FactoryError::from)
        .and_then(|db| orch::scheduling_refusal(&db, chat_session_id))
    {
        Ok(refusal) => refusal.map(String::from),
        Err(e) => Some(format!(
            "could not check whether this session may schedule: {e}"
        )),
    }
}

/// The per-session `CLAUDETTE_*` variables for an agent spawned in
/// `chat_session_id`: `CLAUDETTE_SESSION_ID` always, and for a session with
/// an unsettled factory run `CLAUDETTE_FACTORY_ID`, `CLAUDETTE_FACTORY_RUN_ID`
/// and `CLAUDETTE_FACTORY_ROLE` (the recipe role id). They are fixed when
/// the agent process starts: a fix round sent into a running process keeps
/// the parent run's values, so tools key on the session id.
pub(crate) fn session_env_vars(
    info: &orch::SessionFactoryInfo,
    chat_session_id: &str,
) -> Vec<(&'static str, String)> {
    let mut vars = vec![("CLAUDETTE_SESSION_ID", chat_session_id.to_string())];
    if let Some(run) = &info.active_run {
        vars.push(("CLAUDETTE_FACTORY_ID", run.factory_id.clone()));
        vars.push(("CLAUDETTE_FACTORY_RUN_ID", run.id.clone()));
        vars.push(("CLAUDETTE_FACTORY_ROLE", run.role.clone()));
    }
    vars
}

#[cfg(test)]
#[path = "orchestrator_tests.rs"]
mod tests;
