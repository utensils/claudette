//! Factory management commands: create a factory, edit its settings and
//! tasks, change its status, and read its status, events and usage.
//!
//! Each command is three layers:
//! - the `#[tauri::command]`, which only adapts arguments;
//! - a `pub(crate)` `*_inner` taking `&AppHandle`/`&AppState` and plain
//!   inputs, which emits `factory-updated` on success. IPC (T9) calls these;
//! - for the commands that create or archive workspaces or send a message,
//!   a function generic over [`FactoryHost`], so tests drive the whole flow
//!   with a real git repository and database and no Tauri runtime.
//!
//! Policy lives in `claudette::factory`; this file orders the steps and
//! maps errors onto [`CommandError`] (`{code, message}`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use claudette::db::Database;
use claudette::factory::lead::NewLeadRun;
use claudette::factory::membership::Membership;
use claudette::factory::recipe::{
    self, PromptVars, RecipeIssue, describe_standing_permissions_for,
};
use claudette::factory::runs::{self, RunOutcome};
use claudette::factory::starter::ResumedBy;
use claudette::factory::state::{self, FactorySettingsPatch, NewFactory, NewTask, TaskPatch};
use claudette::factory::usage::FactoryUsage;
use claudette::factory::workspace_hold::WorkspaceHold;
use claudette::factory::{FactoryError, journal, status};
use claudette::mcp_supervisor::McpSupervisor;
use claudette::model::{
    DeliveryMode, Factory, FactoryEvent, FactoryMembership, FactoryPermissions, FactoryStatus,
    FactoryStatusSnapshot, FactoryTask, Recipe, RecipeAgent, RoleKind, WorkspaceStatus,
};

use super::{FACTORY_UPDATED_EVENT, FactoryUpdatedPayload};
use crate::state::AppState;

// ----- errors -----

/// Codes for failures that are not a [`FactoryError`]. Stable: the UI
/// branches on them.
pub mod codes {
    /// `validate_recipe` reported issues; the message lists them.
    pub const RECIPE_INVALID: &str = "recipe_invalid";
    /// The repository's `.claudette.json` or the app's recipe templates
    /// could not be read.
    pub const CONFIG_INVALID: &str = "config_invalid";
    /// The repository declares required inputs; factories cannot supply
    /// them yet.
    pub const REQUIRED_INPUTS: &str = "required_inputs";
    /// The lead brief could not be rendered (unknown skill or command).
    pub const PROMPT_INVALID: &str = "prompt_invalid";
    /// Another workspace creation for this repository is in progress.
    pub const WORKSPACE_CREATE_IN_FLIGHT: &str = "workspace_create_in_flight";
    /// Creating the lead workspace failed.
    pub const WORKSPACE_CREATE_FAILED: &str = "workspace_create_failed";
    /// Every code this module returns besides `FactoryError::CODES`.
    #[cfg(test)]
    pub const ALL: &[&str] = &[
        RECIPE_INVALID,
        CONFIG_INVALID,
        REQUIRED_INPUTS,
        PROMPT_INVALID,
        WORKSPACE_CREATE_IN_FLIGHT,
        WORKSPACE_CREATE_FAILED,
    ];
}

/// What every command here returns on failure, serialized as
/// `{code, message}`. `code` is a `FactoryError` code or one of [`codes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl CommandError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl From<FactoryError> for CommandError {
    fn from(e: FactoryError) -> Self {
        let body = e.to_body();
        Self::new(body.code, body.message)
    }
}

pub type CmdResult<T> = Result<T, CommandError>;

pub(super) fn open_db(path: &Path) -> CmdResult<Database> {
    Database::open(path).map_err(|e| FactoryError::from(e).into())
}

pub(crate) fn emit_updated(app: &AppHandle, factory_id: &str) {
    let _ = app.emit(
        FACTORY_UPDATED_EVENT,
        FactoryUpdatedPayload {
            factory_id: factory_id.to_string(),
        },
    );
}

fn repository_missing(id: &str) -> FactoryError {
    FactoryError::NotFound {
        what: "repository",
        id: id.to_string(),
    }
}

pub(super) fn recipe_issues_error(issues: &[RecipeIssue]) -> CommandError {
    let list = issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ");
    CommandError::new(codes::RECIPE_INVALID, format!("recipe is invalid: {list}"))
}

// ----- recipe for a new factory -----

/// Default worker limit when neither the caller nor the repository's
/// `.claudette.json` (`factory.max_workers`) sets one.
pub const DEFAULT_MAX_WORKERS: i64 = 3;

/// Where [`RecipeForNewFactory::recipe`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeSource {
    /// The repository's `.claudette.json` `factory.recipe`.
    Repo,
    /// The first app-level recipe template.
    Template,
    /// The built-in default recipe.
    Default,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecipeForNewFactory {
    pub recipe: Recipe,
    pub source: RecipeSource,
    /// `validate_recipe` of `recipe`; creation is refused while non-empty.
    pub issues: Vec<RecipeIssue>,
    /// The repository's `.claudette.json` `factory.max_workers`, or `None`
    /// when it sets none (a new factory then gets [`DEFAULT_MAX_WORKERS`]).
    pub max_workers: Option<i64>,
    /// The repository's `.claudette.json` `factory.review` changed the review
    /// role of `recipe`, whose other roles come from `source` (a template or
    /// the default).
    pub repo_review: bool,
    /// The repository's `.claudette.json` `factory.delivery_mode`, or `None`
    /// when it sets none (a new factory then gets `per_task_pr`).
    pub delivery_mode: Option<DeliveryMode>,
}

/// The recipe and worker limit a new factory in `repository_id` would get.
/// Same choice as `recipe::recipe_for_new_factory`, plus where it came from.
pub(crate) fn recipe_for_new_factory_in(
    db: &Database,
    repository_id: &str,
) -> CmdResult<RecipeForNewFactory> {
    let repo = db
        .get_repository(repository_id)
        .map_err(FactoryError::from)?
        .ok_or_else(|| repository_missing(repository_id))?;
    let config = claudette::config::load_config(Path::new(&repo.path))
        .map_err(|e| CommandError::new(codes::CONFIG_INVALID, e))?;
    let templates = recipe::load_recipe_templates(db)
        .map_err(|e| CommandError::new(codes::CONFIG_INVALID, e.to_string()))?;
    let factory_config = config.as_ref().and_then(|c| c.factory.as_ref());
    let source = if factory_config.is_some_and(|f| f.recipe.is_some()) {
        RecipeSource::Repo
    } else if !templates.is_empty() {
        RecipeSource::Template
    } else {
        RecipeSource::Default
    };
    let recipe = recipe::recipe_for_new_factory(config.as_ref(), &templates);
    let issues = recipe::validate_recipe(&recipe);
    let max_workers = factory_config.and_then(|f| f.max_workers);
    let delivery_mode = factory_config.and_then(|f| f.delivery_mode);
    let repo_review = config.as_ref().is_some_and(|c| c.factory_review.is_some());
    Ok(RecipeForNewFactory {
        recipe,
        source,
        issues,
        max_workers,
        repo_review,
        delivery_mode,
    })
}

