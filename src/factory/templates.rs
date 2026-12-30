//! What the recipe editor needs beyond `recipe`: named app templates
//! (add, replace by name, delete) and the check that a recipe's prompts name
//! only skills and commands the repository has (D15).

use std::fmt;
use std::sync::Mutex;

use serde::Serialize;

use crate::db::Database;
use crate::factory::recipe::{
    self, PromptVars, RecipeError, RecipeIssue, RecipeTemplate, SkillLookup,
};
use crate::model::Recipe;

/// Longest template name, in characters.
pub const MAX_TEMPLATE_NAME_CHARS: usize = 80;

/// Serializes read-modify-write cycles on the templates setting in this
/// process, so two saves at once cannot lose one of them.
static TEMPLATES_LOCK: Mutex<()> = Mutex::new(());

/// Acquire the in-process lock guarding read-modify-write cycles on the
/// recipe templates setting.
pub(crate) fn lock_templates() -> std::sync::MutexGuard<'static, ()> {
    TEMPLATES_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Why a template could not be saved or deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// The name is empty or too long.
    Name(String),
    /// The recipe has validation issues; templates are not validated when
    /// read, and the first one becomes the default for new factories.
    Recipe(Vec<RecipeIssue>),
    /// No template has this name.
    NotFound(String),
    /// The templates setting could not be read or written.
    Settings(RecipeError),
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(msg) => f.write_str(msg),
            Self::Recipe(issues) => {
                let list = issues
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ");
                write!(f, "recipe is invalid: {list}")
            }
            Self::NotFound(name) => write!(f, "no recipe template named {name:?}"),
            Self::Settings(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TemplateError {}

impl From<RecipeError> for TemplateError {
    fn from(e: RecipeError) -> Self {
        Self::Settings(e)
    }
}

/// A template name: trimmed, not empty, at most [`MAX_TEMPLATE_NAME_CHARS`].
pub fn clean_template_name(name: &str) -> Result<String, TemplateError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(TemplateError::Name("template name is empty".into()));
    }
    if name.chars().count() > MAX_TEMPLATE_NAME_CHARS {
        return Err(TemplateError::Name(format!(
            "template name is longer than {MAX_TEMPLATE_NAME_CHARS} characters"
        )));
    }
    Ok(name.to_string())
}

/// Store `recipe` under `name`, replacing a template of the same name
/// (ignoring case) in place and otherwise adding it last. Returns the new list.
pub fn save_template(
    db: &Database,
    name: &str,
    recipe: Recipe,
) -> Result<Vec<RecipeTemplate>, TemplateError> {
    let name = clean_template_name(name)?;
    let issues = recipe::validate_recipe(&recipe);
    if !issues.is_empty() {
        return Err(TemplateError::Recipe(issues));
    }
    let _guard = TEMPLATES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut templates = recipe::load_recipe_templates(db)?;
    let wanted = name.to_lowercase();
    match templates
        .iter_mut()
        .find(|t| t.name.to_lowercase() == wanted)
    {
        Some(existing) => *existing = RecipeTemplate { name, recipe },
        None => templates.push(RecipeTemplate { name, recipe }),
    }
    recipe::save_recipe_templates(db, &templates)?;
    Ok(templates)
}

/// Delete the template named `name`, matched the way [`save_template`]
/// matches (trimmed, ignoring case). Returns the new list.
pub fn delete_template(db: &Database, name: &str) -> Result<Vec<RecipeTemplate>, TemplateError> {
    let wanted = name.trim().to_lowercase();
    let _guard = TEMPLATES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut templates = recipe::load_recipe_templates(db)?;
    let before = templates.len();
    templates.retain(|t| t.name.to_lowercase() != wanted);
    if templates.len() == before {
        return Err(TemplateError::NotFound(name.to_string()));
    }
    recipe::save_recipe_templates(db, &templates)?;
    Ok(templates)
}

