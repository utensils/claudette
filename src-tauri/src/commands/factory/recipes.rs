//! Recipe editor commands: the built-in default, the app's recipe templates,
//! a prompt preview and the skill/command check the editor shows beside a
//! prompt field.
//!
//! Each command is a thin wrapper over `claudette::factory::recipe`: it
//! reads the repository and the discovered skills, calls core and maps the
//! result onto [`CommandError`] (`{code, message}`, the same codes as
//! [`manage`](super::manage)). Policy stays in core; saving a recipe on a
//! factory is `update_factory_settings`.

use std::path::Path;

use serde::Serialize;
use tauri::State;

use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::briefs::BUILTIN_BRIEF_NAMES;
use claudette::factory::command_prompts;
use claudette::factory::lua_settings;
use claudette::factory::recipe::{
    self, PromptVars, RecipeError, RecipeIssue, RecipeTemplate, describe_standing_permissions_for,
};
use claudette::factory::review_loop::{self, DescribeCatalog, DescribeResult};
use claudette::factory::templates::{self, PromptProblem, TemplateError};
use claudette::model::Recipe;
use claudette::slash_commands::{self, SlashCommand};

use super::manage::{CmdResult, CommandError, codes, recipe_issues_error};
use crate::state::AppState;

fn open_db(path: &Path) -> CmdResult<Database> {
    Database::open(path).map_err(|e| FactoryError::from(e).into())
}

fn not_found(what: &'static str, id: &str) -> CommandError {
    FactoryError::NotFound {
        what,
        id: id.to_string(),
    }
    .into()
}

fn settings_error(e: RecipeError) -> CommandError {
    CommandError::new(codes::CONFIG_INVALID, e.to_string())
}

// ----- default recipe and built-in briefs -----

/// The recipe the app ships: what "Reset to default" applies.
pub(crate) fn default_recipe_inner() -> Recipe {
    recipe::default_recipe()
}

/// The names `prompt.builtin` accepts.
pub(crate) fn builtin_brief_names() -> Vec<String> {
    BUILTIN_BRIEF_NAMES
        .iter()
        .map(|n| (*n).to_string())
        .collect()
}

// ----- templates -----

pub(crate) fn list_templates_in(db: &Database) -> CmdResult<Vec<RecipeTemplate>> {
    recipe::load_recipe_templates(db).map_err(settings_error)
}

fn template_error(e: TemplateError) -> CommandError {
    match e {
        TemplateError::Name(msg) => FactoryError::Invalid(msg).into(),
        TemplateError::Recipe(issues) => recipe_issues_error(&issues),
        TemplateError::NotFound(name) => not_found("recipe template", &name),
        TemplateError::Settings(e) => settings_error(e),
    }
}

pub(crate) fn save_template_in(
    db: &Database,
    name: &str,
    recipe: Recipe,
) -> CmdResult<Vec<RecipeTemplate>> {
    templates::save_template(db, name, recipe).map_err(template_error)
}

pub(crate) fn delete_template_in(db: &Database, name: &str) -> CmdResult<Vec<RecipeTemplate>> {
    templates::delete_template(db, name).map_err(template_error)
}

// ----- preview and prompt check -----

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

pub(crate) fn preview_prompt_in(
    db: &Database,
    recipe: &Recipe,
    role_id: &str,
    merge: bool,
    repository_id: Option<&str>,
    factory_id: Option<&str>,
) -> CmdResult<PromptPreview> {
    let skills = skills_for(db, repository_id)?;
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
        recipe::render_merge_prompt(&role, &vars, &samples, &skills)
    } else {
        recipe::render_prompt(&role, &vars, &skills)
    }
    .map_err(prompt_error)?;
    Ok(PromptPreview {
        text: rendered.text,
        unknown_vars: rendered.unknown_vars,
    })
}