// ----- create -----

/// `create_factory` input. Fields are snake_case inside the object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateFactoryInput {
    pub repository_id: String,
    pub name: String,
    pub goal: String,
    /// `None`: the repository's or app's recipe, as
    /// `get_recipe_for_new_factory` shows it.
    pub recipe: Option<Recipe>,
    pub max_workers: Option<i64>,
    pub budget_usd: Option<f64>,
    pub permissions: Option<FactoryPermissions>,
    /// Initial backlog, in order. `factory_id` is ignored, and
    /// `depends_on` must be empty (the ids do not exist yet): name
    /// dependencies by position with `depends_on_index`, or add them
    /// afterwards with `update_factory_task`.
    pub tasks: Vec<NewTask>,
    /// The chat the factory is started from: its title and recent text go
    /// into the lead's first brief. Must be a chat of the same repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_chat_session_id: Option<String>,
    /// The agent proposal this setup accepts; it is claimed once, and
    /// linked to the factory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// `false` is "Save as draft": the factory is created paused with its
    /// plan, no brief is sent and nothing runs until the first resume.
    /// Absent means `true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<bool>,
    /// Whether each task opens its own PR (`per_task_pr`, default) or tasks
    /// land onto a shared integration branch (`integration_branch`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<DeliveryMode>,
    /// Custom branch name when `delivery_mode` is `integration_branch`.
    /// When omitted, derived as `<branch_prefix><factory-slug>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_branch: Option<String>,
}

impl CreateFactoryInput {
    /// Whether this creation starts the factory (not "Save as draft").
    pub fn starts(&self) -> bool {
        self.start.unwrap_or(true)
    }
}

/// The lead workspace a [`FactoryHost`] created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CreatedLeadWorkspace {
    pub workspace_id: String,
    pub session_id: String,
    pub worktree_path: String,
    pub branch: String,
    /// The setup script ran and failed (or timed out).
    pub setup_failed: bool,
}

/// Steps of [`create_factory_with`] after the lead workspace exists, for
/// [`FactoryHost::checkpoint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CreateStep {
    /// The lead workspace exists; no factory rows yet.
    WorkspaceCreated,
    /// The factory, its tasks and its lead run are written.
    FactoryWritten,
}

/// What the management flows need from the app. [`TauriHost`] is the real
/// one; tests supply their own.
pub(crate) trait FactoryHost {
    fn db_path(&self) -> &Path;
    /// Create a workspace with `name` preserved (no branch auto-rename),
    /// running the repository's setup. When `branch_name_override` is `Some`,
    /// checks out that exact branch name (used for integration-branch mode).
    /// Created in the repository `hold` holds; keep the hold until the
    /// factory's rows name the workspace.
    async fn create_lead_workspace(
        &self,
        hold: &WorkspaceHold,
        name: &str,
        branch_name_override: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace>;
    /// Resolve the configured branch prefix (empty or ending with `/`) for
    /// deriving a default integration branch name.
    async fn branch_prefix(&self) -> String {
        let (mode, custom) = match Database::open(self.db_path()) {
            Ok(db) => claudette::ops::workspace::read_branch_prefix_settings(&db),
            Err(_) => ("username".to_string(), String::new()),
        };
        claudette::ops::workspace::resolve_branch_prefix(&mode, &custom).await
    }
    /// Undo [`Self::create_lead_workspace`]: stop its agents, remove the
    /// worktree and branch, delete the row. Deleting the row cascades to a
    /// factory it leads. Best effort.
    async fn discard_workspace(&self, workspace_id: &str);
    /// Send `prompt` as a user message in `session_id`.
    async fn send_prompt(
        &self,
        session_id: &str,
        prompt: String,
        agent: &RecipeAgent,
        permission: &str,
    ) -> Result<(), String>;
    /// Stop a workspace's agents and archive it.
    async fn archive_workspace(&self, workspace_id: &str) -> Result<(), String>;
    /// Stop the agent of a chat session through the normal stop path.
    async fn stop_session(&self, session_id: &str) -> Result<(), String>;
    /// Claim the repository's workspace-creation slot (the one
    /// `create_workspace` uses). `false` when another creation holds it.
    fn try_begin_create(&self, repository_id: &str) -> bool;
    /// Release a slot [`Self::try_begin_create`] claimed.
    fn end_create(&self, repository_id: &str);
    /// Announce that a factory changed (`factory-updated`).
    fn factory_updated(&self, factory_id: &str);
    /// Schedule delivery of the factory's pending lead wake (T6b's
    /// `wake::enqueue`): items held while it was paused go out on resume.
    fn wake_lead(&self, factory_id: &str);
    /// Notify the owner about a new factory owner action. No-op in tests.
    fn notify_owner_action(&self, _factory_id: &str, _action_title: &str, _is_approval: bool) {}
    /// Notify the owner that a factory completed. No-op in tests.
    fn notify_factory_completed(&self, _factory_id: &str) {}
    /// Fault injection for tests; the app never fails here.
    fn checkpoint(&self, _step: CreateStep) -> Result<(), String> {
        Ok(())
    }
    /// The app's in-memory factory membership, told before a factory and
    /// its lead run are written and re-read after a factory ends. Required,
    /// so a new production host cannot forget it; only test doubles that
    /// keep none answer `None`.
    fn membership(&self) -> Option<&Membership>;
}

/// Re-read the membership after a factory ended (or a creation was undone),
/// the only times no factory may be open any more. Best effort: on failure
/// it keeps saying a factory may be open, which only costs speed.
fn reload_membership<H: FactoryHost>(host: &H) {
    if let Some(m) = host.membership()
        && let Err(e) = open_db(host.db_path()).and_then(|db| Ok(m.load(&db)?))
    {
        tracing::warn!(target: "claudette::factory", error = %e, "could not reload the factory membership");
    }
}

/// The lead's permission level. The lead drives the factory through MCP
/// tools and the repository, so it runs with full access (D40).
pub const LEAD_PERMISSION: &str = recipe::LEAD_PERMISSION;

/// Sanitized slug derived from the factory name: lowercase ASCII letters and
/// digits joined by single dashes, at most 40 characters (`"factory"` if empty).
pub(crate) fn factory_slug(factory_name: &str) -> String {
    let mut slug = String::new();
    for c in factory_name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug: String = slug.chars().take(40).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "factory".to_string()
    } else {
        slug
    }
}