/// Which prompt of a role a [`PromptProblem`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptField {
    /// The role's own prompt.
    Prompt,
    /// The prompt of a review role's merge run.
    Merge,
    /// A review role's member's own prompt (`agents[i].prompt`).
    Reviewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptProblemKind {
    UnknownSkill,
    UnknownCommand,
}

/// A skill or command a prompt names that the lookup does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptProblem {
    pub role: String,
    pub field: PromptField,
    pub issue: PromptProblemKind,
    pub name: String,
}

/// Every unknown skill or command the recipe's prompts name. A role that
/// cannot be resolved (no agents) is left to `validate_recipe`; other render
/// errors are not prompt problems.
pub fn check_prompts(recipe: &Recipe, skills: &dyn SkillLookup) -> Vec<PromptProblem> {
    let vars = PromptVars::default();
    let mut problems = Vec::new();
    let mut push = |role: &str, field, err: RecipeError| {
        let (issue, name) = match err {
            RecipeError::UnknownSkill(name) => (PromptProblemKind::UnknownSkill, name),
            RecipeError::UnknownCommand(name) => (PromptProblemKind::UnknownCommand, name),
            _ => return,
        };
        problems.push(PromptProblem {
            role: role.to_string(),
            field,
            issue,
            name,
        });
    };
    for entry in &recipe.roles {
        let Ok(role) = recipe::resolve_role(recipe, &entry.id) else {
            continue;
        };
        if let Err(e) = recipe::render_prompt(&role, &vars, skills) {
            push(&entry.id, PromptField::Prompt, e);
        }
        if role.merge.is_some()
            && let Err(e) = recipe::render_merge_prompt(&role, &vars, &[], skills)
        {
            push(&entry.id, PromptField::Merge, e);
        }
        if role.kind == crate::model::RoleKind::Review {
            for (i, agent) in role.agents.iter().enumerate() {
                if agent.prompt.is_some()
                    && let Err(e) = recipe::render_member_prompt(&role, i, &vars, skills)
                {
                    push(&entry.id, PromptField::Reviewer, e);
                }
            }
        }
    }
    problems
}

/// Name of the built-in "Three-reviewer loop" template.
pub const THREE_REVIEWER_LOOP: &str = "Three-reviewer loop";

/// The review section behind [`THREE_REVIEWER_LOOP`]: Codex and Antigravity
/// with the review brief, Claude Code with `/security-review`, merged on
/// Claude Code, three rounds without asking, then ask each round.
pub fn three_reviewer_loop_review() -> crate::factory::review_loop::ReviewInput {
    serde_json::from_value(serde_json::json!({
        "reviewers": [
            {"agent": "codex", "prompt": {"builtin": "reviewer"}},
            {"agent": "antigravity", "prompt": {"builtin": "reviewer"}},
            {"agent": "anthropic", "prompt": {"command": "security-review"}}
        ],
        "merge": {"agent": "anthropic"},
        "fix": "same_session",
        "loop": {
            "auto_rounds": 3,
            "then": "ask",
            "blocking": ["P0", "P1"],
            "rereview": "delta",
            "stop_early": ["fix_outgrows_change", "findings_on_fix_code", "preexisting_p0"]
        }
    }))
    .expect("the built-in review section parses")
}

