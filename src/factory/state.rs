//! Factory lifecycle, tasks and the task stage machine. Every write goes
//! through a guarded `Database` method that touches only its own columns, so
//! a stage move, a link update and a spec edit from different actors never
//! overwrite each other.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::{
    DeliveryMode, Factory, FactoryPermissions, FactoryStatus, FactoryTask, Recipe, TaskRisk,
    TaskStage,
};

use super::decided_by::{self, DecidedBy};
use super::leases::normalize_repo_path;
use super::orchestration::OWNER_TASK_ADDED;
use super::outcome::{
    AgentFinish, AttachOutcome, CreateFactoryOutcome, FactoryStatusOutcome, SettingsOutcome,
    StageMoveOutcome, WorkspaceProblem,
};
use super::starter::{ResumedBy, Starter};
use super::{FactoryError, Result};

// ----- reads -----

pub fn get_factory(db: &Database, factory_id: &str) -> Result<Factory> {
    db.get_factory(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))
}

pub fn get_task(db: &Database, task_id: &str) -> Result<FactoryTask> {
    db.get_factory_task(task_id)?
        .ok_or_else(|| FactoryError::not_found("task", task_id))
}

/// A factory's tasks in board order.
pub fn list_tasks(db: &Database, factory_id: &str) -> Result<Vec<FactoryTask>> {
    Ok(db.list_factory_tasks(factory_id)?)
}

// ----- factories -----

/// What the owner fills in to create a factory.
#[derive(Debug, Clone, PartialEq)]
pub struct NewFactory {
    pub repository_id: String,
    /// An existing workspace of `repository_id` that is neither a factory
    /// lead nor a factory worker.
    pub lead_workspace_id: String,
    pub lead_session_id: Option<String>,
    pub name: String,
    pub goal: String,
    pub recipe: Recipe,
    pub permissions: FactoryPermissions,
    /// At least 1.
    pub max_workers: i64,
    /// Non-negative when set.
    pub budget_usd: Option<f64>,
    pub delivery_mode: Option<DeliveryMode>,
    pub integration_branch: Option<String>,
}

/// The trimmed factory name, refused when empty.
pub fn clean_factory_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(FactoryError::Invalid("factory name is empty".into()));
    }
    Ok(name.to_string())
}

/// Refuse a worker limit below 1.
pub fn check_max_workers(max_workers: i64) -> Result<()> {
    if max_workers < 1 {
        return Err(FactoryError::Invalid(format!(
            "max_workers must be at least 1, got {max_workers}"
        )));
    }
    Ok(())
}

/// Refuse a budget that is negative or not a finite number.
pub fn check_budget(budget_usd: Option<f64>) -> Result<()> {
    if let Some(b) = budget_usd
        && !(b.is_finite() && b >= 0.0)
    {
        return Err(FactoryError::Invalid(format!(
            "budget_usd must be a non-negative number, got {b}"
        )));
    }
    Ok(())
}

/// Validate a custom `integration_branch` name against git ref-format rules
/// and ensure it does not match the repository's base branch.
pub fn clean_integration_branch(branch: &str, base_branch: Option<&str>) -> Result<String> {
    if branch.is_empty() || branch.trim().is_empty() {
        return Err(FactoryError::Invalid(
            "integration_branch cannot be empty".into(),
        ));
    }
    if branch
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\x7f')
    {
        return Err(FactoryError::Invalid(format!(
            "integration_branch {branch:?} cannot contain whitespace or control characters"
        )));
    }
    if branch == "@"
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.starts_with('.')
        || branch.ends_with('.')
        || branch.starts_with('-')
        || branch.ends_with(".lock")
        || branch.contains("..")
        || branch.contains("//")
        || branch.contains("@{")
        || branch
            .chars()
            .any(|c| matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
        || branch
            .split('/')
            .any(|seg| seg.is_empty() || seg.starts_with('.') || seg.ends_with(".lock"))
    {
        return Err(FactoryError::Invalid(format!(
            "integration_branch {branch:?} is not a valid git branch name"
        )));
    }
    if let Some(base) = base_branch.map(str::trim).filter(|b| !b.is_empty())
        && branch == base
    {
        return Err(FactoryError::Invalid(format!(
            "integration_branch {branch:?} cannot equal the repository base branch {base:?}"
        )));
    }
    Ok(branch.to_string())
}

/// Validate `delivery_mode` and optional custom `integration_branch` together.
///
/// - In `PerTaskPr` mode, a blank/absent `integration_branch` is ignored (`Ok(None)`);
///   a non-blank value is refused.
/// - In `IntegrationBranch` mode, `None` means "auto-derive" (`Ok(None)`);
///   `Some(b)` is validated with [`clean_integration_branch`] (including refusing
///   empty or whitespace-only values).
pub fn check_delivery_options(
    delivery_mode: DeliveryMode,
    integration_branch: Option<&str>,
    base_branch: Option<&str>,
) -> Result<Option<String>> {
    match (delivery_mode, integration_branch) {
        (DeliveryMode::PerTaskPr, None) => Ok(None),
        (DeliveryMode::PerTaskPr, Some(b)) if b.trim().is_empty() => Ok(None),
        (DeliveryMode::PerTaskPr, Some(_)) => Err(FactoryError::Invalid(
            "integration_branch can only be set when delivery_mode is integration_branch".into(),
        )),
        (DeliveryMode::IntegrationBranch, None) => Ok(None),
        (DeliveryMode::IntegrationBranch, Some(b)) => {
            Ok(Some(clean_integration_branch(b, base_branch)?))
        }
    }
}

/// Refuse a recipe `validate_recipe` reports any issue for, listing them.
pub fn check_recipe(recipe: &Recipe) -> Result<()> {
    let issues = super::recipe::validate_recipe(recipe);
    if issues.is_empty() {
        return Ok(());
    }
    let list = issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ");
    Err(FactoryError::Invalid(format!("recipe is invalid: {list}")))
}

/// Create an `active` factory. Writes a `note` event
/// (`data.event = "factory_created"`).
pub fn create_factory(db: &Database, new: NewFactory) -> Result<Factory> {
    let factory = new_factory_row(new.clone())?;
    let ws = new.lead_workspace_id;
    map_create_outcome(db.create_factory_checked(&factory)?, ws, new.repository_id)
}

/// The validated `active` row for `new`, with a fresh id. The DB stamps
/// the times.
pub(crate) fn new_factory_row(new: NewFactory) -> Result<Factory> {
    let name = clean_factory_name(&new.name)?;
    let name = name.as_str();
    check_max_workers(new.max_workers)?;
    check_budget(new.budget_usd)?;
    let delivery_mode = new.delivery_mode.unwrap_or_default();
    let integration_branch =
        check_delivery_options(delivery_mode, new.integration_branch.as_deref(), None)?;
    Ok(Factory {
        id: uuid::Uuid::new_v4().to_string(),
        repository_id: new.repository_id.clone(),
        lead_workspace_id: new.lead_workspace_id.clone(),
        lead_session_id: new.lead_session_id,
        name: name.to_string(),
        goal: new.goal,
        recipe: new.recipe,
        permissions: new.permissions,
        max_workers: new.max_workers,
        budget_usd: new.budget_usd,
        status: FactoryStatus::Active,
        next_decision_seq: 1,
        created_at: String::new(),
        updated_at: String::new(),
        delivery_mode,
        integration_branch,
        pr_number: None,
        pr_url: None,
    })
}

/// Map a refused creation onto the error a caller sees.
pub(crate) fn map_create_outcome(
    outcome: CreateFactoryOutcome,
    ws: String,
    repository_id: String,
) -> Result<Factory> {
    match outcome {
        CreateFactoryOutcome::Created(f) => Ok(*f),
        CreateFactoryOutcome::WorkspaceMissing => {
            Err(FactoryError::WorkspaceMissing { workspace_id: ws })
        }
        CreateFactoryOutcome::WrongRepository {
            workspace_repository_id,
        } => Err(FactoryError::WorkspaceWrongRepository {
            workspace_id: ws,
            expected_repository_id: repository_id,
            actual_repository_id: workspace_repository_id,
        }),
        CreateFactoryOutcome::AlreadyLead { factory_id } => Err(FactoryError::WorkspaceIsLead {
            workspace_id: ws,
            factory_id,
        }),
        CreateFactoryOutcome::AlreadyWorker {
            factory_id,
            task_id,
        } => Err(FactoryError::WorkspaceIsWorker {
            workspace_id: ws,
            factory_id,
            task_id,
        }),
        CreateFactoryOutcome::StarterWithoutAccess => Err(FactoryError::StarterWithoutAccess),
    }
}

/// The statuses a factory may move to `to` from.
pub(crate) fn factory_status_sources(to: FactoryStatus) -> &'static [FactoryStatus] {
    use FactoryStatus::*;
    match to {
        Paused => &[Active],
        Active => &[Paused],
        Completed => &[Active, Paused],
        Archived => &[Active, Paused, Completed],
    }
}

