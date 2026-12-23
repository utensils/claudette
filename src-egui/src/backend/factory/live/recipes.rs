//! The recipe reads the factory views and the IPC call that are not plain
//! `claudette::factory` calls: the prompt preview (what an agent in a role
//! would be sent, for a sample task) and the review-loop describe.

use std::path::Path;

use serde::Serialize;

use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::command_prompts;
use claudette::factory::recipe::{
    self, PromptVars, RecipeError, describe_standing_permissions_for,
};
use claudette::factory::review_loop::{self, DescribeCatalog, DescribeResult};
use claudette::model::Recipe;
use claudette::slash_commands::{self, SlashCommand};

use super::manage::{CmdResult, CommandError, codes};

fn not_found(what: &'static str, id: &str) -> CommandError {
    FactoryError::NotFound {
        what,
        id: id.to_string(),
    }
    .into()
}

/// What an agent in a role would be sent, for a sample task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptPreview {
    pub text: String,
    /// `{{names}}` in the prompt that are not variables; left as written.
    pub unknown_vars: Vec<String>,
}

/// The skills and commands an agent in `repository_id` could use, the same
/// discovery the spawn path runs against the repository. Without a
/// repository only user-level and plugin entries are known.
fn skills_for(db: &Database, repository_id: Option<&str>) -> CmdResult<Vec<SlashCommand>> {
    let Some(id) = repository_id else {
        return Ok(slash_commands::discover_slash_commands(None));
    };
    let repo = db
        .get_repository(id)
        .map_err(FactoryError::from)?
        .ok_or_else(|| not_found("repository", id))?;
    Ok(slash_commands::discover_slash_commands(Some(Path::new(
        &repo.path,
    ))))
}

/// Sample variables for a preview. The factory's name and standing
/// permissions come from the factory when one is given.
fn sample_vars(factory_name: Option<&str>, permissions: Option<String>) -> PromptVars {
    PromptVars {
        task_title: "Add a retry to the export job".into(),
        task_spec: "The nightly export fails when the storage service times out. Retry the \
                    upload up to three times with a short backoff."
            .into(),
        acceptance: vec![
            "A timed-out upload is retried".into(),
            "A test covers the retry".into(),
        ],
        out_of_scope: "Changing the export format".into(),
        worktree_path: "/path/to/worktree".into(),
        branch: "factory/add-a-retry".into(),
        base_branch: "main".into(),
        hot_files: vec!["src/export.rs".into()],
        factory_name: factory_name.unwrap_or("Sample factory").into(),
        standing_permissions: permissions.unwrap_or_default(),
        ..PromptVars::default()
    }
}

fn prompt_error(e: RecipeError) -> CommandError {
    match e {
        RecipeError::Settings(msg) => CommandError::new(codes::CONFIG_INVALID, msg),
        RecipeError::UnknownRole(_) => CommandError::new("invalid", e.to_string()),
        other => CommandError::new(codes::PROMPT_INVALID, other.to_string()),
    }
}

