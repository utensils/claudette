//! Which model a Claude subagent runs on, and which rule chose it.
//!
//! Claude Code picks a subagent's model in this order: the `model` field of
//! the `Agent` tool call, then the `model` in the agent definition's
//! frontmatter, then the parent session's model. `inherit` (or an empty
//! value) at either of the first two steps means "fall through". The UI shows
//! the source so a reader can tell a deliberate choice from an inherited one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How long a running agent may go without emitting any event before the UI
/// calls it quiet. One constant so stall detection elsewhere (the software
/// factory) can use the same number. Mirrored by `AGENT_QUIET_THRESHOLD_MS`
/// in `src/ui/src/utils/agentSilence.ts`, which a test keeps in step.
pub const AGENT_QUIET_THRESHOLD_SECS: u64 = 60;

/// Which rule chose a subagent's model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentModelSource {
    /// The `Agent` tool call's `model` field.
    Input,
    /// The agent definition's frontmatter `model` (project, user or plugin
    /// agent file, or a built-in agent's own default).
    Definition,
    /// Inherited from the parent session.
    Parent,
    /// Reported by a native provider (Codex) for its own worker.
    Provider,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedSubagentModel {
    pub model: String,
    pub source: SubagentModelSource,
}

/// A model value that actually picks a model: not empty, not `inherit`.
fn chosen(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("inherit"))
}

/// Apply Claude Code's order. `None` when nothing names a model (no input,
/// no definition model and no known parent model).
pub fn resolve_subagent_model(
    input_model: Option<&str>,
    definition_model: Option<&str>,
    parent_model: Option<&str>,
) -> Option<ResolvedSubagentModel> {
    let pick = |model: &str, source| ResolvedSubagentModel {
        model: model.to_owned(),
        source,
    };
    chosen(input_model)
        .map(|m| pick(m, SubagentModelSource::Input))
        .or_else(|| chosen(definition_model).map(|m| pick(m, SubagentModelSource::Definition)))
        .or_else(|| chosen(parent_model).map(|m| pick(m, SubagentModelSource::Parent)))
}

/// Where agent definition files live, in Claude Code's precedence order.
#[derive(Debug, Clone, Default)]
pub struct AgentDefinitionRoots {
    /// `<worktree>/.claude/agents`.
    pub project: Option<PathBuf>,
    /// `<claude config dir>/agents`.
    pub user: Option<PathBuf>,
}

impl AgentDefinitionRoots {
    pub fn for_worktree(worktree: Option<&Path>, claude_config_dir: Option<&Path>) -> Self {
        Self {
            project: worktree.map(|w| w.join(".claude").join("agents")),
            user: claude_config_dir.map(|c| c.join("agents")),
        }
    }
}

/// The frontmatter `model` of the agent definition named `subagent_type`.
///
/// A plain name (`reviewer`) is looked up in the project agents, then the
/// user agents. A plugin agent (`plugin:agent`) is looked up in that
/// plugin's `agents/` directory, found through `plugin_dir`. Returns `None`
/// for built-in agents (no file), a missing definition, or a definition
/// without a `model` line; `inherit` is returned as written and treated as
/// "fall through" by [`resolve_subagent_model`].
pub fn agent_definition_model(
    subagent_type: &str,
    roots: &AgentDefinitionRoots,
    plugin_dir: impl Fn(&str) -> Option<PathBuf>,
) -> Option<String> {
    let subagent_type = subagent_type.trim();
    if subagent_type.is_empty() {
        return None;
    }
    if let Some((plugin, agent)) = subagent_type.split_once(':') {
        let dir = plugin_dir(plugin)?.join("agents");
        return find_definition(&dir, agent).and_then(|d| d.model);
    }
    [roots.project.as_deref(), roots.user.as_deref()]
        .into_iter()
        .flatten()
        .find_map(|dir| find_definition(dir, subagent_type))
        .and_then(|d| d.model)
}

/// Resolve a Claude subagent's model on this machine: the tool input, the
/// agent definition found from `worktree` (project agents), the Claude
/// config dir (user agents) and installed plugins, then the parent model.
/// A workspace whose worktree is not on this machine resolves without its
/// project agents.
pub fn resolve_for_worktree(
    worktree: Option<&Path>,
    subagent_type: Option<&str>,
    input_model: Option<&str>,
    parent_model: Option<&str>,
) -> Option<ResolvedSubagentModel> {
    // Only read definition files when the input does not already decide.
    let definition = if chosen(input_model).is_none() {
        let config = crate::plugin::claude_config_dir();
        let roots = AgentDefinitionRoots::for_worktree(worktree, Some(&config));
        subagent_type.and_then(|t| {
            agent_definition_model(t, &roots, |plugin| {
                crate::plugin::plugin_install_dir(plugin, worktree)
            })
        })
    } else {
        None
    };
    resolve_subagent_model(input_model, definition.as_deref(), parent_model)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Definition {
    name: Option<String>,
    model: Option<String>,
}

/// Agent files may sit in subfolders; Claude Code matches on the
/// frontmatter `name`, and the file stem stands in when there is none.
fn find_definition(dir: &Path, name: &str) -> Option<Definition> {
    fn walk(dir: &Path, name: &str, depth: usize) -> Option<Definition> {
        let mut entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        let mut subdirs = Vec::new();
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                subdirs.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(contents) = std::fs::read_to_string(&path) else {
                continue;
            };
            let definition = parse_frontmatter(&contents);
            let stem = path.file_stem().and_then(|s| s.to_str());
            if definition.name.as_deref().or(stem) == Some(name) {
                return Some(definition);
            }
        }
        if depth == 0 {
            return None;
        }
        subdirs.iter().find_map(|d| walk(d, name, depth - 1))
    }
    walk(dir, name, 3)
}

