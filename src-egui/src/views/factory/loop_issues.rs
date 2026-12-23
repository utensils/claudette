//! The review-loop recipe problems, in words.

use claudette::factory::recipe::RecipeIssue;

use crate::i18n::{t, tf};

const NS: &str = "factoryLoop";

pub(super) fn text(issue: &RecipeIssue) -> Option<String> {
    use RecipeIssue as I;
    let role_only = |key, role: &String| tf(NS, key, &[("role", role)]);
    let named = |key, name: &String| tf(NS, key, &[("name", name)]);
    let reviewer = |key, role: &String, n: usize, name: &String| {
        let n = n + 1;
        let args = [
            ("role", role as &dyn std::fmt::Display),
            ("n", &n),
            ("name", name),
        ];
        tf(NS, key, &args)
    };
    Some(match issue {
        I::UnknownLoopValue { role, field, value } => tf(
            NS,
            "issue.unknown_loop_value",
            &[("role", role), ("field", field), ("value", value)],
        ),
        I::ReviewerPromptOnNonReviewRole { role } => {
            role_only("issue.reviewer_prompt_on_non_review_role", role)
        }
        I::PromptOnFallbackOrMergeAgent { role } => {
            role_only("issue.prompt_on_fallback_or_merge_agent", role)
        }
        I::UnknownReviewerBuiltin {
            role,
            reviewer: n,
            name,
        } => reviewer("issue.unknown_reviewer_builtin", role, *n, name),
        I::UnknownReviewerSkill {
            role,
            reviewer: n,
            name,
        } => reviewer("issue.unknown_reviewer_skill", role, *n, name),
        I::UnknownReviewerCommand {
            role,
            reviewer: n,
            name,
        } => reviewer("issue.unknown_reviewer_command", role, *n, name),
        I::UnknownKey { path, key } => tf(NS, "issue.unknown_key", &[("path", path), ("key", key)]),
        I::ReviewOverridesRecipe { fields, .. } => {
            let fields = fields.join(", ");
            tf(NS, "issue.review_overrides_recipe", &[("fields", &fields)])
        }
        I::UnknownAgentName { name } => named("issue.unknown_agent_name", name),
        I::CommandWithoutAgent { name } => named("issue.command_without_agent", name),
        I::NothingUnderstood => t(NS, "issue.nothing_understood").to_owned(),
        I::CommandPromptNotNative {
            role,
            reviewer: None,
            name,
        } => tf(
            NS,
            "issue.command_prompt_not_native_merge",
            &[("role", role), ("name", name)],
        ),
        I::CommandPromptNotNative {
            role,
            reviewer: Some(n),
            name,
        } => reviewer("issue.command_prompt_not_native", role, *n, name),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_problems_are_named() {
        let issue = RecipeIssue::UnknownReviewerSkill {
            role: "review".into(),
            reviewer: 0,
            name: "x".into(),
        };
        assert_eq!(
            text(&issue).unwrap(),
            "Role review, reviewer 1: this project has no skill named x."
        );
        assert_eq!(text(&RecipeIssue::NoLeadRole), None);
    }
}