/// A workspace name derived from the factory name: [`factory_slug`] with
/// `-lead` appended.
pub(crate) fn lead_workspace_name(factory_name: &str) -> String {
    format!("{}-lead", factory_slug(factory_name))
}

/// Everything decided before the lead workspace exists.
struct CreatePlan {
    repo_path: String,
    default_remote: Option<String>,
    base_branch: String,
    recipe: Recipe,
    lead_role: recipe::ResolvedRole,
    name: String,
    max_workers: i64,
    delivery_mode: DeliveryMode,
    custom_integration_branch: Option<String>,
    skills: Vec<claudette::slash_commands::SlashCommand>,
}

pub(super) fn lead_vars(
    factory: &Factory,
    worktree_path: &str,
    branch: &str,
    base: &str,
) -> PromptVars {
    let target = (!base.trim().is_empty()).then(|| base.to_string());
    PromptVars {
        factory_name: factory.name.clone(),
        task_spec: factory.goal.clone(),
        worktree_path: worktree_path.to_string(),
        branch: branch.to_string(),
        base_branch: base.to_string(),
        standing_permissions: describe_standing_permissions_for(
            &factory.permissions,
            factory.delivery_mode,
            RoleKind::Lead,
            factory.integration_branch.as_deref(),
            target.as_deref(),
        ),
        guidance: factory.recipe.guidance.clone(),
        delivery_mode: factory.delivery_mode,
        integration_branch: factory.integration_branch.clone(),
        target_branch: target,
        ..PromptVars::default()
    }
}

/// Derive a unique default integration branch name `<prefix><slug>` (with
/// `-2`, `-3`, ... suffix only if already taken by git, another workspace,
/// or equal to `base_branch`).
async fn derive_integration_branch(
    existing_ws_branches: &std::collections::HashSet<String>,
    repo_path: &str,
    base_branch: &str,
    slug: &str,
    prefix: &str,
) -> CmdResult<String> {
    for attempt in 0..10_000usize {
        let suffix = if attempt == 0 {
            slug.to_string()
        } else {
            format!("{slug}-{}", attempt + 1)
        };
        let candidate = format!("{prefix}{suffix}");
        if (!base_branch.is_empty() && candidate == base_branch)
            || existing_ws_branches.contains(&candidate)
        {
            continue;
        }
        if claudette::git::local_branch_exists(repo_path, &candidate)
            .await
            .unwrap_or(false)
        {
            continue;
        }
        return Ok(candidate);
    }
    Err(CommandError::new(
        codes::WORKSPACE_CREATE_FAILED,
        "could not allocate a unique integration branch name",
    ))
}

/// Validate a create request and resolve its recipe, without writing.
fn plan_create(db: &Database, input: &CreateFactoryInput) -> CmdResult<CreatePlan> {
    let repo = db
        .get_repository(&input.repository_id)
        .map_err(FactoryError::from)?
        .ok_or_else(|| repository_missing(&input.repository_id))?;
    if repo.required_inputs.as_ref().is_some_and(|f| !f.is_empty()) {
        return Err(CommandError::new(
            codes::REQUIRED_INPUTS,
            "this repository declares required workspace inputs; factories cannot fill them in yet",
        ));
    }
    let defaults = recipe_for_new_factory_in(db, &input.repository_id)?;
    let recipe = input.recipe.clone().unwrap_or(defaults.recipe);
    let issues = recipe::validate_recipe(&recipe);
    if !issues.is_empty() {
        return Err(recipe_issues_error(&issues));
    }
    let name = state::clean_factory_name(&input.name)?;
    let max_workers = input
        .max_workers
        .or(defaults.max_workers)
        .unwrap_or(DEFAULT_MAX_WORKERS);
    state::check_max_workers(max_workers)?;
    state::check_budget(input.budget_usd)?;
    let delivery_mode = input
        .delivery_mode
        .or(defaults.delivery_mode)
        .unwrap_or_default();
    let custom_integration_branch = state::check_delivery_options(
        delivery_mode,
        input.integration_branch.as_deref(),
        repo.base_branch.as_deref(),
    )?;
    for task in &input.tasks {
        state::validate_new_task(task)?;
        if !task.depends_on.is_empty() {
            return Err(FactoryError::Invalid(format!(
                "initial task {:?} has dependencies; add them after creation",
                task.title
            ))
            .into());
        }
    }
    claudette::factory::setup::check_dependency_indexes(&input.tasks)?;
    if let Some(session) = &input.source_chat_session_id {
        claudette::factory::setup::check_source_chat(db, session, &input.repository_id)?;
    }
    if let Some(id) = &input.proposal_id {
        super::proposals::check_acceptable(db, id, &input.repository_id)?;
    }
    let lead_id = recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Lead)
        .map(|r| r.id.clone())
        .ok_or_else(|| CommandError::new(codes::RECIPE_INVALID, "recipe has no lead role"))?;
    let lead_role = recipe::resolve_role(&recipe, &lead_id)
        .map_err(|e| CommandError::new(codes::RECIPE_INVALID, e.to_string()))?;
    let repo_path = PathBuf::from(&repo.path);
    let skills = claudette::slash_commands::discover_slash_commands(Some(&repo_path));
    // Render once now so an unknown skill or command refuses the create
    // before anything exists.
    let probe = Factory {
        id: String::new(),
        repository_id: repo.id.clone(),
        lead_workspace_id: String::new(),
        lead_session_id: None,
        name: name.clone(),
        goal: input.goal.clone(),
        recipe: recipe.clone(),
        permissions: input.permissions.clone().unwrap_or_default(),
        max_workers,
        budget_usd: input.budget_usd,
        status: claudette::model::FactoryStatus::Active,
        next_decision_seq: 1,
        created_at: String::new(),
        updated_at: String::new(),
        delivery_mode,
        integration_branch: custom_integration_branch.clone(),
        pr_number: None,
        pr_url: None,
    };
    recipe::render_prompt(&lead_role, &lead_vars(&probe, "", "", ""), &skills)
        .map_err(|e| CommandError::new(codes::PROMPT_INVALID, e.to_string()))?;
    Ok(CreatePlan {
        repo_path: repo.path,
        default_remote: repo.default_remote,
        base_branch: repo.base_branch.clone().unwrap_or_default(),
        recipe,
        lead_role,
        name,
        max_workers,
        delivery_mode,
        custom_integration_branch,
        skills,
    })
}