fn set_factory_status(db: &Database, factory_id: &str, to: FactoryStatus) -> Result<Factory> {
    let from = factory_status_sources(to);
    // Ending a factory with live runs would orphan them.
    let refuse_if_active_runs = matches!(to, FactoryStatus::Completed | FactoryStatus::Archived);
    let outcome = db.set_factory_status_checked(factory_id, from, to, refuse_if_active_runs)?;
    map_status_outcome(outcome, factory_id, to)
}

pub(super) fn map_status_outcome(
    outcome: FactoryStatusOutcome,
    factory_id: &str,
    to: FactoryStatus,
) -> Result<Factory> {
    match outcome {
        FactoryStatusOutcome::Changed(f) => Ok(f),
        FactoryStatusOutcome::Unchanged(f) => Err(FactoryError::IllegalFactoryStatus {
            factory_id: factory_id.to_string(),
            from: f.status,
            to,
        }),
        FactoryStatusOutcome::ActiveRuns(count) => Err(FactoryError::FactoryHasActiveRuns {
            factory_id: factory_id.to_string(),
            count,
        }),
        FactoryStatusOutcome::NotFound => Err(FactoryError::not_found("factory", factory_id)),
        FactoryStatusOutcome::StarterWithoutAccess => Err(FactoryError::StarterWithoutAccess),
    }
}

/// `active` -> `paused`. Running runs continue; no new run may be planned
/// or started.
pub fn pause_factory(db: &Database, factory_id: &str) -> Result<Factory> {
    set_factory_status(db, factory_id, FactoryStatus::Paused)
}

/// `paused` -> `active` by the person at this machine
/// ([`resume_factory_by`]).
pub fn resume_factory(db: &Database, factory_id: &str) -> Result<Factory> {
    resume_factory_by(db, factory_id, &ResumedBy::Starter(Starter::Local))
}

/// `paused` -> `active` on behalf of `by`, who becomes the factory's
/// starter unless it is an agent. Refused when the person it would run for
/// no longer has the whole machine ([`super::starter`]).
pub fn resume_factory_by(db: &Database, factory_id: &str, by: &ResumedBy) -> Result<Factory> {
    let outcome = db.resume_factory_by(factory_id, by)?;
    map_status_outcome(outcome, factory_id, FactoryStatus::Active)
}

/// `active | paused` -> `completed`. Refused while any run is unsettled,
/// including the lead's, so callers outside the crate use
/// [`super::lead::complete_factory_with_lead`]. Kept for tests of the
/// status machine.
#[cfg(test)]
pub(crate) fn complete_factory(db: &Database, factory_id: &str) -> Result<Factory> {
    set_factory_status(db, factory_id, FactoryStatus::Completed)
}

/// `active | paused | completed` -> `archived`. Final. Refused while any run
/// is unsettled, including the lead's, so callers outside the crate use
/// [`super::lead::archive_factory_with_lead`]. Kept for tests of the
/// status machine.
#[cfg(test)]
pub(crate) fn archive_factory(db: &Database, factory_id: &str) -> Result<Factory> {
    set_factory_status(db, factory_id, FactoryStatus::Archived)
}

/// `Some(None)` for an explicit JSON `null`, `Some(Some(v))` for a value;
/// with `#[serde(default)]`, a missing field stays `None`.
fn double_option<'de, D, T>(de: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

/// A partial edit of a factory's owner settings. `None` leaves a field
/// unchanged; `budget_usd: Some(None)` (JSON `null`) clears the budget.
/// Status, lead and decision numbering have their own calls.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FactorySettingsPatch {
    pub name: Option<String>,
    pub goal: Option<String>,
    pub max_workers: Option<i64>,
    #[serde(
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget_usd: Option<Option<f64>>,
    pub permissions: Option<FactoryPermissions>,
    pub recipe: Option<Recipe>,
}

impl FactorySettingsPatch {
    /// The names of the fields this patch sets, in declaration order.
    pub fn field_names(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.name.is_some() {
            out.push("name");
        }
        if self.goal.is_some() {
            out.push("goal");
        }
        if self.max_workers.is_some() {
            out.push("max_workers");
        }
        if self.budget_usd.is_some() {
            out.push("budget_usd");
        }
        if self.permissions.is_some() {
            out.push("permissions");
        }
        if self.recipe.is_some() {
            out.push("recipe");
        }
        out
    }
}

/// Apply a [`FactorySettingsPatch`], validated like [`create_factory`] (and
/// a changed recipe with `validate_recipe`). Writes only the patched
/// columns and a `note` event (`data.event = "factory_settings_changed"`,
/// `data.fields` = the field names, never their values) in one
/// transaction, so a concurrent status change or decision is never lost.
/// Refused on an archived factory. An empty patch changes nothing and
/// writes no event.
pub fn update_factory_settings(
    db: &Database,
    factory_id: &str,
    mut patch: FactorySettingsPatch,
) -> Result<Factory> {
    if let Some(name) = &patch.name {
        patch.name = Some(clean_factory_name(name)?);
    }
    if let Some(n) = patch.max_workers {
        check_max_workers(n)?;
    }
    if let Some(b) = patch.budget_usd {
        check_budget(b)?;
    }
    if let Some(recipe) = &patch.recipe {
        check_recipe(recipe)?;
    }
    let budget_action = (
        super::runs::BUDGET_REACHED,
        super::owner_review::BUDGET_RAISED_REASON,
    );
    match db.update_factory_settings_checked(factory_id, &patch, budget_action)? {
        SettingsOutcome::Updated(f) => Ok(*f),
        SettingsOutcome::Archived => Err(FactoryError::Invalid(format!(
            "factory {factory_id} is archived"
        ))),
        SettingsOutcome::NotFound => Err(FactoryError::not_found("factory", factory_id)),
    }
}

// ----- tasks -----

/// A new backlog card.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewTask {
    pub factory_id: String,
    pub title: String,
    pub spec: String,
    pub acceptance: Vec<String>,
    pub out_of_scope: String,
    pub risk: Option<TaskRisk>,
    /// Ids of tasks of the same factory.
    pub depends_on: Vec<String>,
    /// Repo-relative paths; stored normalized.
    pub hot_files: Vec<String>,
    /// Only in a factory's initial plan: positions of other tasks in the
    /// same `tasks` array (earlier or later), resolved to ids as the
    /// factory is written. Refused anywhere else, where the ids exist.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on_index: Vec<usize>,
    /// Optional explicit implement role id for deterministic scheduling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implement_role: Option<String>,
    /// Optional explicit review role id for deterministic scheduling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_role: Option<String>,
}

/// A partial edit of a task's definition. `None` leaves a field unchanged.
/// Stage, links, workspace and blocked state have their own calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub spec: Option<String>,
    pub acceptance: Option<Vec<String>>,
    pub out_of_scope: Option<String>,
    pub risk: Option<TaskRisk>,
    pub depends_on: Option<Vec<String>>,
    pub hot_files: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub implement_role: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub review_role: Option<Option<String>>,
}

pub(crate) fn clean_optional_role(
    recipe: &Recipe,
    role_id: Option<&str>,
    kind: crate::model::RoleKind,
) -> Result<Option<String>> {
    let Some(trimmed) = role_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if !recipe
        .roles
        .iter()
        .any(|r| r.id == trimmed && r.kind == kind)
    {
        return Err(FactoryError::UnknownRole {
            role_id: trimmed.to_string(),
            role_kind: kind,
        });
    }
    Ok(Some(trimmed.to_string()))
}

pub(crate) fn clean_title(title: &str) -> Result<String> {
    let t = title.trim();
    if t.is_empty() {
        return Err(FactoryError::Invalid("task title is empty".into()));
    }
    Ok(t.to_string())
}