/// Read `name` and `model` from a leading `---` YAML block. Only flat
/// `key: value` lines matter here, so this avoids a YAML dependency.
fn parse_frontmatter(contents: &str) -> Definition {
    let mut lines = contents.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Definition::default();
    }
    let mut definition = Definition::default();
    for line in lines {
        if line.trim_end() == "---" {
            break;
        }
        // Only top-level YAML keys belong here; indented lines (multiline
        // descriptions or nested blocks) must not overwrite `name`/`model`.
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'').trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "name" => definition.name = Some(value.to_owned()),
            "model" => definition.model = Some(value.to_owned()),
            _ => {}
        }
    }
    definition
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, contents: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn input_model_wins_over_definition_and_parent() {
        let r = resolve_subagent_model(Some("haiku"), Some("sonnet"), Some("opus")).unwrap();
        assert_eq!(r.model, "haiku");
        assert_eq!(r.source, SubagentModelSource::Input);
    }

    #[test]
    fn definition_model_wins_over_parent_when_input_has_none() {
        let r = resolve_subagent_model(None, Some("sonnet"), Some("opus")).unwrap();
        assert_eq!(r.model, "sonnet");
        assert_eq!(r.source, SubagentModelSource::Definition);
    }

    #[test]
    fn inherit_and_empty_fall_through_to_the_parent() {
        let r = resolve_subagent_model(Some("inherit"), Some(" "), Some("opus")).unwrap();
        assert_eq!(r.model, "opus");
        assert_eq!(r.source, SubagentModelSource::Parent);
        let r =
            resolve_subagent_model(Some(""), Some("Inherit"), Some("claude-fable-5-2")).unwrap();
        assert_eq!(r.source, SubagentModelSource::Parent);
    }

    #[test]
    fn nothing_known_resolves_to_none() {
        assert_eq!(resolve_subagent_model(None, Some("inherit"), None), None);
    }

    #[test]
    fn project_definition_shadows_the_user_definition() {
        let project = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        write(
            project.path(),
            ".claude/agents/reviewer.md",
            "---\nname: reviewer\nmodel: haiku\n---\nReview.",
        );
        write(
            config.path(),
            "agents/reviewer.md",
            "---\nname: reviewer\nmodel: opus\n---\n",
        );
        let roots = AgentDefinitionRoots::for_worktree(Some(project.path()), Some(config.path()));
        assert_eq!(
            agent_definition_model("reviewer", &roots, |_| None).as_deref(),
            Some("haiku")
        );
    }

    #[test]
    fn definitions_match_on_frontmatter_name_in_subfolders_and_quotes_are_stripped() {
        let config = tempfile::tempdir().unwrap();
        write(
            config.path(),
            "agents/team/any-file.md",
            "---\nname: \"db-expert\"\ndescription: x: y\nmodel: 'sonnet'\n---\n",
        );
        let roots = AgentDefinitionRoots::for_worktree(None, Some(config.path()));
        assert_eq!(
            agent_definition_model("db-expert", &roots, |_| None).as_deref(),
            Some("sonnet")
        );
    }

    #[test]
    fn plugin_agents_are_found_in_the_plugin_install_dir() {
        let plugin = tempfile::tempdir().unwrap();
        write(
            plugin.path(),
            "agents/code-reviewer.md",
            "---\nname: code-reviewer\nmodel: opus\n---\n",
        );
        let roots = AgentDefinitionRoots::default();
        let dir = plugin.path().to_path_buf();
        let found = agent_definition_model("pr-review-toolkit:code-reviewer", &roots, |name| {
            (name == "pr-review-toolkit").then(|| dir.clone())
        });
        assert_eq!(found.as_deref(), Some("opus"));
    }

    #[test]
    fn built_in_or_modelless_definitions_give_no_model() {
        let config = tempfile::tempdir().unwrap();
        write(config.path(), "agents/plain.md", "---\nname: plain\n---\n");
        write(config.path(), "agents/nofront.md", "model: opus\n");
        let roots = AgentDefinitionRoots::for_worktree(None, Some(config.path()));
        assert_eq!(agent_definition_model("plain", &roots, |_| None), None);
        assert_eq!(agent_definition_model("nofront", &roots, |_| None), None);
        assert_eq!(agent_definition_model("Explore", &roots, |_| None), None);
    }

    #[test]
    fn frontmatter_ignores_indented_lines_in_multiline_blocks() {
        let config = tempfile::tempdir().unwrap();
        write(
            config.path(),
            "agents/reviewer.md",
            "---\nname: reviewer\nmodel: haiku\ndescription: |\n  name: wrong\n  model: opus\n---\n",
        );
        let roots = AgentDefinitionRoots::for_worktree(None, Some(config.path()));
        assert_eq!(
            agent_definition_model("reviewer", &roots, |_| None).as_deref(),
            Some("haiku")
        );
    }
}