/// Write the factory, its tasks and its running lead run in one
/// transaction (D26).
fn write_factory_rows(
    db: &Database,
    input: &CreateFactoryInput,
    plan: &CreatePlan,
    ws: &CreatedLeadWorkspace,
) -> CmdResult<(Factory, String)> {
    let draft = (!input.starts()).then_some(input.source_chat_session_id.as_deref());
    let (factory, run) = claudette::factory::lead::create_factory_started_by(
        db,
        NewFactory {
            repository_id: input.repository_id.clone(),
            lead_workspace_id: ws.workspace_id.clone(),
            lead_session_id: Some(ws.session_id.clone()),
            name: plan.name.clone(),
            goal: input.goal.clone(),
            recipe: plan.recipe.clone(),
            permissions: input.permissions.clone().unwrap_or_default(),
            max_workers: plan.max_workers,
            budget_usd: input.budget_usd,
            delivery_mode: Some(plan.delivery_mode),
            integration_branch: (plan.delivery_mode == DeliveryMode::IntegrationBranch)
                .then(|| ws.branch.clone()),
        },
        input.tasks.clone(),
        NewLeadRun {
            role_id: plan.lead_role.id.clone(),
            agent: plan.lead_role.agents.first().cloned().unwrap_or_default(),
            permission: LEAD_PERMISSION.to_string(),
            chat_session_id: ws.session_id.clone(),
            choice_reason: Some("factory created".to_string()),
        },
        draft,
        &super::started_by::starter()?,
    )?;
    Ok((factory, run.id))
}

/// Holds a repository's creation slot through a [`FactoryHost`]; released
/// on drop, on every exit path.
struct CreateSlot<'a, H: FactoryHost> {
    host: &'a H,
    repository_id: String,
}

impl<H: FactoryHost> Drop for CreateSlot<'_, H> {
    fn drop(&mut self) {
        self.host.end_create(&self.repository_id);
    }
}

fn claim_create_slot<'a, H: FactoryHost>(
    host: &'a H,
    repository_id: &str,
) -> CmdResult<CreateSlot<'a, H>> {
    if !host.try_begin_create(repository_id) {
        return Err(CommandError::new(
            codes::WORKSPACE_CREATE_IN_FLIGHT,
            "a workspace is already being created in this repository",
        ));
    }
    Ok(CreateSlot {
        host,
        repository_id: repository_id.to_string(),
    })
}

/// Undo a creation that failed after the lead workspace exists: drop any
/// factory rows written for it, then the workspace itself.
async fn roll_back<H: FactoryHost>(host: &H, workspace_id: &str) {
    if let Ok(db) = open_db(host.db_path())
        && let Ok(Some(f)) = db.get_factory_by_lead_workspace(workspace_id)
        && let Err(e) = claudette::factory::lead::discard_new_factory(&db, &f.id)
    {
        tracing::error!(
            target: "claudette::factory",
            factory_id = %f.id,
            error = %e,
            "could not discard the factory of a failed creation"
        );
    }
    host.discard_workspace(workspace_id).await;
}

/// Create a factory: validate, create the lead workspace, write the
/// factory, its tasks and its running lead run in one transaction, then
/// send the lead brief. Holds the repository's creation slot throughout.
/// A failure before the brief removes the workspace and everything
/// written; after that nothing fails the command (a failed send fails the
/// lead run and opens an owner action).
pub(crate) async fn create_factory_with<H: FactoryHost>(
    host: &H,
    input: CreateFactoryInput,
) -> CmdResult<Factory> {
    let _slot = claim_create_slot(host, &input.repository_id)?;
    let (plan, mut proposal) = {
        let db = open_db(host.db_path())?;
        let plan = plan_create(&db, &input)?;
        // Claimed before anything exists, so two sheets accepting the same
        // proposal create one factory; given back if the creation fails.
        let proposal = super::proposals::ClaimedProposal::claim(
            host,
            &db,
            input.proposal_id.as_deref(),
            &input.repository_id,
        )?;
        (plan, proposal)
    };
    let target_base =
        if plan.base_branch.is_empty() && plan.delivery_mode == DeliveryMode::IntegrationBranch {
            claudette::git::default_branch(&plan.repo_path, plan.default_remote.as_deref())
                .await
                .unwrap_or_else(|_| "main".to_string())
        } else {
            plan.base_branch.clone()
        };
    let branch_name_override = match plan.delivery_mode {
        DeliveryMode::PerTaskPr => None,
        DeliveryMode::IntegrationBranch => match &plan.custom_integration_branch {
            Some(custom) => Some(custom.clone()),
            None => {
                let prefix = host.branch_prefix().await;
                let slug = factory_slug(&plan.name);
                let existing_ws_branches: std::collections::HashSet<String> = {
                    let db = open_db(host.db_path())?;
                    db.list_workspaces()
                        .map_err(FactoryError::from)?
                        .into_iter()
                        .filter(|w| w.repository_id == input.repository_id)
                        .map(|w| w.branch_name)
                        .collect()
                };
                Some(
                    derive_integration_branch(
                        &existing_ws_branches,
                        &plan.repo_path,
                        &target_base,
                        &slug,
                        &prefix,
                    )
                    .await?,
                )
            }
        },
    };
    // The lead's workspace and chat exist, while the setup script runs,
    // before the factory's rows name them: held as the factory's until then,
    // so nobody but the owner can prompt the chat remotely meanwhile.
    let hold = WorkspaceHold::begin(host.db_path(), &input.repository_id)?;
    let ws = host
        .create_lead_workspace(
            &hold,
            &lead_workspace_name(&plan.name),
            branch_name_override.as_deref(),
        )
        .await?;

    let step = |s| -> CmdResult<()> {
        host.checkpoint(s)
            .map_err(|e| FactoryError::Invalid(e).into())
    };
    // Before the rows exist: the lead session and "a factory is open" must
    // never be missed by a Stop or turn end that races the creation.
    let creating = host.membership().map(|m| {
        m.bind(&ws.session_id);
        m.begin_create()
    });
    let written = step(CreateStep::WorkspaceCreated)
        .and_then(|_| open_db(host.db_path()))
        .and_then(|db| write_factory_rows(&db, &input, &plan, &ws))
        .and_then(|rows| step(CreateStep::FactoryWritten).map(|_| rows));
    let (factory, run_id) = match written {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                workspace_id = %ws.workspace_id,
                error = %e,
                "factory creation failed after the lead workspace was created; removing it"
            );
            roll_back(host, &ws.workspace_id).await;
            drop(creating);
            drop(hold);
            reload_membership(host);
            return Err(e);
        }
    };
    drop(creating);
    drop(hold);

    // The factory exists from here on: nothing below may fail the command,
    // or the caller would retry and create a second factory. Problems are
    // logged and surfaced as owner actions instead.
    proposal.link(&factory.id);
    if let Some(session) = &input.source_chat_session_id {
        super::start::record_source_chat(host, &factory.id, session);
    }
    // A draft sends nothing: its first resume sends the brief.
    if input.starts() {
        let vars = lead_vars(&factory, &ws.worktree_path, &ws.branch, &target_base);
        let source = input.source_chat_session_id.as_deref();
        let sent = match recipe::render_prompt(&plan.lead_role, &vars, &plan.skills) {
            Ok(prompt) => {
                let text = super::start::with_source_chat(host, prompt.text, source);
                let agent = plan.lead_role.agents.first().cloned().unwrap_or_default();
                super::start::deliver_first_brief(
                    host,
                    &factory.id,
                    &ws.session_id,
                    text,
                    &agent,
                    source,
                )
                .await
            }
            Err(e) => Err(e.to_string()),
        };
        if let Err(error) = sent {
            record_failed_brief(host, &factory.id, &run_id, &error);
        }
    }
    if ws.setup_failed {
        best_effort(&factory.id, "record the failed setup script", || {
            journal::add_owner_action(
                &open_db(host.db_path())?,
                &factory.id,
                None,
                SETUP_FAILED_ACTION,
            )?;
            host.notify_owner_action(&factory.id, SETUP_FAILED_ACTION, false);
            Ok(())
        });
    }
    host.factory_updated(&factory.id);
    let current = open_db(host.db_path())
        .and_then(|db| Ok(state::get_factory(&db, &factory.id)?))
        .unwrap_or(factory);
    Ok(current)
}

