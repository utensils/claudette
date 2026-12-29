//! Slash-command prompts for agents that cannot run slash commands.
//!
//! A recipe may brief a reviewer or a merge run with a slash `command`
//! (`/security-review`). Claude Code runs it; a Codex or Antigravity agent
//! (or any backend whose harness is not Claude Code) would only see a bare
//! `/name` line. At spawn time the app resolves each agent's harness and,
//! for one without slash commands, sends instead:
//!
//! - the command's own text, when it is a command file (the project's
//!   `.claude/commands/<name>.md`, else the user's
//!   `~/.claude/commands/<name>.md`), or
//! - the built-in brief (reviewer, or merge-reviews for a merge run), opened
//!   with a line naming the command as its focus.
//!
//! Validation and "describe it" warn about such a prompt
//! ([`RecipeIssue::CommandPromptNotNative`]).

use std::path::Path;

use super::recipe::{
    self, PromptVars, RecipeError, RecipeIssue, ResolvedPrompt, ResolvedRole, SkillLookup,
    non_empty,
};
use crate::model::{PromptSource, Recipe, RecipeAgent, RoleKind};

/// The longest command file read, in bytes; a longer one is not sent.
const MAX_COMMAND_BYTES: u64 = 64 * 1024;

/// Whether `name` is a plain command name: letters, digits, `-` and `_`
/// (no path separators, no `..`), so a pasted recipe cannot read files.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The text of command `name` from `<project>/.claude/commands/<name>.md`,
/// else `<claude_dir>/commands/<name>.md`: its body without the YAML front
/// matter, with `$ARGUMENTS` left empty. `None` for a name that is not
/// plain, a missing, empty or oversized file.
pub fn command_file_text(
    project: Option<&Path>,
    claude_dir: Option<&Path>,
    name: &str,
) -> Option<String> {
    let name = name.trim().trim_start_matches('/');
    if !is_plain_name(name) {
        return None;
    }
    let file = format!("{name}.md");
    let candidates = project
        .map(|p| p.join(".claude/commands").join(&file))
        .into_iter()
        .chain(claude_dir.map(|d| d.join("commands").join(&file)));
    for path in candidates {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_COMMAND_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let body = strip_front_matter(&text).replace("$ARGUMENTS", "");
        let body = body.trim();
        if !body.is_empty() {
            return Some(body.to_string());
        }
    }
    None
}

/// [`command_file_text`] with the user's `~/.claude`.
pub fn read_command_text(project: Option<&Path>, name: &str) -> Option<String> {
    let claude_dir = dirs::home_dir().map(|h| h.join(".claude"));
    command_file_text(project, claude_dir.as_deref(), name)
}

pub(crate) fn strip_front_matter(text: &str) -> &str {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return text;
    };
    match rest.find("\n---") {
        Some(end) => {
            let after = &rest[end + 4..];
            after
                .strip_prefix("\r\n")
                .or_else(|| after.strip_prefix('\n'))
                .unwrap_or(after)
        }
        None => text,
    }
}

/// The command `prompt` names, without its `/`; `None` when it is not a
/// command prompt.
pub fn command_name(prompt: &PromptSource) -> Option<String> {
    non_empty(&prompt.command).map(|n| n.trim_start_matches('/').to_string())
}