pub(crate) fn clean_hot_files(paths: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for p in paths {
        let n = normalize_repo_path(p)?;
        if !out.contains(&n) {
            out.push(n);
        }
    }
    Ok(out)
}

/// Check `deps` for task `task_id` against the factory's other tasks: no
/// self-reference, no duplicates, every id a task of the factory, and no
/// cycle through the others' current dependencies.
fn check_dependencies(task_id: &str, deps: &[String], others: &[FactoryTask]) -> Result<()> {
    let graph: HashMap<&str, &[String]> = others
        .iter()
        .map(|t| (t.id.as_str(), t.depends_on.as_slice()))
        .collect();
    let mut seen = HashSet::new();
    for dep in deps {
        if dep == task_id {
            return Err(FactoryError::Invalid(format!(
                "task {task_id} cannot depend on itself"
            )));
        }
        if !seen.insert(dep.as_str()) {
            return Err(FactoryError::Invalid(format!(
                "dependency {dep} is listed twice"
            )));
        }
        if !graph.contains_key(dep.as_str()) {
            return Err(FactoryError::Invalid(format!(
                "dependency {dep} is not a task of this factory"
            )));
        }
    }
    // Walk everything reachable from the new deps; reaching `task_id` is a cycle.
    let mut stack: Vec<&str> = deps.iter().map(String::as_str).collect();
    let mut visited = HashSet::new();
    while let Some(id) = stack.pop() {
        if id == task_id {
            return Err(FactoryError::Invalid(format!(
                "dependencies of task {task_id} would form a cycle"
            )));
        }
        if visited.insert(id) {
            stack.extend(
                graph
                    .get(id)
                    .into_iter()
                    .flat_map(|d| d.iter().map(String::as_str)),
            );
        }
    }
    Ok(())
}

/// Check what [`create_task`] checks without a factory: a non-empty title
/// and hot files inside the repository. Dependencies need the factory's
/// tasks and are checked by `create_task`.
pub fn validate_new_task(new: &NewTask) -> Result<()> {
    clean_title(&new.title)?;
    clean_hot_files(&new.hot_files)?;
    Ok(())
}

/// Create a task in `backlog`, ordered after every existing task. Refused
/// on a completed or archived factory.
pub fn create_task(db: &Database, new: NewTask) -> Result<FactoryTask> {
    Ok(db.insert_factory_task(&new_task_row(db, new)?)?)
}

/// [`create_task`] for a task the owner adds (the app or the CLI, never the
/// lead's own `task_create`): in the same transaction it writes a note
/// tagged [`OWNER_TASK_ADDED`] on the task, which the lead's next wake
/// lists (D42). The caller schedules the wake.
/// The remote caller `by` who added it is recorded with the note.
pub fn create_task_by_owner(
    db: &Database,
    new: NewTask,
    by: Option<&DecidedBy>,
) -> Result<FactoryTask> {
    let row = new_task_row(db, new)?;
    let body = format!("{} added task: {}", decided_by::who(by), row.title);
    Ok(db.insert_factory_task_noted(
        &row,
        &body,
        &decided_by::with_author(serde_json::json!({ "event": OWNER_TASK_ADDED }), by),
    )?)
}