/// A lead brief that could not be sent: fail the lead run and open an
/// owner action. Best effort; never fails the caller.
pub(super) fn record_failed_brief<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    run_id: &str,
    error: &str,
) {
    tracing::warn!(
        target: "claudette::factory",
        factory_id,
        error = %error,
        "lead brief could not be sent"
    );
    best_effort(factory_id, "fail the lead run", || {
        runs::settle_run(
            &open_db(host.db_path())?,
            run_id,
            RunOutcome::Failed {
                error: format!("lead brief could not be sent: {error}"),
            },
        )?;
        Ok(())
    });
    best_effort(factory_id, "record the failed brief", || {
        let msg = format!("Lead brief could not be sent: {error}");
        journal::add_owner_action(&open_db(host.db_path())?, factory_id, None, &msg)?;
        host.notify_owner_action(factory_id, &msg, false);
        Ok(())
    });
}

/// The owner action opened when the lead workspace's setup script failed.
pub const SETUP_FAILED_ACTION: &str = "The lead workspace's setup script failed. Check the setup script and rerun it before relying on the lead.";

/// Run a follow-up write whose failure must not fail the command; log it.
pub(super) fn best_effort(factory_id: &str, what: &str, f: impl FnOnce() -> CmdResult<()>) {
    if let Err(e) = f() {
        tracing::error!(
            target: "claudette::factory",
            factory_id,
            error = %e,
            "could not {what}"
        );
    }
}

// ----- complete and archive -----

/// Stop the lead session's agent after its factory ended (D28). The run is
/// already settled; this only ends the process. Best effort.
async fn stop_lead<H: FactoryHost>(host: &H, factory: &Factory) {
    if let Some(session) = &factory.lead_session_id
        && let Err(e) = host.stop_session(session).await
    {
        tracing::warn!(
            target: "claudette::factory",
            factory_id = %factory.id,
            error = %e,
            "could not stop the lead agent"
        );
    }
}

/// Resolve an ended factory's settled review rounds and close its review
/// loop asks now, not at the next launch: an ended factory waits on no
/// one. Never fails the end.
async fn sweep_ended<H: FactoryHost>(host: &H, factory_id: &str) {
    if let Err(e) = claudette::factory::review_rounds::resolve::sweep(
        host.db_path(),
        factory_id,
        chrono::Utc::now(),
    )
    .await
    {
        tracing::warn!(
            target: "claudette::factory",
            factory_id,
            error = %e,
            "could not sweep the ended factory's review rounds"
        );
    }
}

/// Complete a factory, settling its lead run `completed` (D22), then stop
/// the lead's agent (D28).
pub(crate) async fn complete_factory_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
) -> CmdResult<Factory> {
    let factory = {
        let db = open_db(host.db_path())?;
        claudette::factory::lead::complete_factory_with_lead(&db, factory_id)?
    };
    sweep_ended(host, factory_id).await;
    reload_membership(host);
    host.factory_updated(factory_id);
    host.notify_factory_completed(factory_id);
    stop_lead(host, &factory).await;
    Ok(factory)
}

/// Archive a factory, settling its lead run `stopped` (D22), then stop the
/// lead's agent (D28). With `archive_workers`, also archive every
/// non-archived worker workspace (agents stopped, branch kept). The
/// factory's archive is the guard: refused while a worker or reviewer run
/// is unsettled, and then no workspace is touched. Once it has committed
/// nothing fails the command: a worker that cannot be archived becomes an
/// owner action. On an already-archived factory, `archive_workers = true`
/// runs the worker sweep again (a retry); `false` is refused.
pub(crate) async fn archive_factory_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    archive_workers: bool,
) -> CmdResult<Factory> {
    let (factory, workers, retry) = {
        let db = open_db(host.db_path())?;
        let current = state::get_factory(&db, factory_id)?;
        let workers = if archive_workers {
            worker_workspaces(&db, factory_id)?
        } else {
            Vec::new()
        };
        // A retry on an archived factory only sweeps workers: the lead was
        // stopped by the first archive, and the owner may have restarted
        // its chat since.
        let retry = archive_workers && current.status == FactoryStatus::Archived;
        let factory = if retry {
            current
        } else {
            claudette::factory::lead::archive_factory_with_lead(&db, factory_id)?
        };
        (factory, workers, retry)
    };
    sweep_ended(host, factory_id).await;
    reload_membership(host);
    if !retry {
        stop_lead(host, &factory).await;
    }
    for ws in workers {
        if let Err(e) = host.archive_workspace(&ws).await {
            tracing::warn!(
                target: "claudette::factory",
                factory_id,
                workspace_id = %ws,
                error = %e,
                "could not archive a factory worker workspace"
            );
            best_effort(factory_id, "record a worker that failed to archive", || {
                let msg = format!("Worker workspace {ws} could not be archived: {e}");
                journal::add_owner_action(&open_db(host.db_path())?, factory_id, None, &msg)?;
                host.notify_owner_action(factory_id, &msg, false);
                Ok(())
            });
        }
    }
    host.factory_updated(factory_id);
    Ok(factory)
}

/// Active (not archived) workspaces attached to the factory's tasks.
fn worker_workspaces(db: &Database, factory_id: &str) -> CmdResult<Vec<String>> {
    let tasks = state::list_tasks(db, factory_id)?;
    let workspaces = db.list_workspaces().map_err(FactoryError::from)?;
    let mut out = Vec::new();
    for task in tasks {
        let Some(ws) = task.workspace_id else {
            continue;
        };
        if out.contains(&ws) {
            continue;
        }
        if workspaces
            .iter()
            .any(|w| w.id == ws && w.status != WorkspaceStatus::Archived)
        {
            out.push(ws);
        }
    }
    Ok(out)
}