/// `prompt` rendered for an agent without slash commands: `None` unless it
/// is a command prompt. With `command_text` (the command file's text) the
/// agent gets that text; otherwise `fallback`'s brief with the command as
/// its focus. The prompt's `append`, the report instructions,
/// `before_context` and the task context follow as for any prompt.
fn render_without_commands(
    kind: RoleKind,
    prompt: &PromptSource,
    fallback: &str,
    vars: &PromptVars,
    skills: &dyn SkillLookup,
    before_context: Option<String>,
    command_text: Option<&str>,
) -> Result<Option<ResolvedPrompt>, RecipeError> {
    let Some(name) = command_name(prompt) else {
        return Ok(None);
    };
    if !skills.has_skill(&name) {
        return Err(RecipeError::UnknownCommand(name));
    }
    match command_text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => {
            let rest = PromptSource {
                append: prompt.append.clone(),
                ..PromptSource::default()
            };
            let mut rendered = recipe::render(kind, &rest, vars, skills, before_context)?;
            let wrapped = super::xml::block_with_attrs(
                "command_instructions",
                &[("name", &format!("/{name}"))],
                text,
            );
            rendered.text = format!(
                "The recipe sends Claude Code's `/{name}` command, and this agent cannot run \
                 slash commands. This is that command's text: follow it.\n\n{wrapped}\n\n{}",
                rendered.text
            );
            Ok(Some(rendered))
        }
        None => {
            let brief = PromptSource {
                builtin: Some(fallback.into()),
                append: prompt.append.clone(),
                ..PromptSource::default()
            };
            let mut rendered = recipe::render(kind, &brief, vars, skills, before_context)?;
            rendered.text = format!(
                "The recipe sends Claude Code's `/{name}` command, and this agent cannot run \
                 slash commands. Work by the brief below, with what `/{name}` covers as your \
                 focus.\n\n{}",
                rendered.text
            );
            Ok(Some(rendered))
        }
    }
}

/// Review member `member`'s first message for an agent without slash
/// commands (see the module docs); `None` unless its prompt is a command.
pub fn render_member_prompt_without_commands(
    role: &ResolvedRole,
    member: usize,
    vars: &PromptVars,
    skills: &dyn SkillLookup,
    command_text: Option<&str>,
) -> Result<Option<ResolvedPrompt>, RecipeError> {
    render_without_commands(
        role.kind,
        &recipe::member_prompt(role, member),
        "reviewer",
        vars,
        skills,
        None,
        command_text,
    )
}

/// The merge run's first message for an agent without slash commands;
/// `None` unless the merge prompt is a command.
pub fn render_merge_prompt_without_commands(
    role: &ResolvedRole,
    vars: &PromptVars,
    reports: &[String],
    skills: &dyn SkillLookup,
    command_text: Option<&str>,
) -> Result<Option<ResolvedPrompt>, RecipeError> {
    let Some(prompt) = role
        .merge
        .as_ref()
        .map(|m| &m.prompt)
        .filter(|p| recipe::has_main_source(p))
    else {
        return Ok(None);
    };
    render_without_commands(
        RoleKind::MergeReview,
        prompt,
        "merge-reviews",
        vars,
        skills,
        Some(recipe::reports_section(reports)),
        command_text,
    )
}

/// The command the merge run's prompt names, if it is a command prompt.
pub fn merge_command(role: &ResolvedRole) -> Option<String> {
    role.merge.as_ref().and_then(|m| command_name(&m.prompt))
}

/// Warnings for review roles whose reviewers or merge run are sent a
/// slash command while their agent's harness cannot run one.
/// `lacks_commands` resolves an agent (backend and model, the default when
/// unset) to whether its harness lacks slash commands.
pub fn check_command_prompts_native(
    recipe: &Recipe,
    lacks_commands: &dyn Fn(&RecipeAgent) -> bool,
) -> Vec<RecipeIssue> {
    let mut issues = Vec::new();
    for entry in recipe.roles.iter().filter(|r| r.kind == RoleKind::Review) {
        let Ok(role) = recipe::resolve_role(recipe, &entry.id) else {
            continue;
        };
        for (i, agent) in role.agents.iter().enumerate() {
            if let Some(name) = command_name(&recipe::member_prompt(&role, i))
                && lacks_commands(agent)
            {
                issues.push(RecipeIssue::CommandPromptNotNative {
                    role: entry.id.clone(),
                    reviewer: Some(i),
                    name,
                });
            }
        }
        if let (Some(name), Some(merge)) = (merge_command(&role), role.merge.as_ref())
            && lacks_commands(&merge.agent)
        {
            issues.push(RecipeIssue::CommandPromptNotNative {
                role: entry.id.clone(),
                reviewer: None,
                name,
            });
        }
    }
    issues
}

#[cfg(test)]
#[path = "command_prompts_tests.rs"]
mod tests;