/// The validated row [`create_task`] stores.
fn new_task_row(db: &Database, new: NewTask) -> Result<FactoryTask> {
    let factory = get_factory(db, &new.factory_id)?;
    // A completed factory cannot be resumed, so a task added to it could
    // never run.
    if matches!(
        factory.status,
        FactoryStatus::Archived | FactoryStatus::Completed
    ) {
        return Err(FactoryError::Invalid(format!(
            "factory \"{}\" is {}; it takes no new tasks",
            factory.name, factory.status
        )));
    }
    if !new.depends_on_index.is_empty() {
        return Err(FactoryError::Invalid(
            "depends_on_index is only for a new factory's initial tasks; use depends_on with task ids"
                .into(),
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let others = db.list_factory_tasks(&factory.id)?;
    check_dependencies(&id, &new.depends_on, &others)?;
    let implement_role = clean_optional_role(
        &factory.recipe,
        new.implement_role.as_deref(),
        crate::model::RoleKind::Implement,
    )?;
    let review_role = clean_optional_role(
        &factory.recipe,
        new.review_role.as_deref(),
        crate::model::RoleKind::Review,
    )?;
    let task = FactoryTask {
        id,
        factory_id: factory.id.clone(),
        title: clean_title(&new.title)?,
        spec: new.spec,
        acceptance: new.acceptance,
        out_of_scope: new.out_of_scope,
        stage: TaskStage::Backlog,
        blocked_reason: None,
        risk: new.risk.unwrap_or(TaskRisk::Routine),
        depends_on: new.depends_on,
        hot_files: clean_hot_files(&new.hot_files)?,
        workspace_id: None,
        issue_number: None,
        issue_url: None,
        pr_number: None,
        pr_url: None,
        implement_role,
        review_role,
        sort_order: db.next_factory_task_sort_order(&factory.id)?,
        created_at: String::new(),
        updated_at: String::new(),
    };
    Ok(task)
}

/// Apply a [`TaskPatch`]. Dependencies are validated (and cycles refused)
/// inside the same transaction as the write.
pub fn update_task(db: &Database, task_id: &str, patch: TaskPatch) -> Result<FactoryTask> {
    let title = patch.title.as_deref().map(clean_title).transpose()?;
    let hot_files = patch
        .hot_files
        .as_deref()
        .map(clean_hot_files)
        .transpose()?;
    let implement_role = if let Some(role) = &patch.implement_role {
        let current = get_task(db, task_id)?;
        let factory = get_factory(db, &current.factory_id)?;
        Some(clean_optional_role(
            &factory.recipe,
            role.as_deref(),
            crate::model::RoleKind::Implement,
        )?)
    } else {
        None
    };
    let review_role = if let Some(role) = &patch.review_role {
        let current = get_task(db, task_id)?;
        let factory = get_factory(db, &current.factory_id)?;
        Some(clean_optional_role(
            &factory.recipe,
            role.as_deref(),
            crate::model::RoleKind::Review,
        )?)
    } else {
        None
    };
    db.edit_factory_task_definition(task_id, |task, others| -> Result<()> {
        if let Some(deps) = &patch.depends_on {
            check_dependencies(&task.id, deps, others)?;
            task.depends_on = deps.clone();
        }
        if let Some(t) = title {
            task.title = t;
        }
        if let Some(s) = patch.spec {
            task.spec = s;
        }
        if let Some(a) = patch.acceptance {
            task.acceptance = a;
        }
        if let Some(o) = patch.out_of_scope {
            task.out_of_scope = o;
        }
        if let Some(r) = patch.risk {
            task.risk = r;
        }
        if let Some(h) = hot_files {
            task.hot_files = h;
        }
        if let Some(ir) = implement_role {
            task.implement_role = ir;
        }
        if let Some(rr) = review_role {
            task.review_role = rr;
        }
        Ok(())
    })?
    .ok_or_else(|| FactoryError::not_found("task", task_id))
}

/// Whether the board allows moving a card from `from` to `to`:
/// `backlog -> in_flight -> in_review -> awaiting_approval -> done`, a fix
/// round `in_review -> in_flight`, changes requested
/// `awaiting_approval -> in_flight`, and unclaim from any other stage to
/// `backlog`. Staying put is not a move.
pub fn is_legal_stage_move(from: TaskStage, to: TaskStage) -> bool {
    use TaskStage::*;
    matches!(
        (from, to),
        (Backlog, InFlight)
            | (InFlight, InReview)
            | (InReview, AwaitingApproval)
            | (AwaitingApproval, Done)
            | (InReview, InFlight)
            | (AwaitingApproval, InFlight)
    ) || (to == Backlog && from != Backlog)
}

/// Move a task to `to`, writing a `stage_changed` event with `from`/`to`
/// (and `reason` as its body) in the same transaction. Leaving `backlog`
/// requires every dependency to be `done`. Moving to `done` or `backlog`
/// is refused while a run on the task is unsettled. If another writer moved
/// the task since it was read, nothing is written and `StageConflict` names
/// the stage it is in now.
pub fn move_task(
    db: &Database,
    task_id: &str,
    to: TaskStage,
    reason: Option<&str>,
) -> Result<FactoryTask> {
    move_task_inner(db, task_id, to, reason, None)
}

/// [`move_task`] as an agent makes it (the lead's `task_update` tool): a
/// move to `done` also needs the owner's approval of the task's current
/// round (D32, D38), read inside the same transaction as the stage change,
/// so an approval the owner withdrew a moment ago never finishes the task.
/// Refused with `ApprovalRequired`, writing nothing. Under
/// `auto_approve_tasks`, a round nobody asked the owner about needs a passed
/// review of the task's current work instead (`ReviewRequired`): `head` is
/// the task branch's commit now, `None` when it could not be read. A move to
/// `in_flight` is refused with `review_round_cap` while the task's review
/// loop waits on the owner. Other moves are [`move_task`]. The owner's
/// own surfaces (app, CLI) call [`move_task`].
pub fn move_task_for_agent(
    db: &Database,
    task_id: &str,
    to: TaskStage,
    reason: Option<&str>,
    head: Option<&str>,
) -> Result<FactoryTask> {
    if to == TaskStage::InFlight {
        // Back to work while the review loop waits on the owner would be
        // a fix the loop never allowed: refused until they answer.
        let task = get_task(db, task_id)?;
        if let Some(factory) = db.get_factory(&task.factory_id)? {
            super::review_rounds::ensure_no_owner_wait(db, &factory.recipe, &task)?;
        }
    }
    let finish = (to == TaskStage::Done).then_some(AgentFinish { head });
    move_task_inner(db, task_id, to, reason, finish)
}

fn move_task_inner(
    db: &Database,
    task_id: &str,
    to: TaskStage,
    reason: Option<&str>,
    finish: Option<AgentFinish<'_>>,
) -> Result<FactoryTask> {
    let task = get_task(db, task_id)?;
    let from = task.stage;
    if !is_legal_stage_move(from, to) {
        return Err(FactoryError::IllegalStageMove {
            task_id: task_id.to_string(),
            from,
            to,
        });
    }
    let require_deps = from == TaskStage::Backlog;
    let refuse_if_active_run = matches!(to, TaskStage::Done | TaskStage::Backlog);
    match db.set_task_stage_checked(
        task_id,
        from,
        to,
        require_deps,
        refuse_if_active_run,
        finish,
        reason,
    )? {
        StageMoveOutcome::Moved(task) => Ok(task),
        StageMoveOutcome::StageChanged(now) => Err(FactoryError::StageConflict {
            task_id: task_id.to_string(),
            expected: from,
            actual: now.stage,
        }),
        StageMoveOutcome::DependenciesUnmet(unmet) => Err(FactoryError::DependenciesUnmet {
            task_id: task_id.to_string(),
            unmet,
        }),
        StageMoveOutcome::ActiveRun(run_id) => Err(FactoryError::TaskHasActiveRun {
            task_id: task_id.to_string(),
            run_id,
        }),
        StageMoveOutcome::ApprovalRequired(approval) => Err(FactoryError::ApprovalRequired {
            task_id: task_id.to_string(),
            approval,
        }),
        StageMoveOutcome::ReviewRequired(gap) => Err(FactoryError::ReviewRequired {
            task_id: task_id.to_string(),
            gap,
        }),
        StageMoveOutcome::NotFound => Err(FactoryError::not_found("task", task_id)),
    }
}

/// Flag a task as blocked. The reason must not be empty.
pub fn set_blocked(db: &Database, task_id: &str, reason: &str) -> Result<FactoryTask> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(FactoryError::Invalid("blocked reason is empty".into()));
    }
    db.set_factory_task_blocked(task_id, Some(reason))?
        .ok_or_else(|| FactoryError::not_found("task", task_id))
}

pub fn clear_blocked(db: &Database, task_id: &str) -> Result<FactoryTask> {
    db.set_factory_task_blocked(task_id, None)?
        .ok_or_else(|| FactoryError::not_found("task", task_id))
}

/// Set the backlog order: `ordered[i]` gets `sort_order = i`, all or none.
/// Every id must be a `backlog` task of `factory_id`, listed once. Tasks
/// left out keep their order.
pub fn reorder_backlog(db: &Database, factory_id: &str, ordered: &[String]) -> Result<()> {
    let mut seen = HashSet::new();
    if let Some(dup) = ordered.iter().find(|id| !seen.insert(id.as_str())) {
        return Err(FactoryError::Invalid(format!("task {dup} is listed twice")));
    }
    if db.reorder_factory_tasks(factory_id, ordered)? {
        Ok(())
    } else {
        Err(FactoryError::Invalid(format!(
            "every id must be a backlog task of factory {factory_id}"
        )))
    }
}

/// Link (or with `None`, unlink) the task's issue.
pub fn link_issue(
    db: &Database,
    task_id: &str,
    number: Option<i64>,
    url: Option<&str>,
) -> Result<FactoryTask> {
    db.set_factory_task_issue(task_id, number, url)?
        .ok_or_else(|| FactoryError::not_found("task", task_id))
}

/// Link (or with `None`, unlink) the task's pull request.
pub fn link_pr(
    db: &Database,
    task_id: &str,
    number: Option<i64>,
    url: Option<&str>,
) -> Result<FactoryTask> {
    db.set_factory_task_pr(task_id, number, url)?
        .ok_or_else(|| FactoryError::not_found("task", task_id))
}

/// Link (or with both `None`, unlink) the factory's pull request.
/// Validates `url` via `is_acceptable_pr_url`, extracts `pr_number` from `url`
/// when `number` is omitted, and records a `factory_pr_linked` journal note.
pub fn link_factory_pr(
    db: &Database,
    factory_id: &str,
    number: Option<i64>,
    url: Option<&str>,
) -> Result<Factory> {
    let url = url.map(str::trim).filter(|u| !u.is_empty());
    if let Some(u) = url
        && !super::orchestration::is_acceptable_pr_url(u)
    {
        return Err(FactoryError::Invalid(
            "pr_url must be an https:// URL of at most 2048 characters with no whitespace".into(),
        ));
    }
    if let Some(n) = number
        && n < 1
    {
        return Err(FactoryError::Invalid(format!(
            "pr_number must be positive, got {n}"
        )));
    }
    let resolved_number = number.or_else(|| url.and_then(super::orchestration::pr_number_from_url));
    db.update_factory_pr(factory_id, resolved_number, url)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))
}

/// Map a refused attach onto the error a caller sees.
pub(crate) fn workspace_error(
    problem: WorkspaceProblem,
    task_id: &str,
    workspace_id: &str,
) -> FactoryError {
    let ws = workspace_id.to_string();
    match problem {
        WorkspaceProblem::Missing => FactoryError::WorkspaceMissing { workspace_id: ws },
        WorkspaceProblem::WrongRepository {
            factory_repository_id,
            actual,
        } => FactoryError::WorkspaceWrongRepository {
            workspace_id: ws,
            expected_repository_id: factory_repository_id,
            actual_repository_id: actual,
        },
        WorkspaceProblem::IsLead { factory_id } => FactoryError::WorkspaceIsLead {
            workspace_id: ws,
            factory_id,
        },
        WorkspaceProblem::IsWorker {
            factory_id,
            task_id,
        } => FactoryError::WorkspaceIsWorker {
            workspace_id: ws,
            factory_id,
            task_id,
        },
        WorkspaceProblem::TaskHas { workspace_id } => FactoryError::TaskHasWorkspace {
            task_id: task_id.to_string(),
            workspace_id,
        },
    }
}

/// Attach a worker workspace to a task. The workspace must exist in the
/// factory's repository, be no factory's lead and no other task's worker;
/// the task must have no workspace or already this one. Checked and written
/// in one transaction.
pub fn attach_workspace(db: &Database, task_id: &str, workspace_id: &str) -> Result<FactoryTask> {
    match db.attach_factory_task_workspace(task_id, workspace_id)? {
        AttachOutcome::Attached(task) => Ok(*task),
        AttachOutcome::Refused(problem) => Err(workspace_error(problem, task_id, workspace_id)),
        AttachOutcome::NotFound => Err(FactoryError::not_found("task", task_id)),
    }
}