// ----- the app's host -----

/// [`FactoryHost`] over the running app.
pub(crate) struct TauriHost<'a> {
    pub app: &'a AppHandle,
    pub state: &'a AppState,
}

impl FactoryHost for TauriHost<'_> {
    fn db_path(&self) -> &Path {
        &self.state.db_path
    }

    fn membership(&self) -> Option<&Membership> {
        Some(&super::host::app_runtime().membership)
    }

    async fn create_lead_workspace(
        &self,
        hold: &WorkspaceHold,
        name: &str,
        branch_name_override: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace> {
        let created = crate::commands::workspace::create_workspace_inner(
            hold.repository_id(),
            name,
            false,
            true,
            None,
            None,
            branch_name_override,
            false,
            None,
            self.app,
            self.state,
        )
        .await
        .map_err(|e| CommandError::new(codes::WORKSPACE_CREATE_FAILED, e))?;
        Ok(CreatedLeadWorkspace {
            setup_failed: created.setup_result.as_ref().is_some_and(|r| !r.success),
            worktree_path: created.workspace.worktree_path.clone().unwrap_or_default(),
            branch: created.workspace.branch_name.clone(),
            workspace_id: created.workspace.id,
            session_id: created.default_session_id,
        })
    }

    async fn branch_prefix(&self) -> String {
        let (mode, custom) = match Database::open(&self.state.db_path) {
            Ok(db) => claudette::ops::workspace::read_branch_prefix_settings(&db),
            Err(_) => ("username".to_string(), String::new()),
        };
        claudette::ops::workspace::resolve_branch_prefix(&mode, &custom).await
    }

    async fn discard_workspace(&self, workspace_id: &str) {
        if let Err(e) = crate::commands::workspace::delete_workspace(
            workspace_id.to_string(),
            self.app.clone(),
            self.app.state::<AppState>(),
            self.app.state::<Arc<McpSupervisor>>(),
        )
        .await
        {
            tracing::error!(
                target: "claudette::factory",
                workspace_id,
                error = %e,
                "could not remove the lead workspace of a failed factory creation"
            );
        }
    }

    async fn send_prompt(
        &self,
        session_id: &str,
        prompt: String,
        agent: &RecipeAgent,
        permission: &str,
    ) -> Result<(), String> {
        crate::commands::scheduling::dispatch_prompt_with(
            self.app.clone(),
            session_id.to_string(),
            prompt,
            crate::commands::scheduling::DispatchOptions {
                backend_id: agent.backend_id.clone(),
                model: agent.model.clone(),
                effort: agent.effort.clone(),
                permission_level: Some(permission.to_string()),
                ..Default::default()
            },
        )
        .await
    }

    async fn archive_workspace(&self, workspace_id: &str) -> Result<(), String> {
        let args = {
            let db = Database::open(&self.state.db_path).map_err(|e| e.to_string())?;
            let repo = match db
                .list_workspaces()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|w| w.id == workspace_id)
            {
                // Somebody archived it since the caller looked: done.
                Some(w) if w.status == WorkspaceStatus::Archived => return Ok(()),
                Some(w) => db
                    .get_repository(&w.repository_id)
                    .map_err(|e| e.to_string())?,
                None => None,
            };
            worker_archive_args(repo.as_ref())
        };
        let supervisor = self.app.state::<Arc<McpSupervisor>>();
        crate::commands::workspace::archive_workspace_inner(
            workspace_id,
            args.delete_branch_override,
            args.skip_archive_script,
            self.app,
            self.state,
            &supervisor,
        )
        .await
        .map(|_| ())
    }

    async fn stop_session(&self, session_id: &str) -> Result<(), String> {
        crate::commands::chat::lifecycle::stop_agent(
            session_id.to_string(),
            self.app.clone(),
            self.app.state::<AppState>(),
        )
        .await
    }

    fn try_begin_create(&self, repository_id: &str) -> bool {
        self.state.try_begin_workspace_create(repository_id)
    }

    fn end_create(&self, repository_id: &str) {
        self.state.end_workspace_create(repository_id);
    }

    fn factory_updated(&self, factory_id: &str) {
        emit_updated(self.app, factory_id);
    }

    fn wake_lead(&self, factory_id: &str) {
        super::wake::enqueue(self.app, factory_id);
    }

    fn notify_owner_action(&self, factory_id: &str, action_title: &str, is_approval: bool) {
        super::notifications::notify_owner_action(self.app, factory_id, action_title, is_approval);
    }

    fn notify_factory_completed(&self, factory_id: &str) {
        super::notifications::notify_factory_completed(self.app, factory_id);
    }
}

/// How a factory archives a worker workspace: unattended, so the
/// repository's archive script runs only when the owner set it to run
/// without asking, and the branch and row are always kept (a worker's
/// branch may hold unmerged work, and its task keeps the link), whatever
/// the "delete branch on archive" setting says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerArchiveArgs {
    pub delete_branch_override: Option<bool>,
    pub skip_archive_script: bool,
}

pub(crate) fn worker_archive_args(
    repo: Option<&claudette::model::Repository>,
) -> WorkerArchiveArgs {
    WorkerArchiveArgs {
        delete_branch_override: Some(false),
        skip_archive_script: !repo.is_some_and(|r| r.archive_script_auto_run),
    }
}

// ----- host-generic mutations; each announces `factory-updated` -----

/// Apply a settings patch. A changed recipe is refused with
/// `recipe_invalid` (listing the issues) before anything is written.
pub(crate) fn update_factory_settings_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    patch: FactorySettingsPatch,
) -> CmdResult<Factory> {
    if let Some(recipe) = &patch.recipe {
        let issues = recipe::validate_recipe(recipe);
        if !issues.is_empty() {
            return Err(recipe_issues_error(&issues));
        }
    }
    // A raised or cleared budget ends the budget hold (D44): deliver what
    // waited, now rather than at the supervisor's next tick. With the
    // budget still reached the delivery holds again.
    let budget_changed = patch.budget_usd.is_some();
    let factory = state::update_factory_settings(&open_db(host.db_path())?, factory_id, patch)?;
    host.factory_updated(factory_id);
    if budget_changed {
        host.wake_lead(factory_id);
    }
    Ok(factory)
}

pub(crate) fn pause_factory_with<H: FactoryHost>(host: &H, factory_id: &str) -> CmdResult<Factory> {
    let factory = state::pause_factory(&open_db(host.db_path())?, factory_id)?;
    host.factory_updated(factory_id);
    Ok(factory)
}