fn render_preview(
    db: &Database,
    recipe: &Recipe,
    role_id: &str,
    merge: bool,
    skills: &dyn recipe::SkillLookup,
    factory_id: Option<&str>,
) -> CmdResult<PromptPreview> {
    let factory = match factory_id {
        Some(id) => Some(
            db.get_factory(id)
                .map_err(FactoryError::from)?
                .ok_or_else(|| not_found("factory", id))?,
        ),
        None => None,
    };
    let role = recipe::resolve_role(recipe, role_id).map_err(prompt_error)?;
    let effective_kind = if merge {
        claudette::model::RoleKind::MergeReview
    } else {
        role.kind
    };
    let mut vars = sample_vars(
        factory.as_ref().map(|f| f.name.as_str()),
        factory.as_ref().map(|f| {
            describe_standing_permissions_for(
                &f.permissions,
                f.delivery_mode,
                effective_kind,
                f.integration_branch.as_deref(),
                Some("main"),
            )
        }),
    );
    if let Some(f) = &factory {
        vars.delivery_mode = f.delivery_mode;
        vars.integration_branch = f.integration_branch.clone();
        if f.delivery_mode == claudette::model::DeliveryMode::IntegrationBranch {
            vars.target_branch = Some("main".into());
            if let Some(branch) = &f.integration_branch
                && effective_kind != claudette::model::RoleKind::Lead
            {
                vars.base_branch = branch.clone();
            }
        }
    }
    let rendered = if merge {
        let samples = [
            "{\"summary\": \"Sample report from the first reviewer\"}".to_string(),
            "{\"summary\": \"Sample report from the second reviewer\"}".to_string(),
        ];
        recipe::render_merge_prompt(&role, &vars, &samples, skills)
    } else {
        recipe::render_prompt(&role, &vars, skills)
    }
    .map_err(prompt_error)?;
    Ok(PromptPreview {
        text: rendered.text,
        unknown_vars: rendered.unknown_vars,
    })
}

// ----- review loops -----

/// Whether `agent` resolves to a harness without slash commands, read
/// from the app's backend settings.
fn lacks_commands(db: &Database) -> impl Fn(&claudette::model::RecipeAgent) -> bool + '_ {
    move |agent| super::egui_host::lacks_slash_commands_in(db, agent)
}

/// Read a sentence describing a review loop and normalize it, checking a
/// reviewer's command or skill against what `repository_id` offers (the
/// same discovery as the prompt check). Nothing is saved; the editor shows
/// the result and the owner saves it.
pub(crate) fn describe_review_loop_in(
    db: &Database,
    text: &str,
    catalog: Option<DescribeCatalog>,
    repository_id: Option<&str>,
) -> CmdResult<DescribeResult> {
    let skills = skills_for(db, repository_id)?;
    let mut result =
        review_loop::describe_and_normalize(text, &catalog.unwrap_or_default(), &skills);
    // The described reviewers as they would run: a command one whose agent
    // cannot run slash commands is a warning (the patch still applies).
    if let Some(patch) = &result.patch {
        let mut recipe = recipe::default_recipe();
        review_loop::apply_patch(&mut recipe, patch);
        result
            .described
            .issues
            .extend(command_prompts::check_command_prompts_native(
                &recipe,
                &lacks_commands(db),
            ));
    }
    Ok(result)
}

/// Validate the recipe the owner is editing. Templates are portable, so
/// only project editors check whether a referenced skill actually exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptQuery {
    pub recipe: Recipe,
    pub repository_id: Option<String>,
    pub factory_id: Option<String>,
    pub preview: Option<(String, bool)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptReport {
    pub problems: Vec<claudette::factory::templates::PromptProblem>,
    pub warnings: Vec<String>,
    pub names: Vec<String>,
    pub preview: Option<Result<PromptPreview, String>>,
}

impl PromptQuery {
    pub(crate) fn run(&self, db: &Database) -> CmdResult<PromptReport> {
        let mut report = PromptReport::default();
        let skills = skills_for(db, self.repository_id.as_deref())?;
        if self.repository_id.is_some() {
            report.problems = claudette::factory::templates::check_prompts(&self.recipe, &skills);
        }
        report.warnings =
            command_prompts::check_command_prompts_native(&self.recipe, &lacks_commands(db))
                .iter()
                .map(ToString::to_string)
                .collect();
        report.names = skills.iter().map(|s| s.name.clone()).collect();
        report.names.sort_unstable();
        report.names.dedup();
        if let Some((role, merge)) = &self.preview {
            report.preview = Some(
                render_preview(
                    db,
                    &self.recipe,
                    role,
                    *merge,
                    &skills,
                    self.factory_id.as_deref(),
                )
                .map_err(|e| e.message),
            );
        }
        Ok(report)
    }
}