/// Templates the app ships, offered beside the owner's saved ones. They are
/// not stored in the templates setting, so they never become the default
/// for new factories (that is the first saved template, else
/// `recipe::default_recipe`).
pub fn builtin_templates() -> Vec<RecipeTemplate> {
    let mut recipe = recipe::default_recipe();
    let normalized = crate::factory::review_loop::normalize(&three_reviewer_loop_review())
        .expect("the built-in review section normalizes");
    crate::factory::review_loop::apply_patch(&mut recipe, &normalized.patch);
    vec![RecipeTemplate {
        name: THREE_REVIEWER_LOOP.into(),
        recipe,
    }]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use super::*;
    use crate::model::{PromptSource, RecipeAgent, RecipeMerge, RoleKind};

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        (dir, db)
    }

    fn names(list: &[RecipeTemplate]) -> Vec<&str> {
        list.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn templates_are_saved_replaced_by_name_ignoring_case_and_deleted() {
        let (_dir, db) = db();
        let mut other = recipe::default_recipe();
        other.guidance = "other".into();

        save_template(&db, "  Mine ", recipe::default_recipe()).unwrap();
        let list = save_template(&db, "Second", other.clone()).unwrap();
        assert_eq!(names(&list), ["Mine", "Second"]);

        let list = save_template(&db, "mine", other.clone()).unwrap();
        assert_eq!(names(&list), ["mine", "Second"]);
        assert_eq!(list[0].recipe, other);
        assert_eq!(recipe::load_recipe_templates(&db).unwrap(), list);

        let list = delete_template(&db, "MINE").unwrap();
        assert_eq!(names(&list), ["Second"]);
        assert_eq!(recipe::load_recipe_templates(&db).unwrap(), list);
    }

    #[test]
    fn delete_matches_the_way_save_does_and_removes_legacy_case_duplicates() {
        let (_dir, db) = db();
        let t = |n: &str| RecipeTemplate {
            name: n.into(),
            recipe: recipe::default_recipe(),
        };
        recipe::save_recipe_templates(&db, &[t("Team"), t("team"), t("Solo")]).unwrap();
        let list = delete_template(&db, " TEAM ").unwrap();
        assert_eq!(names(&list), ["Solo"]);
    }

    #[test]
    fn a_recipe_with_issues_or_a_bad_name_is_refused_and_nothing_is_stored() {
        let (_dir, db) = db();
        let mut bad = recipe::default_recipe();
        bad.roles.retain(|r| r.kind != RoleKind::Lead);
        assert!(matches!(
            save_template(&db, "Bad", bad),
            Err(TemplateError::Recipe(_))
        ));
        for name in ["", "   ", &"x".repeat(MAX_TEMPLATE_NAME_CHARS + 1)] {
            assert!(
                matches!(
                    save_template(&db, name, recipe::default_recipe()),
                    Err(TemplateError::Name(_))
                ),
                "{name:?}"
            );
        }
        assert!(recipe::load_recipe_templates(&db).unwrap().is_empty());
    }

    #[test]
    fn the_name_cap_counts_characters_not_bytes() {
        assert!(clean_template_name(&"é".repeat(MAX_TEMPLATE_NAME_CHARS)).is_ok());
        assert!(clean_template_name(&"é".repeat(MAX_TEMPLATE_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn deleting_an_unknown_template_is_not_found_and_changes_nothing() {
        let (_dir, db) = db();
        save_template(&db, "Keep", recipe::default_recipe()).unwrap();
        assert_eq!(
            delete_template(&db, "Nope"),
            Err(TemplateError::NotFound("Nope".into()))
        );
        assert_eq!(recipe::load_recipe_templates(&db).unwrap().len(), 1);
    }

    #[test]
    fn an_unreadable_templates_setting_is_an_error_and_is_not_overwritten() {
        let (_dir, db) = db();
        db.set_app_setting(recipe::RECIPE_TEMPLATES_SETTING_KEY, "{not json")
            .unwrap();
        assert!(matches!(
            save_template(&db, "A", recipe::default_recipe()),
            Err(TemplateError::Settings(_))
        ));
        assert!(matches!(
            delete_template(&db, "A"),
            Err(TemplateError::Settings(_))
        ));
        assert_eq!(
            db.get_app_setting(recipe::RECIPE_TEMPLATES_SETTING_KEY)
                .unwrap()
                .as_deref(),
            Some("{not json")
        );
    }

    #[test]
    fn saves_at_the_same_time_do_not_lose_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("claudette.db"));
        Database::open(&path).unwrap();
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = Arc::clone(&path);
                std::thread::spawn(move || {
                    let db = Database::open(&path).unwrap();
                    save_template(&db, &format!("t{i}"), recipe::default_recipe()).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(recipe::load_recipe_templates(&db).unwrap().len(), 8);
    }

    /// The text the recipe editor's "Copy as .claudette.json" produces for
    /// its test recipe (checked against the editor's own output by a vitest
    /// test), read the way a repository's file is read at factory creation.
    #[test]
    fn the_editors_copied_json_loads_as_the_repository_recipe() {
        const COPIED: &str =
            include_str!("../../src/ui/src/components/factory/recipe/claudetteJson.fixture.json");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".claudette.json"), COPIED).unwrap();
        let config = crate::config::load_config(dir.path()).unwrap().unwrap();
        assert!(config.warnings.is_empty(), "{:?}", config.warnings);
        let recipe = config.factory.unwrap().recipe.expect("recipe kept");
        assert!(recipe::validate_recipe(&recipe).is_empty());
        assert_eq!(recipe.guidance, "Prefer the routine role.");
        assert_eq!(
            recipe
                .roles
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["lead", "implement", "review", "fix"]
        );
        let review = &recipe.roles[2];
        assert_eq!(review.agents.len(), 2);
        assert_eq!(review.agents[1].backend_id.as_deref(), Some("codex"));
        assert_eq!(review.agents[1].model.as_deref(), Some("gpt-x"));
        assert_eq!(review.agents[1].effort.as_deref(), Some("high"));
        let merge = review.merge.as_ref().unwrap();
        assert_eq!(merge.agent.model.as_deref(), Some("opus"));
        assert_eq!(merge.prompt.builtin.as_deref(), Some("merge-reviews"));
        assert_eq!(review.prompt.command.as_deref(), Some("review-pr"));
        assert_eq!(review.timeout_minutes, Some(20));
        let implement = &recipe.roles[1];
        assert_eq!(
            implement.prompt.inline.as_deref(),
            Some("Do {{task_title}}.")
        );
        assert_eq!(implement.prompt.append.as_deref(), Some("Run the tests."));
        assert_eq!(implement.fallback[0].backend_id.as_deref(), Some("codex"));
        assert_eq!(implement.permission, "standard");
    }

    fn lookup(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn the_check_names_each_unknown_skill_and_command_by_role_and_field() {
        let mut recipe = recipe::default_recipe();
        for r in &mut recipe.roles {
            let skill = |s: &str| PromptSource {
                skill: Some(s.into()),
                ..PromptSource::default()
            };
            match r.id.as_str() {
                "implement-routine" => r.prompt = skill("gone"),
                "implement-risky" => {
                    r.prompt = PromptSource {
                        command: Some("/also-gone".into()),
                        ..PromptSource::default()
                    }
                }
                "fix" => r.prompt = skill("known"),
                "review" => {
                    r.agents = vec![RecipeAgent::default(), RecipeAgent::default()];
                    r.merge = Some(RecipeMerge {
                        agent: RecipeAgent::default(),
                        prompt: skill("merge-gone"),
                    });
                }
                _ => {}
            }
        }
        let p = |role: &str, field, issue, name: &str| PromptProblem {
            role: role.into(),
            field,
            issue,
            name: name.into(),
        };
        assert_eq!(
            check_prompts(&recipe, &lookup(&["known"])),
            vec![
                p(
                    "implement-routine",
                    PromptField::Prompt,
                    PromptProblemKind::UnknownSkill,
                    "gone"
                ),
                p(
                    "implement-risky",
                    PromptField::Prompt,
                    PromptProblemKind::UnknownCommand,
                    "also-gone"
                ),
                p(
                    "review",
                    PromptField::Merge,
                    PromptProblemKind::UnknownSkill,
                    "merge-gone"
                ),
            ]
        );
    }

    #[test]
    fn the_check_skips_a_role_with_no_agents_and_finds_nothing_in_the_default_recipe() {
        assert!(check_prompts(&recipe::default_recipe(), &lookup(&[])).is_empty());
        let mut recipe = recipe::default_recipe();
        let role = recipe.roles.iter_mut().find(|r| r.id == "fix").unwrap();
        role.agents.clear();
        role.prompt = PromptSource {
            skill: Some("gone".into()),
            ..PromptSource::default()
        };
        assert!(check_prompts(&recipe, &lookup(&[])).is_empty());
    }
}