/// Every unknown skill or command the recipe's prompts name. A role that
/// cannot be resolved (no agents) is left to `validate_factory_recipe`;
/// other render errors are not prompt problems this check reports.
pub(crate) fn check_prompts_in(
    db: &Database,
    recipe: &Recipe,
    repository_id: Option<&str>,
) -> CmdResult<Vec<PromptProblem>> {
    Ok(templates::check_prompts(
        recipe,
        &skills_for(db, repository_id)?,
    ))
}

// ----- review loops -----

/// Whether `agent` resolves to a harness without slash commands, read
/// from the app's backend settings.
fn lacks_commands(db: &Database) -> impl Fn(&claudette::model::RecipeAgent) -> bool + '_ {
    move |agent| {
        crate::commands::agent_backends::lacks_slash_commands(
            db,
            agent.backend_id.as_deref(),
            agent.model.as_deref(),
        )
    }
}

/// `recipe::validate_recipe`, plus the warning for a slash-command prompt
/// whose agent resolves to a harness that cannot run slash commands, and the
/// settings of its Lua policy that do nothing. `script_edited`: that policy
/// was written or changed by the person editing the recipe.
pub(crate) fn validate_recipe_in(
    db: &Database,
    recipe: &Recipe,
    script_edited: bool,
) -> CmdResult<Vec<RecipeIssue>> {
    let mut issues = recipe::validate_recipe(recipe);
    issues.extend(command_prompts::check_command_prompts_native(
        recipe,
        &lacks_commands(db),
    ));
    let unused = lua_settings::unused_in(recipe);
    if !unused.is_empty() {
        let fields = unused.into_iter().map(str::to_string).collect();
        issues.push(RecipeIssue::WorkflowLuaUnused {
            fields,
            script_edited,
        });
    }
    Ok(issues)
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

/// The templates the app ships, offered beside the owner's saved ones.
pub(crate) fn builtin_templates_inner() -> Vec<RecipeTemplate> {
    templates::builtin_templates()
}

// ----- Tauri commands -----

#[tauri::command]
pub async fn get_default_factory_recipe() -> CmdResult<Recipe> {
    Ok(default_recipe_inner())
}

#[tauri::command]
pub async fn list_factory_builtin_briefs() -> CmdResult<Vec<String>> {
    Ok(builtin_brief_names())
}

#[tauri::command]
pub async fn list_factory_recipe_templates(
    state: State<'_, AppState>,
) -> CmdResult<Vec<RecipeTemplate>> {
    list_templates_in(&open_db(&state.db_path)?)
}

#[tauri::command]
pub async fn save_factory_recipe_template(
    name: String,
    recipe: Recipe,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RecipeTemplate>> {
    save_template_in(&open_db(&state.db_path)?, &name, recipe)
}

#[tauri::command]
pub async fn delete_factory_recipe_template(
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RecipeTemplate>> {
    delete_template_in(&open_db(&state.db_path)?, &name)
}

#[tauri::command]
pub async fn preview_factory_prompt(
    recipe: Recipe,
    role_id: String,
    merge: bool,
    repository_id: Option<String>,
    factory_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<PromptPreview> {
    preview_prompt_in(
        &open_db(&state.db_path)?,
        &recipe,
        &role_id,
        merge,
        repository_id.as_deref(),
        factory_id.as_deref(),
    )
}

#[tauri::command]
pub async fn check_factory_recipe_prompts(
    recipe: Recipe,
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<PromptProblem>> {
    check_prompts_in(&open_db(&state.db_path)?, &recipe, repository_id.as_deref())
}

#[tauri::command]
pub async fn factory_describe_review_loop(
    text: String,
    catalog: Option<DescribeCatalog>,
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<DescribeResult> {
    describe_review_loop_in(
        &open_db(&state.db_path)?,
        &text,
        catalog,
        repository_id.as_deref(),
    )
}

#[tauri::command]
pub async fn list_factory_builtin_recipe_templates() -> CmdResult<Vec<RecipeTemplate>> {
    Ok(builtin_templates_inner())
}

#[cfg(test)]
mod tests {
    use claudette::model::{PromptSource, Repository, RoleKind};

    use super::*;

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        (dir, db)
    }

    fn repo(db: &Database, path: &Path) -> Repository {
        let repo = Repository {
            id: "repo-1".into(),
            path: path.to_string_lossy().into_owned(),
            name: "demo".into(),
            path_slug: "demo".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        repo
    }

    fn skill_dir(root: &Path, name: &str) {
        let dir = root.join(".claude/skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Demo skill\n---\nBody\n"),
        )
        .unwrap();
    }

    fn with_prompt(mut recipe: Recipe, role_id: &str, prompt: PromptSource) -> Recipe {
        recipe
            .roles
            .iter_mut()
            .find(|r| r.id == role_id)
            .unwrap()
            .prompt = prompt;
        recipe
    }

    #[test]
    fn the_default_recipe_and_builtin_names_are_the_cores() {
        assert_eq!(default_recipe_inner(), recipe::default_recipe());
        assert_eq!(builtin_brief_names(), BUILTIN_BRIEF_NAMES);
    }

    #[test]
    fn template_errors_map_onto_the_stable_codes() {
        let (_dir, db) = db();
        let mut bad = recipe::default_recipe();
        bad.roles.retain(|r| r.kind != RoleKind::Lead);
        assert_eq!(
            save_template_in(&db, "Bad", bad).unwrap_err().code,
            codes::RECIPE_INVALID
        );
        assert_eq!(
            save_template_in(&db, " ", recipe::default_recipe())
                .unwrap_err()
                .code,
            "invalid"
        );
        assert_eq!(
            delete_template_in(&db, "Nope").unwrap_err().code,
            "not_found"
        );
        db.set_app_setting(recipe::RECIPE_TEMPLATES_SETTING_KEY, "{not json")
            .unwrap();
        assert_eq!(
            list_templates_in(&db).unwrap_err().code,
            codes::CONFIG_INVALID
        );
        assert_eq!(
            delete_template_in(&db, "A").unwrap_err().code,
            codes::CONFIG_INVALID
        );
    }

    #[test]
    fn preview_renders_the_task_context_and_reports_unknown_variables() {
        let (_dir, db) = db();
        let repo_dir = tempfile::tempdir().unwrap();
        repo(&db, repo_dir.path());
        let recipe = with_prompt(
            recipe::default_recipe(),
            "implement-routine",
            PromptSource {
                inline: Some("Do {{task_title}} on {{branch}} and {{nope}}".into()),
                ..PromptSource::default()
            },
        );
        let preview = preview_prompt_in(
            &db,
            &recipe,
            "implement-routine",
            false,
            Some("repo-1"),
            None,
        )
        .unwrap();
        assert!(
            preview
                .text
                .contains("Do Add a retry to the export job on factory/add-a-retry and {{nope}}"),
            "{}",
            preview.text
        );
        assert_eq!(preview.unknown_vars, ["nope"]);
    }

    #[test]
    fn preview_uses_the_factory_name_when_a_factory_is_given_and_refuses_unknowns() {
        let (_dir, db) = db();
        let recipe = recipe::default_recipe();
        let err = preview_prompt_in(&db, &recipe, "no-such-role", false, None, None).unwrap_err();
        assert_eq!(err.code, "invalid");
        let err =
            preview_prompt_in(&db, &recipe, "review", false, Some("missing"), None).unwrap_err();
        assert_eq!(err.code, "not_found");
        let err =
            preview_prompt_in(&db, &recipe, "review", false, None, Some("missing")).unwrap_err();
        assert_eq!(err.code, "not_found");
    }

    #[test]
    fn preview_of_an_unknown_skill_is_prompt_invalid_and_of_a_project_skill_renders() {
        let (_dir, db) = db();
        let repo_dir = tempfile::tempdir().unwrap();
        repo(&db, repo_dir.path());
        skill_dir(repo_dir.path(), "t12-demo-skill");
        let skill = |name: &str| {
            with_prompt(
                recipe::default_recipe(),
                "review",
                PromptSource {
                    skill: Some(name.into()),
                    ..PromptSource::default()
                },
            )
        };
        let ok = preview_prompt_in(
            &db,
            &skill("t12-demo-skill"),
            "review",
            false,
            Some("repo-1"),
            None,
        )
        .unwrap();
        assert!(ok.text.contains("t12-demo-skill"));
        let err = preview_prompt_in(
            &db,
            &skill("t12-missing-skill"),
            "review",
            false,
            Some("repo-1"),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, codes::PROMPT_INVALID);
    }

    #[test]
    fn preview_of_the_merge_prompt_lists_the_sample_reports() {
        let (_dir, db) = db();
        let preview =
            preview_prompt_in(&db, &recipe::default_recipe(), "review", true, None, None).unwrap();
        assert!(preview.text.contains("reviewer-1"));
        assert!(preview.text.contains("reviewer-2"));
    }

    #[test]
    fn the_check_reads_the_repository_s_skills() {
        let (_dir, db) = db();
        let repo_dir = tempfile::tempdir().unwrap();
        repo(&db, repo_dir.path());
        skill_dir(repo_dir.path(), "t12-known");
        let mut recipe = recipe::default_recipe();
        for r in &mut recipe.roles {
            if r.id == "fix" {
                r.prompt.skill = Some("t12-known".into());
            }
            if r.id == "implement-routine" {
                r.prompt = PromptSource {
                    skill: Some("t12-gone".into()),
                    ..PromptSource::default()
                };
            }
        }
        let problems = check_prompts_in(&db, &recipe, Some("repo-1")).unwrap();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].role, "implement-routine");
        assert_eq!(problems[0].name, "t12-gone");
    }

    #[test]
    fn describe_checks_reviewer_commands_against_the_repository() {
        let (_dir, db) = db();
        let repo_dir = tempfile::tempdir().unwrap();
        repo(&db, repo_dir.path());
        skill_dir(repo_dir.path(), "t23-known");
        let text = "Use codex and claude to review 2 times, then ask me.";
        let got = describe_review_loop_in(&db, text, None, None).unwrap();
        assert!(got.patch.is_some(), "{got:?}");

        let known = "Use Claude and the /t23-known command, 2 rounds, then ask me.";
        let got = describe_review_loop_in(&db, known, None, Some("repo-1")).unwrap();
        assert!(got.patch.is_some(), "{got:?}");

        let missing = "Use Claude and the /t23-missing command, 2 rounds, then ask me.";
        let got = describe_review_loop_in(&db, missing, None, Some("repo-1")).unwrap();
        assert_eq!(got.patch, None);
        assert!(
            got.described.issues.iter().any(|i| matches!(
                i,
                claudette::factory::recipe::RecipeIssue::UnknownReviewerCommand { name, .. }
                    if name == "t23-missing"
            )),
            "{:?}",
            got.described.issues
        );
        assert_eq!(
            describe_review_loop_in(&db, text, None, Some("missing"))
                .unwrap_err()
                .code,
            "not_found"
        );
        assert_eq!(builtin_templates_inner(), templates::builtin_templates());
    }

    /// G3: validation and "describe it" warn when a reviewer is sent a
    /// slash command and its agent resolves to a harness without them (here
    /// an unset agent on a Codex default); the recipe stays valid.
    #[test]
    fn a_command_prompt_on_a_harness_without_commands_is_a_warning() {
        let (_dir, db) = db();
        let repo_dir = tempfile::tempdir().unwrap();
        repo(&db, repo_dir.path());
        skill_dir(repo_dir.path(), "t23-known");
        let mut recipe = recipe::default_recipe();
        for r in &mut recipe.roles {
            if r.kind == claudette::model::RoleKind::Review {
                r.agents[0].backend_id = None;
                r.agents[0].prompt = Some(PromptSource {
                    command: Some("t23-known".into()),
                    ..PromptSource::default()
                });
            }
        }
        let native = |i: &RecipeIssue| matches!(i, RecipeIssue::CommandPromptNotNative { .. });
        assert!(
            !validate_recipe_in(&db, &recipe, false)
                .unwrap()
                .iter()
                .any(native)
        );
        db.set_app_setting("alternative_backends_enabled", "true")
            .unwrap();
        db.set_app_setting("default_agent_backend", "codex")
            .unwrap();
        let issues = validate_recipe_in(&db, &recipe, false).unwrap();
        assert!(issues.iter().any(native), "{issues:?}");
        assert!(issues.iter().all(RecipeIssue::is_warning), "{issues:?}");

        let text = "Use Codex and the /t23-known command, 2 rounds, then ask me.";
        let got = describe_review_loop_in(&db, text, None, Some("repo-1")).unwrap();
        assert!(got.patch.is_some(), "{got:?}");
        assert!(got.described.issues.iter().any(native), "{got:?}");
    }

    /// A recipe whose Lua policy sets something other than what it has: the
    /// person who wrote that policy here must fix it, but a recipe that came
    /// with it (however it did) can still be changed and saved.
    #[test]
    fn lua_settings_the_recipe_does_not_use_are_refused_only_when_the_script_was_edited() {
        let (_dir, db) = db();
        let script = "return { roles = { lead = {}, implement = { model = 'opus' } } }";
        let made_from_script = {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join(".claudette")).unwrap();
            std::fs::write(dir.path().join(".claudette/workflow.lua"), script).unwrap();
            let config = claudette::config::load_config(dir.path()).unwrap();
            recipe::recipe_for_new_factory(config.as_ref(), &[])
        };
        assert_eq!(
            validate_recipe_in(&db, &made_from_script, false).unwrap(),
            []
        );
        let one_model_changed = {
            let mut recipe = made_from_script.clone();
            recipe.roles[1].agents[0].model = Some("sonnet".into());
            recipe
        };
        let written_beside_script = {
            let dir = tempfile::tempdir().unwrap();
            let recipe = recipe::default_recipe();
            let json =
                serde_json::json!({ "factory": { "recipe": recipe, "workflow_lua": script } });
            std::fs::write(dir.path().join(".claudette.json"), json.to_string()).unwrap();
            let config = claudette::config::load_config(dir.path()).unwrap();
            recipe::recipe_for_new_factory(config.as_ref(), &[])
        };
        let saved_template = {
            let list = save_template_in(&db, "Team", one_model_changed.clone()).unwrap();
            list.into_iter().next().unwrap().recipe
        };
        let imported_blueprint = {
            let bundle = serde_json::json!({
                "format_version": 1,
                "factories": [{
                    "name": "F", "goal": "G", "delivery_mode": "per_task_pr", "max_workers": 1,
                    "recipe": one_model_changed, "tasks": []
                }]
            });
            let preview = claudette::bundle::preview_import(&db, &bundle.to_string()).unwrap();
            preview
                .factories
                .into_iter()
                .next()
                .unwrap()
                .blueprint
                .recipe
        };
        for (seed, recipe) in [
            ("script", one_model_changed),
            ("template", saved_template),
            ("factory.recipe", written_beside_script),
            ("blueprint", imported_blueprint),
        ] {
            let issues = validate_recipe_in(&db, &recipe, false).unwrap();
            assert_eq!(issues.len(), 1, "{seed}: {issues:?}");
            assert!(issues[0].is_warning(), "{seed}");
            let issues = validate_recipe_in(&db, &recipe, true).unwrap();
            assert!(!issues[0].is_warning(), "{seed}");
            assert_eq!(recipe::validate_recipe(&recipe), [], "{seed}");
        }
    }

    #[test]
    fn the_check_of_an_unknown_repository_is_not_found() {
        let (_dir, db) = db();
        let err = check_prompts_in(&db, &recipe::default_recipe(), Some("missing")).unwrap_err();
        assert_eq!(err.code, "not_found");
    }
}
