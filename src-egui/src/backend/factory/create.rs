//! The setup sheet's data and its pre-checks.
//!
//! Covers `get_recipe_for_new_factory` and the plan half of
//! `create_factory`, using the core calls. Creating (a draft, or a started factory whose lead
//! gets its brief) runs through the live orchestrator
//! (`live::manage::create_factory_with`).

use claudette::db::Database;
use claudette::factory::recipe::{
    self, RecipeTemplate, load_recipe_templates, recipe_for_new_factory, validate_recipe,
};
use claudette::factory::state::{
    NewTask, check_budget, check_delivery_options, check_max_workers, clean_factory_name,
    validate_new_task,
};
use claudette::factory::{setup, templates};
use claudette::model::{DeliveryMode, FactoryPermissions, Recipe, RoleKind};

use crate::i18n::word;

/// `DEFAULT_MAX_WORKERS` in `manage.rs`.
pub const DEFAULT_MAX_WORKERS: i64 = 3;

/// Where the setup sheet's recipe came from (`RecipeSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipeSource {
    Repo,
    Template,
    Default,
}

impl RecipeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Repo => word!("factory", "create.recipe_source_repo"),
            Self::Template => word!("factory", "create.recipe_source_template"),
            Self::Default => word!("factory", "create.recipe_source_default"),
        }
    }
}

/// `RecipeForNewFactory` plus the template lists the sheet offers.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupDefaults {
    pub base_branch: Option<String>,
    pub samples: std::sync::Arc<[claudette::factory::estimate::TaskSample]>,
    pub repo_id: String,
    pub recipe: Recipe,
    pub source: RecipeSource,
    pub max_workers: i64,
    pub delivery_mode: DeliveryMode,
    pub templates: Vec<RecipeTemplate>,
    pub builtin: Vec<RecipeTemplate>,
}

pub fn setup_defaults(db: &Database, repo_id: &str) -> Result<SetupDefaults, String> {
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("repository {repo_id} not found"))?;
    let config = claudette::config::load_config(std::path::Path::new(&repo.path))?;
    let templates = load_recipe_templates(db).map_err(|e| e.to_string())?;
    let factory_config = config.as_ref().and_then(|c| c.factory.as_ref());
    let source = if factory_config.is_some_and(|f| f.recipe.is_some()) {
        RecipeSource::Repo
    } else if !templates.is_empty() {
        RecipeSource::Template
    } else {
        RecipeSource::Default
    };
    // An unavailable cost history must not prevent creating a draft.
    let samples = claudette::factory::estimate::repository_samples(db, repo_id)
        .unwrap_or_default()
        .into();
    Ok(SetupDefaults {
        base_branch: repo.base_branch,
        samples,
        repo_id: repo_id.to_string(),
        recipe: recipe_for_new_factory(config.as_ref(), &templates),
        source,
        max_workers: factory_config
            .and_then(|f| f.max_workers)
            .unwrap_or(DEFAULT_MAX_WORKERS),
        delivery_mode: factory_config
            .and_then(|f| f.delivery_mode)
            .unwrap_or_default(),
        templates,
        builtin: templates::builtin_templates(),
    })
}

/// What the setup sheet submits (`CreateFactoryInput` with `start: false`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateInput {
    pub repo_id: String,
    pub name: String,
    pub goal: String,
    pub recipe: Recipe,
    pub max_workers: i64,
    pub budget_usd: Option<f64>,
    pub permissions: FactoryPermissions,
    pub delivery_mode: DeliveryMode,
    pub integration_branch: Option<String>,
    /// Initial backlog, in order; dependencies by position only.
    pub tasks: Vec<NewTask>,
    pub proposal_id: Option<String>,
    pub source_chat_session_id: Option<String>,
    /// `false` is "Save as draft": created paused, nothing sent until the
    /// first resume. `true` starts it: the lead gets its brief.
    pub start: bool,
}

impl CreateInput {
    /// The live orchestrator's `create_factory` input.
    pub fn into_live(self) -> super::live::manage::CreateFactoryInput {
        super::live::manage::CreateFactoryInput {
            repository_id: self.repo_id,
            name: self.name,
            goal: self.goal,
            recipe: Some(self.recipe),
            max_workers: Some(self.max_workers),
            budget_usd: self.budget_usd,
            permissions: Some(self.permissions),
            tasks: self.tasks,
            source_chat_session_id: self.source_chat_session_id,
            proposal_id: self.proposal_id,
            start: Some(self.start),
            delivery_mode: Some(self.delivery_mode),
            integration_branch: self.integration_branch,
        }
    }
}

/// What [`plan`] resolved, before anything is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub name: String,
    pub lead_role_id: String,
    pub lead_agent: claudette::model::RecipeAgent,
    pub custom_branch: Option<String>,
}

/// `plan_create`: every check that refuses a creation before the lead
/// workspace exists. Pure apart from reads.
pub fn plan(db: &Database, input: &CreateInput) -> Result<Plan, String> {
    let repo = db
        .get_repository(&input.repo_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Pick a project.".to_string())?;
    if repo.required_inputs.as_ref().is_some_and(|f| !f.is_empty()) {
        return Err(
            "this repository declares required workspace inputs; factories cannot fill them in yet"
                .into(),
        );
    }
    let issues: Vec<_> = validate_recipe(&input.recipe)
        .into_iter()
        .filter(|i| !i.is_warning())
        .collect();
    if !issues.is_empty() {
        let list = issues
            .iter()
            .map(crate::views::factory::model::recipe_issue_text)
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!("Fix the recipe first. {list}"));
    }
    let name = clean_factory_name(&input.name).map_err(|_| "Give the factory a name.")?;
    check_max_workers(input.max_workers)
        .map_err(|_| "The worker limit must be a whole number of 1 or more.")?;
    check_budget(input.budget_usd).map_err(|_| "The budget must be a number above 0.")?;
    let custom_branch = check_delivery_options(
        input.delivery_mode,
        input.integration_branch.as_deref(),
        repo.base_branch.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    for t in &input.tasks {
        validate_new_task(t).map_err(|e| e.to_string())?;
        if !t.depends_on.is_empty() {
            return Err(format!(
                "initial task {:?} has dependencies; add them after creation",
                t.title
            ));
        }
    }
    setup::check_dependency_indexes(&input.tasks).map_err(|e| e.to_string())?;
    if let Some(cs) = &input.source_chat_session_id {
        setup::check_source_chat(db, cs, &input.repo_id).map_err(|e| e.to_string())?;
    }
    let lead = input
        .recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Lead)
        .ok_or("recipe has no lead role")?;
    let resolved = recipe::resolve_role(&input.recipe, &lead.id).map_err(|e| e.to_string())?;
    Ok(Plan {
        name,
        lead_role_id: resolved.id.clone(),
        lead_agent: resolved.agents.first().cloned().unwrap_or_default(),
        custom_branch,
    })
}