/// Clear a task's workspace link.
pub fn detach_workspace(db: &Database, task_id: &str) -> Result<FactoryTask> {
    db.detach_factory_task_workspace(task_id)?
        .ok_or_else(|| FactoryError::not_found("task", task_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::runs::{RunOutcome, settle_run};
    use crate::factory::test_support::*;
    use crate::model::{FactoryEventKind, MembershipRole, RoleKind};

    fn events_of(
        db: &Database,
        factory_id: &str,
        kind: FactoryEventKind,
    ) -> Vec<serde_json::Value> {
        db.list_factory_events(factory_id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.data.unwrap_or_default())
            .collect()
    }

    // ----- factories -----

    #[test]
    fn create_factory_stores_an_active_factory_and_a_created_event() {
        let (db, f) = db_with_factory();
        assert_eq!(f.status, FactoryStatus::Active);
        assert_eq!(f.lead_workspace_id, "lead");
        assert_eq!(f.next_decision_seq, 1);
        assert_eq!(db.get_factory(&f.id).unwrap().unwrap(), f);
        assert_eq!(
            events_of(&db, &f.id, FactoryEventKind::Note),
            vec![serde_json::json!({"event": "factory_created"})]
        );
    }

    #[test]
    fn create_factory_refuses_a_lead_workspace_that_is_missing_foreign_or_taken() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        attach_workspace(&db, &t.id, "w1").unwrap();
        let try_lead = |ws: &str| create_factory(&db, new_factory(ws)).unwrap_err();

        assert!(matches!(
            try_lead("nope"),
            FactoryError::WorkspaceMissing { .. }
        ));
        assert!(matches!(
            try_lead("other"),
            FactoryError::WorkspaceWrongRepository { actual_repository_id, .. }
                if actual_repository_id == "r2"
        ));
        assert!(matches!(
            try_lead("lead"),
            FactoryError::WorkspaceIsLead { factory_id, .. } if factory_id == f.id
        ));
        assert!(matches!(
            try_lead("w1"),
            FactoryError::WorkspaceIsWorker { task_id, .. } if task_id == t.id
        ));
        assert_eq!(db.list_factories().unwrap().len(), 1);
        // A free workspace of the repository works.
        create_factory(&db, new_factory("w2")).unwrap();
    }

    #[test]
    fn create_factory_validates_name_limits_and_budget() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        for bad in [
            NewFactory {
                name: "  ".into(),
                ..new_factory("lead")
            },
            NewFactory {
                max_workers: 0,
                ..new_factory("lead")
            },
            NewFactory {
                budget_usd: Some(-1.0),
                ..new_factory("lead")
            },
            NewFactory {
                budget_usd: Some(f64::NAN),
                ..new_factory("lead")
            },
        ] {
            assert!(matches!(
                create_factory(&db, bad),
                Err(FactoryError::Invalid(_))
            ));
        }
        assert!(db.list_factories().unwrap().is_empty());
    }

    #[test]
    fn factory_lifecycle_allows_only_its_moves_and_records_each() {
        let (db, f) = db_with_factory();
        let illegal = |r: Result<Factory>, from: FactoryStatus| {
            assert!(
                matches!(r, Err(FactoryError::IllegalFactoryStatus { from: got, .. }) if got == from)
            )
        };
        illegal(resume_factory(&db, &f.id), FactoryStatus::Active);
        assert_eq!(
            pause_factory(&db, &f.id).unwrap().status,
            FactoryStatus::Paused
        );
        illegal(pause_factory(&db, &f.id), FactoryStatus::Paused);
        assert_eq!(
            resume_factory(&db, &f.id).unwrap().status,
            FactoryStatus::Active
        );
        assert_eq!(
            complete_factory(&db, &f.id).unwrap().status,
            FactoryStatus::Completed
        );
        illegal(resume_factory(&db, &f.id), FactoryStatus::Completed);
        illegal(pause_factory(&db, &f.id), FactoryStatus::Completed);
        assert_eq!(
            archive_factory(&db, &f.id).unwrap().status,
            FactoryStatus::Archived
        );
        for r in [
            pause_factory(&db, &f.id),
            resume_factory(&db, &f.id),
            complete_factory(&db, &f.id),
            archive_factory(&db, &f.id),
        ] {
            illegal(r, FactoryStatus::Archived);
        }
        assert!(matches!(
            pause_factory(&db, "nope"),
            Err(FactoryError::NotFound {
                what: "factory",
                ..
            })
        ));
        let moves: Vec<_> = events_of(&db, &f.id, FactoryEventKind::Note)
            .into_iter()
            .skip(1)
            .map(|d| {
                format!(
                    "{}>{}",
                    d["from"].as_str().unwrap(),
                    d["to"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            moves,
            [
                "active>paused",
                "paused>active",
                "active>completed",
                "completed>archived"
            ]
        );
        // Pausing touches only status: the recipe and limits survive.
        let stored = db.get_factory(&f.id).unwrap().unwrap();
        assert_eq!((stored.max_workers, stored.name), (f.max_workers, f.name));
    }

    // ----- stage machine -----

    #[test]
    fn exactly_the_board_moves_are_legal() {
        use TaskStage::*;
        let legal: Vec<(TaskStage, TaskStage)> = TaskStage::ALL
            .iter()
            .flat_map(|&a| TaskStage::ALL.iter().map(move |&b| (a, b)))
            .filter(|&(a, b)| is_legal_stage_move(a, b))
            .collect();
        assert_eq!(
            legal,
            vec![
                (Backlog, InFlight),
                (InFlight, Backlog),
                (InFlight, InReview),
                (InReview, Backlog),
                (InReview, InFlight),
                (InReview, AwaitingApproval),
                (AwaitingApproval, Backlog),
                (AwaitingApproval, InFlight),
                (AwaitingApproval, Done),
                (Done, Backlog),
            ]
        );
    }

    #[test]
    fn every_legal_move_writes_a_stage_changed_event_with_from_and_to() {
        use TaskStage::*;
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let path = [
            InFlight,
            InReview,
            InFlight,
            InReview,
            AwaitingApproval,
            InFlight,
            InReview,
            AwaitingApproval,
            Done,
            Backlog,
            InFlight,
            Backlog,
            InFlight,
            InReview,
            Backlog,
            InFlight,
            InReview,
            AwaitingApproval,
            Backlog,
        ];
        let mut from = Backlog;
        let mut want = Vec::new();
        for to in path {
            let moved = move_task(&db, &t.id, to, Some("why")).unwrap();
            assert_eq!(moved.stage, to);
            want.push(serde_json::json!({"from": from.as_str(), "to": to.as_str()}));
            from = to;
        }
        assert_eq!(events_of(&db, &f.id, FactoryEventKind::StageChanged), want);
        let event = db
            .list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == FactoryEventKind::StageChanged)
            .unwrap();
        assert_eq!(
            (event.task_id.as_deref(), event.body.as_str()),
            (Some(t.id.as_str()), "why")
        );
    }

    #[test]
    fn an_illegal_move_is_a_typed_error_and_writes_nothing() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let before = db.list_factory_events(&f.id).unwrap().len();
        for to in [TaskStage::Done, TaskStage::InReview, TaskStage::Backlog] {
            assert!(matches!(
                move_task(&db, &t.id, to, None),
                Err(FactoryError::IllegalStageMove { from: TaskStage::Backlog, to: got, .. }) if got == to
            ));
        }
        assert_eq!(
            db.get_factory_task(&t.id).unwrap().unwrap().stage,
            TaskStage::Backlog
        );
        assert_eq!(db.list_factory_events(&f.id).unwrap().len(), before);
    }

    #[test]
    fn a_task_cannot_leave_backlog_until_every_dependency_is_done() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        let c = add_task_with(&db, &f, "c", &[&a.id, &b.id], &[]);
        for stage in [
            TaskStage::InFlight,
            TaskStage::InReview,
            TaskStage::AwaitingApproval,
        ] {
            move_task(&db, &a.id, stage, None).unwrap();
        }
        let err = move_task(&db, &c.id, TaskStage::InFlight, None).unwrap_err();
        assert!(
            matches!(&err, FactoryError::DependenciesUnmet { unmet, .. } if *unmet == vec![a.id.clone(), b.id.clone()]),
            "{err:?}"
        );
        move_task(&db, &a.id, TaskStage::Done, None).unwrap();
        for stage in [
            TaskStage::InFlight,
            TaskStage::InReview,
            TaskStage::AwaitingApproval,
            TaskStage::Done,
        ] {
            move_task(&db, &b.id, stage, None).unwrap();
        }
        // A dependency deleted out from under the task counts as unmet.
        let d = add_task(&db, &f, "d");
        update_task(
            &db,
            &c.id,
            TaskPatch {
                depends_on: Some(vec![a.id.clone(), b.id.clone(), d.id.clone()]),
                ..Default::default()
            },
        )
        .unwrap();
        db.conn()
            .execute("DELETE FROM factory_tasks WHERE id = ?1", [&d.id])
            .unwrap();
        assert!(matches!(
            move_task(&db, &c.id, TaskStage::InFlight, None),
            Err(FactoryError::DependenciesUnmet { unmet, .. }) if unmet == vec![d.id.clone()]
        ));
        update_task(
            &db,
            &c.id,
            TaskPatch {
                depends_on: Some(vec![a.id.clone(), b.id.clone()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            move_task(&db, &c.id, TaskStage::InFlight, None)
                .unwrap()
                .stage,
            TaskStage::InFlight
        );
        // Moving back to backlog never checks dependencies.
        move_task(&db, &a.id, TaskStage::Backlog, None).unwrap();
        move_task(&db, &c.id, TaskStage::Backlog, None).unwrap();
    }

    #[test]
    fn a_stale_from_stage_is_refused_and_writes_nothing() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        move_task(&db, &t.id, TaskStage::InFlight, None).unwrap();
        let before = db.list_factory_events(&f.id).unwrap().len();
        // An actor that read the task while it was still in backlog.
        let out = db
            .set_task_stage_checked(
                &t.id,
                TaskStage::Backlog,
                TaskStage::InFlight,
                true,
                false,
                None,
                None,
            )
            .unwrap();
        assert!(
            matches!(out, StageMoveOutcome::StageChanged(now) if now.stage == TaskStage::InFlight)
        );
        assert_eq!(db.list_factory_events(&f.id).unwrap().len(), before);
    }

    #[test]
    fn concurrent_stage_move_and_link_update_both_survive() {
        let (_dir, path, f) = file_db_with_factory();
        type Write = fn(&Database, &str);
        let writers: [Write; 5] = [
            |db, id| {
                move_task(db, id, TaskStage::InFlight, None).unwrap();
            },
            |db, id| {
                link_pr(db, id, Some(7), Some("https://example.test/pull/7")).unwrap();
            },
            |db, id| {
                link_issue(db, id, Some(3), Some("https://example.test/issues/3")).unwrap();
            },
            |db, id| {
                set_blocked(db, id, "waiting on CI").unwrap();
            },
            |db, id| {
                let patch = TaskPatch {
                    spec: Some("new spec".into()),
                    ..Default::default()
                };
                update_task(db, id, patch).unwrap();
            },
        ];
        for round in 0..30 {
            let t = add_task(&open(&path), &f, &format!("t{round}"));
            // Every actor holds the task as read before any writes, then all
            // write from separate connections at the same moment.
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(writers.len()));
            let handles: Vec<_> = writers
                .iter()
                .map(|write| {
                    let (path, id, barrier, write) =
                        (path.clone(), t.id.clone(), barrier.clone(), *write);
                    std::thread::spawn(move || {
                        let db = open(&path);
                        let _stale = db.get_factory_task(&id).unwrap();
                        barrier.wait();
                        write(&db, &id);
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            let stored = open(&path).get_factory_task(&t.id).unwrap().unwrap();
            assert_eq!(stored.stage, TaskStage::InFlight, "round {round}");
            assert_eq!(stored.pr_number, Some(7), "round {round}");
            assert_eq!(stored.issue_number, Some(3), "round {round}");
            assert_eq!(stored.blocked_reason.as_deref(), Some("waiting on CI"));
            assert_eq!(stored.spec, "new spec");
        }
    }

    #[test]
    fn a_link_written_while_another_connection_moves_the_stage_keeps_both() {
        let (_dir, path, f) = file_db_with_factory();
        let a = open(&path);
        let t = add_task(&a, &f, "t");
        // A holds the write lock with an uncommitted stage move.
        a.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        a.conn()
            .execute(
                "UPDATE factory_tasks SET stage = 'in_flight' WHERE id = ?1",
                [&t.id],
            )
            .unwrap();
        // B links the PR; it reads the task now, then waits for the lock.
        let linker = {
            let (path, id) = (path.clone(), t.id.clone());
            std::thread::spawn(move || {
                link_pr(&open(&path), &id, Some(9), Some("u")).unwrap();
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        a.conn().execute_batch("COMMIT").unwrap();
        linker.join().unwrap();
        let stored = a.get_factory_task(&t.id).unwrap().unwrap();
        assert_eq!(
            (stored.stage, stored.pr_number),
            (TaskStage::InFlight, Some(9))
        );
    }

    #[test]
    fn done_and_backlog_wait_for_the_tasks_runs_to_settle() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let before = db.list_factory_events(&f.id).unwrap().len();
        assert!(matches!(
            move_task(&db, &t.id, TaskStage::Backlog, None),
            Err(FactoryError::TaskHasActiveRun { run_id, .. }) if run_id == run.id
        ));
        // Moves that keep work going are allowed.
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
        assert!(matches!(
            move_task(&db, &t.id, TaskStage::Done, None),
            Err(FactoryError::TaskHasActiveRun { .. })
        ));
        assert_eq!(db.list_factory_events(&f.id).unwrap().len(), before + 2);
        settle_run(&db, &run.id, RunOutcome::Stopped { reason: None }).unwrap();
        assert_eq!(
            move_task(&db, &t.id, TaskStage::Done, None).unwrap().stage,
            TaskStage::Done
        );
    }

    #[test]
    fn complete_and_archive_wait_for_every_run_to_settle() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        plan_ok(&db, &f, None, RoleKind::Lead);
        for r in [complete_factory(&db, &f.id), archive_factory(&db, &f.id)] {
            assert!(
                matches!(r, Err(FactoryError::FactoryHasActiveRuns { count: 2, .. })),
                "{r:?}"
            );
        }
        // Pausing is still allowed.
        pause_factory(&db, &f.id).unwrap();
        settle_run(&db, &run.id, RunOutcome::TimedOut).unwrap();
        assert!(matches!(
            complete_factory(&db, &f.id),
            Err(FactoryError::FactoryHasActiveRuns { count: 1, .. })
        ));
        let lead = db
            .list_factory_runs(&f.id)
            .unwrap()
            .into_iter()
            .find(|r| r.role_kind == RoleKind::Lead)
            .unwrap();
        settle_run(&db, &lead.id, RunOutcome::Completed { report: None }).unwrap();
        assert_eq!(
            complete_factory(&db, &f.id).unwrap().status,
            FactoryStatus::Completed
        );
    }

    // ----- task fields -----

    #[test]
    fn create_task_appends_to_the_backlog_with_normalized_hot_files() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task_with(
            &db,
            &f,
            " b ",
            &[&a.id],
            &["./src/x.rs", "src\\x.rs", "src/y.rs"],
        );
        assert_eq!(
            (a.stage, a.sort_order, a.risk),
            (TaskStage::Backlog, 0, TaskRisk::Routine)
        );
        assert_eq!((b.title.as_str(), b.sort_order), ("b", 1));
        assert_eq!(b.hot_files, ["src/x.rs", "src/y.rs"]);
        let bad = |new: NewTask| create_task(&db, new).unwrap_err();
        let base = || NewTask {
            factory_id: f.id.clone(),
            title: "x".into(),
            ..Default::default()
        };
        assert!(matches!(
            bad(NewTask {
                title: " ".into(),
                ..base()
            }),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(NewTask {
                depends_on: vec!["nope".into()],
                ..base()
            }),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(NewTask {
                hot_files: vec!["../x".into()],
                ..base()
            }),
            FactoryError::Invalid(_)
        ));
        assert!(matches!(
            bad(NewTask {
                factory_id: "nope".into(),
                ..base()
            }),
            FactoryError::NotFound { .. }
        ));
        complete_factory(&db, &f.id).unwrap();
        assert!(matches!(
            bad(base()),
            FactoryError::Invalid(m) if m.contains("completed")
        ));
        archive_factory(&db, &f.id).unwrap();
        assert!(matches!(bad(base()), FactoryError::Invalid(_)));
        assert_eq!(db.list_factory_tasks(&f.id).unwrap().len(), 2);
    }

    #[test]
    fn update_task_writes_only_the_given_fields_and_refuses_bad_dependencies() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task_with(&db, &f, "b", &[&a.id], &[]);
        link_pr(&db, &a.id, Some(1), Some("u")).unwrap();
        move_task(&db, &a.id, TaskStage::InFlight, None).unwrap();
        let updated = update_task(
            &db,
            &a.id,
            TaskPatch {
                title: Some("A".into()),
                acceptance: Some(vec!["x".into()]),
                risk: Some(TaskRisk::Risky),
                hot_files: Some(vec!["./src/a.rs".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.title, "A");
        assert_eq!(updated.acceptance, ["x"]);
        assert_eq!(updated.risk, TaskRisk::Risky);
        assert_eq!(updated.hot_files, ["src/a.rs"]);
        // Untouched by the patch.
        assert_eq!(updated.stage, TaskStage::InFlight);
        assert_eq!(updated.pr_number, Some(1));
        assert_eq!(updated.spec, "");

        let deps = |task: &str, deps: Vec<String>| {
            update_task(
                &db,
                task,
                TaskPatch {
                    depends_on: Some(deps),
                    ..Default::default()
                },
            )
        };
        for bad in [
            deps(&a.id, vec![a.id.clone()]),
            deps(&a.id, vec![b.id.clone()]), // b already depends on a
            deps(&b.id, vec![a.id.clone(), a.id.clone()]),
            deps(&b.id, vec!["nope".into()]),
        ] {
            assert!(matches!(bad, Err(FactoryError::Invalid(_))), "{bad:?}");
        }
        // A longer cycle: c -> b -> a, then a -> c.
        let c = add_task_with(&db, &f, "c", &[&b.id], &[]);
        assert!(matches!(
            deps(&a.id, vec![c.id.clone()]),
            Err(FactoryError::Invalid(_))
        ));
        assert!(
            db.get_factory_task(&a.id)
                .unwrap()
                .unwrap()
                .depends_on
                .is_empty()
        );
        assert!(matches!(
            update_task(&db, "nope", TaskPatch::default()),
            Err(FactoryError::NotFound { .. })
        ));
    }

    #[test]
    fn blocked_flag_sets_and_clears() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        assert!(matches!(
            set_blocked(&db, &t.id, "  "),
            Err(FactoryError::Invalid(_))
        ));
        assert_eq!(
            set_blocked(&db, &t.id, " CI red ")
                .unwrap()
                .blocked_reason
                .as_deref(),
            Some("CI red")
        );
        assert_eq!(clear_blocked(&db, &t.id).unwrap().blocked_reason, None);
        assert!(matches!(
            clear_blocked(&db, "nope"),
            Err(FactoryError::NotFound { .. })
        ));
    }

    #[test]
    fn reorder_is_all_or_none_within_the_factory() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        let c = add_task(&db, &f, "c");
        let other = create_factory(&db, new_factory("w3")).unwrap();
        let x = add_task(&db, &other, "x");
        let order = |db: &Database| -> Vec<String> {
            db.list_factory_tasks(&f.id)
                .unwrap()
                .into_iter()
                .map(|t| t.title)
                .collect()
        };
        reorder_backlog(&db, &f.id, &[c.id.clone(), a.id.clone(), b.id.clone()]).unwrap();
        assert_eq!(order(&db), ["c", "a", "b"]);
        assert!(matches!(
            reorder_backlog(&db, &f.id, &[a.id.clone(), x.id.clone()]),
            Err(FactoryError::Invalid(_))
        ));
        assert!(matches!(
            reorder_backlog(&db, &f.id, &[a.id.clone(), a.id.clone()]),
            Err(FactoryError::Invalid(_))
        ));
        // Only backlog cards are ordered by the owner.
        move_task(&db, &b.id, TaskStage::InFlight, None).unwrap();
        assert!(matches!(
            reorder_backlog(&db, &f.id, &[a.id.clone(), b.id.clone()]),
            Err(FactoryError::Invalid(_))
        ));
        assert_eq!(order(&db), ["c", "a", "b"]);
    }

    #[test]
    fn links_set_and_clear_independently() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        link_issue(&db, &t.id, Some(3), Some("i")).unwrap();
        let t2 = link_pr(&db, &t.id, Some(4), Some("p")).unwrap();
        assert_eq!(
            (t2.issue_number, t2.issue_url.as_deref()),
            (Some(3), Some("i"))
        );
        assert_eq!((t2.pr_number, t2.pr_url.as_deref()), (Some(4), Some("p")));
        let t3 = link_issue(&db, &t.id, None, None).unwrap();
        assert_eq!((t3.issue_number, t3.issue_url), (None, None));
        assert_eq!(t3.pr_number, Some(4));
        assert!(matches!(
            link_pr(&db, "nope", None, None),
            Err(FactoryError::NotFound { .. })
        ));
    }

    #[test]
    fn attach_workspace_enforces_one_worker_workspace_per_task_in_the_repository() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        assert_eq!(
            attach_workspace(&db, &a.id, "w1")
                .unwrap()
                .workspace_id
                .as_deref(),
            Some("w1")
        );
        // Idempotent for the same workspace.
        attach_workspace(&db, &a.id, "w1").unwrap();
        assert!(matches!(
            attach_workspace(&db, &a.id, "w2"),
            Err(FactoryError::TaskHasWorkspace { workspace_id, .. }) if workspace_id == "w1"
        ));
        assert!(matches!(
            attach_workspace(&db, &b.id, "w1"),
            Err(FactoryError::WorkspaceIsWorker { task_id, .. }) if task_id == a.id
        ));
        assert!(matches!(
            attach_workspace(&db, &b.id, "lead"),
            Err(FactoryError::WorkspaceIsLead { .. })
        ));
        assert!(matches!(
            attach_workspace(&db, &b.id, "other"),
            Err(FactoryError::WorkspaceWrongRepository { .. })
        ));
        assert!(matches!(
            attach_workspace(&db, &b.id, "nope"),
            Err(FactoryError::WorkspaceMissing { .. })
        ));
        assert!(matches!(
            attach_workspace(&db, "nope", "w2"),
            Err(FactoryError::NotFound { .. })
        ));
        assert_eq!(
            db.get_factory_task(&b.id).unwrap().unwrap().workspace_id,
            None
        );
        let m = db.factory_membership_for_workspace("w1").unwrap().unwrap();
        assert_eq!(
            (m.role, m.task_id),
            (MembershipRole::Worker, Some(a.id.clone()))
        );
        assert_eq!(detach_workspace(&db, &a.id).unwrap().workspace_id, None);
        attach_workspace(&db, &b.id, "w1").unwrap();
    }

    #[test]
    fn new_task_and_patch_deserialize_from_partial_json() {
        let new: NewTask =
            serde_json::from_str(r#"{"factory_id":"f","title":"t","risk":"risky"}"#).unwrap();
        assert_eq!(
            new,
            NewTask {
                factory_id: "f".into(),
                title: "t".into(),
                risk: Some(TaskRisk::Risky),
                ..Default::default()
            }
        );
        let patch: TaskPatch = serde_json::from_str(r#"{"spec":"s"}"#).unwrap();
        assert_eq!(
            patch,
            TaskPatch {
                spec: Some("s".into()),
                ..Default::default()
            }
        );
        assert_eq!(serde_json::to_value(&patch).unwrap()["spec"], "s");
    }

    // ----- settings -----

    fn valid_recipe() -> Recipe {
        crate::factory::recipe::default_recipe()
    }

    #[test]
    fn settings_patch_tells_a_cleared_budget_from_an_untouched_one() {
        let parse = |json: &str| serde_json::from_str::<FactorySettingsPatch>(json).unwrap();
        assert_eq!(parse("{}").budget_usd, None);
        assert_eq!(parse(r#"{"budget_usd":null}"#).budget_usd, Some(None));
        assert_eq!(parse(r#"{"budget_usd":2.5}"#).budget_usd, Some(Some(2.5)));
        assert_eq!(
            parse(r#"{"max_workers":4}"#).field_names(),
            vec!["max_workers"]
        );
    }

    #[test]
    fn update_settings_writes_only_the_patched_fields_and_names_them() {
        let (db, original) = db_with_factory();
        let f = update_factory_settings(
            &db,
            &original.id,
            FactorySettingsPatch {
                budget_usd: Some(Some(10.0)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(f.budget_usd, Some(10.0));
        assert_eq!(
            Factory {
                budget_usd: original.budget_usd,
                updated_at: original.updated_at.clone(),
                ..f.clone()
            },
            original
        );

        let recipe = valid_recipe();
        let perms = FactoryPermissions {
            open_prs: true,
            ..Default::default()
        };
        let updated = update_factory_settings(
            &db,
            &f.id,
            FactorySettingsPatch {
                name: Some("  Renamed ".into()),
                max_workers: Some(5),
                permissions: Some(perms.clone()),
                recipe: Some(recipe.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Renamed");
        assert_eq!(updated.max_workers, 5);
        assert_eq!(updated.permissions, perms);
        assert_eq!(updated.recipe, recipe);
        // Untouched fields keep their values.
        assert_eq!(updated.goal, original.goal);
        assert_eq!(updated.budget_usd, Some(10.0));
        assert_eq!(updated.status, f.status);
        assert_eq!(db.get_factory(&f.id).unwrap().unwrap(), updated);

        // An explicit null clears the budget.
        let cleared = update_factory_settings(
            &db,
            &f.id,
            FactorySettingsPatch {
                budget_usd: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cleared.budget_usd, None);

        let notes = events_of(&db, &f.id, FactoryEventKind::Note);
        let changed: Vec<_> = notes
            .iter()
            .filter(|d| d["event"] == "factory_settings_changed")
            .collect();
        assert_eq!(changed.len(), 3);
        assert_eq!(
            changed[1]["fields"],
            serde_json::json!(["name", "max_workers", "permissions", "recipe"])
        );
        // Field names only, never values.
        assert!(!changed[1].to_string().contains("Renamed"));

        // An empty patch writes nothing.
        let before = db.list_factory_events(&f.id).unwrap().len();
        update_factory_settings(&db, &f.id, FactorySettingsPatch::default()).unwrap();
        assert_eq!(db.list_factory_events(&f.id).unwrap().len(), before);
    }

    #[test]
    fn update_settings_validates_like_create_and_refuses_an_archived_factory() {
        let (db, f) = db_with_factory();
        let before = db.list_factory_events(&f.id).unwrap().len();
        let bad_recipe = Recipe::default(); // no lead role
        for bad in [
            FactorySettingsPatch {
                name: Some(" ".into()),
                ..Default::default()
            },
            FactorySettingsPatch {
                max_workers: Some(0),
                ..Default::default()
            },
            FactorySettingsPatch {
                budget_usd: Some(Some(-1.0)),
                ..Default::default()
            },
            FactorySettingsPatch {
                recipe: Some(bad_recipe),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                update_factory_settings(&db, &f.id, bad),
                Err(FactoryError::Invalid(_))
            ));
        }
        assert_eq!(db.get_factory(&f.id).unwrap().unwrap(), f);
        assert_eq!(db.list_factory_events(&f.id).unwrap().len(), before);

        archive_factory(&db, &f.id).unwrap();
        let patch = FactorySettingsPatch {
            max_workers: Some(4),
            ..Default::default()
        };
        assert!(matches!(
            update_factory_settings(&db, &f.id, patch.clone()),
            Err(FactoryError::Invalid(m)) if m.contains("archived")
        ));
        assert!(matches!(
            update_factory_settings(&db, "missing", patch),
            Err(FactoryError::NotFound { .. })
        ));
    }

    /// Connection A holds the write lock with an uncommitted write; B's
    /// call reads and writes only after A commits, so neither write is
    /// lost. Run in both directions: a pause racing a settings edit, and a
    /// settings edit racing a resume.
    #[test]
    fn a_settings_edit_and_a_concurrent_status_change_both_survive() {
        let (_dir, path, f) = file_db_with_factory();
        let a = open(&path);

        // 1. A pauses (uncommitted); B edits settings.
        a.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        a.conn()
            .execute(
                "UPDATE factories SET status = 'paused' WHERE id = ?1",
                [&f.id],
            )
            .unwrap();
        let editor = {
            let (path, id) = (path.clone(), f.id.clone());
            std::thread::spawn(move || {
                update_factory_settings(
                    &open(&path),
                    &id,
                    FactorySettingsPatch {
                        max_workers: Some(7),
                        ..Default::default()
                    },
                )
                .unwrap();
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        a.conn().execute_batch("COMMIT").unwrap();
        editor.join().unwrap();
        let stored = a.get_factory(&f.id).unwrap().unwrap();
        assert_eq!(
            (stored.status, stored.max_workers),
            (FactoryStatus::Paused, 7)
        );

        // 2. A edits the goal (uncommitted); B resumes through the service.
        a.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        a.conn()
            .execute(
                "UPDATE factories SET goal = 'new goal' WHERE id = ?1",
                [&f.id],
            )
            .unwrap();
        let resumer = {
            let (path, id) = (path.clone(), f.id.clone());
            std::thread::spawn(move || {
                resume_factory(&open(&path), &id).unwrap();
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        a.conn().execute_batch("COMMIT").unwrap();
        resumer.join().unwrap();
        let stored = a.get_factory(&f.id).unwrap().unwrap();
        assert_eq!(
            (stored.status, stored.goal.as_str(), stored.max_workers),
            (FactoryStatus::Active, "new goal", 7)
        );
    }

    #[test]
    fn link_factory_pr_validates_url_extracts_number_and_surfaces_in_read_models() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let f = create_factory(
            &db,
            NewFactory {
                delivery_mode: Some(DeliveryMode::IntegrationBranch),
                integration_branch: Some("feat/release".into()),
                ..new_factory("lead")
            },
        )
        .unwrap();
        assert_eq!(f.delivery_mode, DeliveryMode::IntegrationBranch);
        assert_eq!(f.integration_branch.as_deref(), Some("feat/release"));
        assert_eq!((f.pr_number, f.pr_url.as_deref()), (None, None));

        // Invalid URLs and non-positive PR numbers are rejected.
        for bad_url in [
            "http://github.com/org/repo/pull/1",
            "https://github.com/org/repo/pull/1 with spaces",
            "not-a-url",
        ] {
            assert!(matches!(
                link_factory_pr(&db, &f.id, None, Some(bad_url)),
                Err(FactoryError::Invalid(_))
            ));
        }
        assert!(matches!(
            link_factory_pr(&db, &f.id, Some(0), None),
            Err(FactoryError::Invalid(_))
        ));
        assert!(matches!(
            link_factory_pr(&db, "missing", Some(1), None),
            Err(FactoryError::NotFound { .. })
        ));

        // Valid URL auto-extracts pr_number and records a journal note.
        let linked = link_factory_pr(
            &db,
            &f.id,
            None,
            Some("https://github.com/org/repo/pull/42"),
        )
        .unwrap();
        assert_eq!(linked.pr_number, Some(42));
        assert_eq!(
            linked.pr_url.as_deref(),
            Some("https://github.com/org/repo/pull/42")
        );
        let notes = events_of(&db, &f.id, FactoryEventKind::Note);
        assert!(
            notes.iter().any(|d| {
                d["event"] == "factory_pr_linked"
                    && d["pr_number"] == 42
                    && d["pr_url"] == "https://github.com/org/repo/pull/42"
            }),
            "{notes:?}"
        );

        // Status snapshot, overview, and portfolio row all surface the fields.
        let snap = crate::factory::status::factory_status(&db, &f.id).unwrap();
        assert_eq!(snap.delivery_mode, DeliveryMode::IntegrationBranch);
        assert_eq!(snap.integration_branch.as_deref(), Some("feat/release"));
        assert_eq!(snap.pr_number, Some(42));
        assert_eq!(
            snap.pr_url.as_deref(),
            Some("https://github.com/org/repo/pull/42")
        );

        let now = chrono::Utc::now();
        let overview = crate::factory::overview::factory_overview(&db, &f.id, now, now).unwrap();
        assert_eq!(overview.delivery_mode, DeliveryMode::IntegrationBranch);
        assert_eq!(overview.integration_branch.as_deref(), Some("feat/release"));
        assert_eq!(overview.pr_number, Some(42));
        assert_eq!(
            overview.pr_url.as_deref(),
            Some("https://github.com/org/repo/pull/42")
        );

        let rows = crate::factory::insights::factories_overview(&db, now).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].delivery_mode, DeliveryMode::IntegrationBranch);
        assert_eq!(rows[0].integration_branch.as_deref(), Some("feat/release"));
        assert_eq!(rows[0].pr_number, Some(42));
        assert_eq!(
            rows[0].pr_url.as_deref(),
            Some("https://github.com/org/repo/pull/42")
        );
    }
}
