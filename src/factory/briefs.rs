//! Built-in briefs: the default instructions a factory's lead, workers,
//! reviewers and merger follow when a recipe role names no skill, command or
//! inline prompt of its own.
//!
//! The text lives in `briefs/*.md`, compiled in with `include_str!`. It is
//! ported from the lead-engineer skill with everything specific to one
//! repository removed, so it reads correctly in any repository. A repository
//! overrides a brief by pointing the role at its own skill or command.

/// How a worker, fixer or resumed worker finishes: the `report_submit` call
/// and the `WorkerReport` JSON shape. The one source for that text; the
/// briefs below include it, and `render_prompt` appends it to any worker
/// prompt that does not mention `report_submit`.
pub const WORKER_REPORT_INSTRUCTIONS: &str = include_str!("briefs/report-worker.md");
/// How a reviewer or merger finishes: the `report_submit` call and the
/// `ReviewerReport` JSON shape. Used like [`WORKER_REPORT_INSTRUCTIONS`].
pub const REVIEWER_REPORT_INSTRUCTIONS: &str = include_str!("briefs/report-reviewer.md");

/// The lead's brief.
pub const LEAD: &str = include_str!("briefs/lead.md");
/// A worker's brief.
pub const WORKER: &str = concat!(
    include_str!("briefs/worker.md"),
    "\n",
    include_str!("briefs/report-worker.md")
);
/// A single reviewer's brief.
pub const REVIEWER: &str = concat!(
    include_str!("briefs/reviewer.md"),
    "\n",
    include_str!("briefs/report-reviewer.md")
);
/// The brief for a fresh session finishing another worker's branch. It
/// carries the worker brief after its own text, since every worker rule
/// still applies.
pub const RESUME: &str = concat!(
    include_str!("briefs/resume.md"),
    "\n",
    include_str!("briefs/worker.md"),
    "\n",
    include_str!("briefs/report-worker.md")
);
/// The brief for the run that merges several reviewers' reports.
pub const MERGE_REVIEWS: &str = concat!(
    include_str!("briefs/merge-reviews.md"),
    "\n",
    include_str!("briefs/report-reviewer.md")
);

/// Canonical names of every built-in brief, in a stable order.
pub const BUILTIN_BRIEF_NAMES: &[&str] = &["lead", "worker", "reviewer", "resume", "merge-reviews"];

/// Look up a built-in brief by name.
///
/// Accepts the canonical name (`reviewer`) and the same name with a
/// `-brief` suffix (`reviewer-brief`), which is how recipes written from the
/// design spell an appended brief (`builtin:reviewer-brief`).
pub fn builtin_brief(name: &str) -> Option<&'static str> {
    let name = name.trim();
    let name = name.strip_suffix("-brief").unwrap_or(name);
    match name {
        "lead" => Some(LEAD),
        "worker" => Some(WORKER),
        "reviewer" => Some(REVIEWER),
        "resume" => Some(RESUME),
        "merge-reviews" => Some(MERGE_REVIEWS),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ReviewerReport, WorkerReport};

    #[test]
    fn every_builtin_brief_loads_and_is_non_empty() {
        for name in BUILTIN_BRIEF_NAMES {
            let text = builtin_brief(name).unwrap_or_else(|| panic!("{name} missing"));
            assert!(text.trim().len() > 200, "{name} is suspiciously short");
            assert!(text.starts_with("# "), "{name} has no title");
        }
    }

    #[test]
    fn brief_suffix_alias_resolves_to_the_same_text() {
        for name in BUILTIN_BRIEF_NAMES {
            assert_eq!(
                builtin_brief(&format!("{name}-brief")),
                builtin_brief(name),
                "{name}-brief"
            );
        }
        assert_eq!(builtin_brief("fixer"), None);
        assert_eq!(builtin_brief(""), None);
        assert_eq!(builtin_brief("-brief"), None);
    }

    #[test]
    fn briefs_contain_no_repo_specific_commands() {
        // The briefs ship to every repository, so they must not name one
        // repository's build tooling. Lower-cased so "Make " at the start of a
        // sentence is caught too.
        const FORBIDDEN: &[&str] = &["make ", "cargo ", "bun ", "gh pr", "npm "];
        for name in BUILTIN_BRIEF_NAMES {
            let text = builtin_brief(name).unwrap().to_lowercase();
            for needle in FORBIDDEN {
                assert!(
                    !text.contains(needle),
                    "brief {name} contains repo-specific {needle:?}"
                );
            }
        }
    }

    #[test]
    fn worker_and_reviewer_briefs_require_report_submit() {
        for name in ["worker", "reviewer", "resume", "merge-reviews"] {
            assert!(
                builtin_brief(name).unwrap().contains("`report_submit`"),
                "{name} does not tell the agent to call report_submit"
            );
        }
    }

    /// Any Owner may edit the recipe, from another account too, and nobody
    /// records who did (D101).
    #[test]
    fn the_recipes_guidance_is_not_called_the_owners() {
        let brief = LEAD.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(brief.contains("the recipe's current guidance on choosing between them"));
        assert!(!brief.contains("owner's current"));
    }

    #[test]
    fn lead_brief_names_every_factory_tool() {
        for tool in [
            "factory_status",
            "task_create",
            "task_update",
            "run_spawn",
            "run_resume",
            "review_spawn",
            "run_report",
            "decision_record",
            "owner_action_add",
        ] {
            assert!(
                LEAD.contains(&format!("`{tool}`")),
                "lead brief lacks {tool}"
            );
        }
    }

    /// The first fenced `json` block in a brief.
    fn json_example(text: &str) -> &str {
        let start = text.find("```json\n").expect("no json example") + "```json\n".len();
        let len = text[start..]
            .find("```")
            .expect("unterminated json example");
        &text[start..start + len]
    }

    #[test]
    fn report_examples_in_briefs_parse_as_the_report_types() {
        // The briefs show agents the exact JSON `report_submit` validates; an
        // example that drifted from the types would teach every agent to fail.
        serde_json::from_str::<WorkerReport>(json_example(WORKER)).expect("worker example");
        serde_json::from_str::<WorkerReport>(json_example(RESUME)).expect("resume example");
        serde_json::from_str::<ReviewerReport>(json_example(REVIEWER)).expect("reviewer example");
        serde_json::from_str::<ReviewerReport>(json_example(MERGE_REVIEWS)).expect("merge example");
    }

    #[test]
    fn report_instructions_are_the_single_source_in_each_brief() {
        for (brief, block) in [
            (WORKER, WORKER_REPORT_INSTRUCTIONS),
            (RESUME, WORKER_REPORT_INSTRUCTIONS),
            (REVIEWER, REVIEWER_REPORT_INSTRUCTIONS),
            (MERGE_REVIEWS, REVIEWER_REPORT_INSTRUCTIONS),
        ] {
            assert!(brief.ends_with(block));
            assert_eq!(brief.matches("```json").count(), 1);
        }
    }

    #[test]
    fn briefs_use_no_template_variables() {
        // Briefs read their worktree, branches and names from the task-context
        // block, so a run with missing values never shows empty placeholders.
        for name in BUILTIN_BRIEF_NAMES {
            assert!(!builtin_brief(name).unwrap().contains("{{"), "{name}");
        }
    }
}
