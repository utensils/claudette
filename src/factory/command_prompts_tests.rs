//! Tests of command prompts for agents without slash commands.

use std::collections::BTreeSet;

use super::*;
use crate::model::RecipeMerge;

fn skills() -> BTreeSet<String> {
    ["security-review", "audit"]
        .into_iter()
        .map(String::from)
        .collect()
}

/// The built-in three-reviewer recipe with reviewer 1 (Codex) sent
/// `/audit` and the merge run (on Codex) sent `/audit` too.
fn recipe_with_commands() -> Recipe {
    let mut recipe = crate::factory::templates::builtin_templates()
        .remove(0)
        .recipe;
    let role = recipe
        .roles
        .iter_mut()
        .find(|r| r.kind == RoleKind::Review)
        .unwrap();
    role.agents[0].prompt = Some(PromptSource {
        command: Some("/audit".into()),
        append: Some("Mind the cookies.".into()),
        ..PromptSource::default()
    });
    role.merge = Some(RecipeMerge {
        agent: RecipeAgent {
            backend_id: Some("codex".into()),
            ..RecipeAgent::default()
        },
        prompt: PromptSource {
            command: Some("audit".into()),
            ..PromptSource::default()
        },
    });
    recipe
}

fn review_role(recipe: &Recipe) -> ResolvedRole {
    let id = recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Review)
        .unwrap()
        .id
        .clone();
    recipe::resolve_role(recipe, &id).unwrap()
}

#[test]
fn a_command_file_is_read_from_the_project_then_the_user_and_only_by_plain_name() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("commands")).unwrap();
    std::fs::write(
        home.path().join("commands/audit.md"),
        "---\ndescription: audit\n---\nUser audit of $ARGUMENTS the change.\n",
    )
    .unwrap();
    let read = |name: &str| command_file_text(Some(project.path()), Some(home.path()), name);
    assert_eq!(
        read("/audit").as_deref(),
        Some("User audit of  the change.")
    );
    std::fs::create_dir_all(project.path().join(".claude/commands")).unwrap();
    std::fs::write(
        project.path().join(".claude/commands/audit.md"),
        "Project audit.",
    )
    .unwrap();
    assert_eq!(read("audit").as_deref(), Some("Project audit."));
    assert_eq!(read("security-review"), None, "built-ins have no file");
    std::fs::write(home.path().join("secret.md"), "secret").unwrap();
    for bad in ["../secret", "a/b", "..", "a\\b", ""] {
        assert_eq!(read(bad), None, "{bad:?}");
    }
}

#[test]
fn a_reviewer_without_commands_gets_the_command_text_or_the_brief_with_its_focus() {
    let recipe = recipe_with_commands();
    let role = review_role(&recipe);
    let vars = PromptVars::default();
    let with_text = render_member_prompt_without_commands(
        &role,
        0,
        &vars,
        &skills(),
        Some("Check every query for injection."),
    )
    .unwrap()
    .unwrap()
    .text;
    assert!(
        with_text.contains("Check every query for injection."),
        "{with_text}"
    );
    assert!(with_text.contains("Mind the cookies."), "{with_text}");
    assert!(with_text.contains("report_submit"), "{with_text}");
    assert!(!with_text.starts_with('/'), "{with_text}");
    assert!(!with_text.contains("# Reviewer brief"), "{with_text}");
    let without = render_member_prompt_without_commands(&role, 0, &vars, &skills(), None)
        .unwrap()
        .unwrap()
        .text;
    assert!(
        without.contains("`/audit` covers as your focus"),
        "{without}"
    );
    assert!(without.contains("# Reviewer brief"), "{without}");
    // Reviewer 2 has the brief, not a command: nothing to replace.
    assert!(
        render_member_prompt_without_commands(&role, 1, &vars, &skills(), None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_merge_run_without_commands_gets_the_command_text_or_the_merge_brief() {
    let recipe = recipe_with_commands();
    let role = review_role(&recipe);
    let vars = PromptVars::default();
    let reports = vec!["{\"verdict\":\"approve\"}".to_string()];
    let text = render_merge_prompt_without_commands(
        &role,
        &vars,
        &reports,
        &skills(),
        Some("Merge like an auditor."),
    )
    .unwrap()
    .unwrap()
    .text;
    assert!(
        text.contains("<command_instructions name=\"/audit\">\nMerge like an auditor.\n</command_instructions>"),
        "{text}"
    );
    assert!(
        text.contains("<reviewer_report label=\"reviewer-1\">"),
        "{text}"
    );
    let brief = render_merge_prompt_without_commands(&role, &vars, &reports, &skills(), None)
        .unwrap()
        .unwrap()
        .text;
    assert!(brief.contains("`/audit` covers as your focus"), "{brief}");
    assert!(
        brief.contains("<reviewer_report label=\"reviewer-1\">"),
        "{brief}"
    );
}

#[test]
fn a_command_prompt_on_an_agent_without_commands_is_a_warning() {
    let recipe = recipe_with_commands();
    let lacks = |a: &RecipeAgent| a.backend_id.as_deref() == Some("codex");
    let issues = check_command_prompts_native(&recipe, &lacks);
    let role = review_role(&recipe).id;
    assert_eq!(
        issues,
        vec![
            RecipeIssue::CommandPromptNotNative {
                role: role.clone(),
                reviewer: Some(0),
                name: "audit".into(),
            },
            RecipeIssue::CommandPromptNotNative {
                role,
                reviewer: None,
                name: "audit".into(),
            },
        ]
    );
    assert!(issues.iter().all(RecipeIssue::is_warning));
    // Claude Code runs `/security-review` itself: no warning.
    assert!(check_command_prompts_native(&recipe, &|_| false).is_empty());
    let json = serde_json::to_value(&issues[1]).unwrap();
    assert_eq!(json["issue"], "command_prompt_not_native");
    assert!(json.get("reviewer").is_none());
}