pub(crate) fn resume_factory_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    by: &ResumedBy,
) -> CmdResult<Factory> {
    let db = open_db(host.db_path())?;
    let factory = state::resume_factory_by(&db, factory_id, by)?;
    // Resuming also ends a hold the owner's Stop in the lead tab started.
    if let Err(e) = claudette::factory::lead_hold::release_wakes(&db, &factory, "resume") {
        tracing::warn!(target: "claudette::factory", factory_id, error = %e, "could not release held wakes");
    }
    drop(db);
    host.factory_updated(factory_id);
    host.wake_lead(factory_id);
    Ok(factory)
}

pub(crate) fn create_factory_task_with<H: FactoryHost>(
    host: &H,
    input: NewTask,
) -> CmdResult<FactoryTask> {
    let task = state::create_task(&open_db(host.db_path())?, input)?;
    host.factory_updated(&task.factory_id);
    Ok(task)
}

/// A task the owner adds (the app, or the CLI outside an agent session).
/// Unlike the lead's own `task_create`, it wakes the lead (D42): the task
/// is written with an `owner_task_added` note, which the next wake lists.
/// The wake is the ordinary one, so tasks added close together share one
/// lead turn (the debounce, then one batch since the cursor), and nothing
/// is sent while the factory is paused or the owner has stopped the lead;
/// the note stays pending until the factory resumes.
pub(crate) fn create_owner_factory_task_with<H: FactoryHost>(
    host: &H,
    input: NewTask,
) -> CmdResult<FactoryTask> {
    let task = state::create_task_by_owner(
        &open_db(host.db_path())?,
        input,
        super::started_by::decided_by().as_ref(),
    )?;
    host.factory_updated(&task.factory_id);
    host.wake_lead(&task.factory_id);
    Ok(task)
}

pub(crate) fn update_factory_task_with<H: FactoryHost>(
    host: &H,
    task_id: &str,
    patch: TaskPatch,
) -> CmdResult<FactoryTask> {
    let task = state::update_task(&open_db(host.db_path())?, task_id, patch)?;
    host.factory_updated(&task.factory_id);
    Ok(task)
}

pub(crate) fn reorder_factory_backlog_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_ids: &[String],
) -> CmdResult<()> {
    let db = open_db(host.db_path())?;
    // An unknown factory is `not_found`, before the ids are checked.
    state::get_factory(&db, factory_id)?;
    state::reorder_backlog(&db, factory_id, task_ids)?;
    host.factory_updated(factory_id);
    Ok(())
}

pub(crate) fn complete_factory_owner_action_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    action_id: i64,
    note: Option<&str>,
) -> CmdResult<FactoryEvent> {
    let event = journal::complete_owner_action_by(
        &open_db(host.db_path())?,
        factory_id,
        action_id,
        note.unwrap_or(""),
        super::started_by::decided_by().as_ref(),
    )?;
    host.factory_updated(factory_id);
    // An action on a task is the owner's approval: tell the lead (D37).
    if event.task_id.is_some() {
        host.wake_lead(factory_id);
    }
    Ok(event)
}

// ----- inner functions (T9 calls these) -----

pub(crate) async fn create_factory_inner(
    app: &AppHandle,
    state: &AppState,
    input: CreateFactoryInput,
) -> CmdResult<Factory> {
    create_factory_with(&TauriHost { app, state }, input).await
}

#[cfg(test)]
pub(crate) fn validate_factory_recipe_inner(recipe: &Recipe) -> Vec<RecipeIssue> {
    recipe::validate_recipe(recipe)
}

pub(crate) fn get_recipe_for_new_factory_inner(
    state: &AppState,
    repository_id: &str,
) -> CmdResult<RecipeForNewFactory> {
    recipe_for_new_factory_in(&open_db(&state.db_path)?, repository_id)
}

pub(crate) fn get_factory_status_in(
    db: &Database,
    factory_id: &str,
) -> CmdResult<FactoryStatusSnapshot> {
    Ok(status::factory_status_with(
        db,
        factory_id,
        chrono::Utc::now(),
        &super::stall::status_inputs(db)?,
    )?)
}

pub(crate) fn get_factory_status_inner(
    state: &AppState,
    factory_id: &str,
) -> CmdResult<FactoryStatusSnapshot> {
    get_factory_status_in(&open_db(&state.db_path)?, factory_id)
}

pub(crate) fn get_factory_for_workspace_in(
    db: &Database,
    workspace_id: &str,
) -> CmdResult<Option<FactoryMembership>> {
    Ok(status::factory_for_workspace(db, workspace_id)?)
}

pub(crate) fn get_factory_for_workspace_inner(
    state: &AppState,
    workspace_id: &str,
) -> CmdResult<Option<FactoryMembership>> {
    get_factory_for_workspace_in(&open_db(&state.db_path)?, workspace_id)
}

pub(crate) fn update_factory_settings_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    patch: FactorySettingsPatch,
) -> CmdResult<Factory> {
    update_factory_settings_with(&TauriHost { app, state }, factory_id, patch)
}

pub(crate) fn pause_factory_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
) -> CmdResult<Factory> {
    pause_factory_with(&TauriHost { app, state }, factory_id)
}

/// Resume a factory, or start a never-started draft (its first brief).
/// The app's Resume button is the owner's.
pub(crate) async fn resume_or_start_factory_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
) -> CmdResult<Factory> {
    super::start::resume_or_start_factory_with(&TauriHost { app, state }, factory_id, false).await
}

pub(crate) async fn complete_factory_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
) -> CmdResult<Factory> {
    complete_factory_with(&TauriHost { app, state }, factory_id).await
}

pub(crate) async fn archive_factory_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    archive_workers: bool,
) -> CmdResult<Factory> {
    archive_factory_with(&TauriHost { app, state }, factory_id, archive_workers).await
}

pub(crate) fn create_factory_task_inner(
    app: &AppHandle,
    state: &AppState,
    input: NewTask,
) -> CmdResult<FactoryTask> {
    // The app's "add task" is the owner's.
    create_owner_factory_task_with(&TauriHost { app, state }, input)
}

pub(crate) fn update_factory_task_inner(
    app: &AppHandle,
    state: &AppState,
    task_id: &str,
    patch: TaskPatch,
) -> CmdResult<FactoryTask> {
    update_factory_task_with(&TauriHost { app, state }, task_id, patch)
}

pub(crate) fn reorder_factory_backlog_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    task_ids: &[String],
) -> CmdResult<()> {
    reorder_factory_backlog_with(&TauriHost { app, state }, factory_id, task_ids)
}

pub(crate) fn complete_factory_owner_action_inner(
    app: &AppHandle,
    state: &AppState,
    factory_id: &str,
    action_id: i64,
    note: Option<&str>,
) -> CmdResult<FactoryEvent> {
    complete_factory_owner_action_with(&TauriHost { app, state }, factory_id, action_id, note)
}

/// Default and largest page for [`list_factory_events_page_in`].
pub const EVENTS_PAGE_DEFAULT: i64 = 200;
pub const EVENTS_PAGE_MAX: i64 = 500;

pub(crate) fn list_factory_events_page_in(
    db: &Database,
    factory_id: &str,
    after_id: Option<i64>,
    limit: Option<i64>,
) -> CmdResult<Vec<FactoryEvent>> {
    state::get_factory(db, factory_id)?;
    let limit = limit
        .unwrap_or(EVENTS_PAGE_DEFAULT)
        .clamp(1, EVENTS_PAGE_MAX) as u32;
    Ok(db
        .list_factory_events_page(factory_id, after_id, limit)
        .map_err(FactoryError::from)?)
}

/// [`list_factory_events_page_in`] for one task (the task drawer): the
/// task filter applies before the limit, so an old task's decisions and
/// review notes are found however long the factory's log has grown.
pub(crate) fn list_factory_task_events_page_in(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    after_id: Option<i64>,
    limit: Option<i64>,
) -> CmdResult<Vec<FactoryEvent>> {
    state::get_factory(db, factory_id)?;
    let limit = limit
        .unwrap_or(EVENTS_PAGE_DEFAULT)
        .clamp(1, EVENTS_PAGE_MAX) as u32;
    Ok(journal::list_task_events_page(
        db, factory_id, task_id, after_id, limit,
    )?)
}

pub(crate) fn get_factory_usage_in(db: &Database, factory_id: &str) -> CmdResult<FactoryUsage> {
    Ok(claudette::factory::usage::factory_usage(db, factory_id)?)
}

pub(crate) fn get_factory_usage_inner(
    state: &AppState,
    factory_id: &str,
) -> CmdResult<FactoryUsage> {
    get_factory_usage_in(&open_db(&state.db_path)?, factory_id)
}

// ----- CI auto-fix -----

/// [`in_running_factory`] using an already-open database connection.
pub(crate) fn in_running_factory_in(db: &Database, workspace_id: &str) -> bool {
    match status::factory_for_workspace(db, workspace_id) {
        Ok(membership) => membership
            .is_some_and(|m| matches!(m.status, FactoryStatus::Active | FactoryStatus::Paused)),
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                workspace_id,
                error = %e,
                "could not check factory membership"
            );
            false
        }
    }
}

/// Whether `workspace_id` leads or works for a factory that is active or
/// paused (D29). CI auto-fix and PR auto-archive skip these: the factory's
/// lead decides how a failing or merged worker is handled. Workspaces of a
/// completed or archived factory behave as ordinary ones. A lookup error
/// counts as "no" so ordinary workspaces keep their automation.
pub(crate) fn in_running_factory(db_path: &Path, workspace_id: &str) -> bool {
    match Database::open(db_path) {
        Ok(db) => in_running_factory_in(&db, workspace_id),
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                workspace_id,
                error = %e,
                "could not check factory membership"
            );
            false
        }
    }
}

// ----- Tauri commands -----

#[tauri::command]
pub async fn create_factory(
    input: CreateFactoryInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    create_factory_inner(&app, &state, input).await
}

#[tauri::command]
pub async fn get_recipe_for_new_factory(
    repository_id: String,
    state: State<'_, AppState>,
) -> CmdResult<RecipeForNewFactory> {
    get_recipe_for_new_factory_inner(&state, &repository_id)
}

#[tauri::command]
pub async fn validate_factory_recipe(
    recipe: Recipe,
    script_edited: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RecipeIssue>> {
    super::recipes::validate_recipe_in(&open_db(&state.db_path)?, &recipe, script_edited)
}

#[tauri::command]
pub async fn get_factory_status(
    factory_id: String,
    state: State<'_, AppState>,
) -> CmdResult<FactoryStatusSnapshot> {
    get_factory_status_inner(&state, &factory_id)
}

#[tauri::command]
pub async fn get_factory_for_workspace(
    workspace_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<FactoryMembership>> {
    get_factory_for_workspace_inner(&state, &workspace_id)
}

#[tauri::command]
pub async fn update_factory_settings(
    factory_id: String,
    patch: FactorySettingsPatch,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    update_factory_settings_inner(&app, &state, &factory_id, patch)
}

#[tauri::command]
pub async fn pause_factory(
    factory_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    pause_factory_inner(&app, &state, &factory_id)
}

#[tauri::command]
pub async fn resume_factory(
    factory_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    resume_or_start_factory_inner(&app, &state, &factory_id).await
}

#[tauri::command]
pub async fn complete_factory(
    factory_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    complete_factory_inner(&app, &state, &factory_id).await
}

#[tauri::command]
pub async fn archive_factory(
    factory_id: String,
    archive_workers: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    archive_factory_inner(&app, &state, &factory_id, archive_workers).await
}

#[tauri::command]
pub async fn create_factory_task(
    input: NewTask,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryTask> {
    create_factory_task_inner(&app, &state, input)
}

#[tauri::command]
pub async fn update_factory_task(
    task_id: String,
    patch: TaskPatch,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryTask> {
    update_factory_task_inner(&app, &state, &task_id, patch)
}

#[tauri::command]
pub async fn reorder_factory_backlog(
    factory_id: String,
    task_ids: Vec<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    reorder_factory_backlog_inner(&app, &state, &factory_id, &task_ids)
}

#[tauri::command]
pub async fn complete_factory_owner_action(
    factory_id: String,
    action_id: i64,
    note: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryEvent> {
    complete_factory_owner_action_inner(&app, &state, &factory_id, action_id, note.as_deref())
}

#[tauri::command]
pub async fn list_factory_events_page(
    factory_id: String,
    after_id: Option<i64>,
    limit: Option<i64>,
    task_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<FactoryEvent>> {
    let db = open_db(&state.db_path)?;
    match task_id.as_deref() {
        Some(task) => list_factory_task_events_page_in(&db, &factory_id, task, after_id, limit),
        None => list_factory_events_page_in(&db, &factory_id, after_id, limit),
    }
}

#[tauri::command]
pub async fn get_factory_usage(
    factory_id: String,
    state: State<'_, AppState>,
) -> CmdResult<FactoryUsage> {
    get_factory_usage_inner(&state, &factory_id)
}

#[tauri::command]
pub async fn link_factory_pr(
    factory_id: String,
    pr_number: Option<i64>,
    pr_url: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<Factory> {
    super::lead_ops::link_factory_pr_inner(&app, &state, &factory_id, pr_number, pr_url.as_deref())
}

#[cfg(test)]
mod tests;
