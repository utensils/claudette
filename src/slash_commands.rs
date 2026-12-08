use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;
use serde::Serialize;

/// Kind of native slash command. Only set for entries produced by the native
/// registry; file-based commands (user/project/plugin) leave this as `None`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NativeKind {
    /// Mutates local UI state without contacting the agent.
    LocalAction,
    /// Opens a settings route/panel.
    SettingsRoute,
    /// Expands into seeded prompt text that then flows through the agent pipeline.
    PromptExpansion,
    /// Dispatched per backend — the frontend resolves the active harness and
    /// either short-circuits locally (e.g. Pi has no native compaction) or
    /// falls through to the normal send pipeline with the literal slash text
    /// for the harness to intercept (Claude CLI, Codex app-server).
    HarnessAction,
}

/// A discovered slash command or skill.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    /// Where the command was found: "builtin", "user", "project", or "plugin".
    pub source: String,
    /// Alternative names that resolve to this same canonical command.
    /// Always empty for file-based entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Short hint describing the expected argument shape, e.g. `[add|remove] <source>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    /// Native command kind. `None` for file-based commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NativeKind>,
}

impl SlashCommand {
    fn file_based(name: String, description: String, source: &str) -> Self {
        SlashCommand {
            name,
            description,
            source: source.to_string(),
            aliases: Vec::new(),
            argument_hint: None,
            kind: None,
        }
    }
}

/// Built-in Antigravity slash commands surfaced before an ACP subprocess has
/// spawned and sent its live `available_commands_update`.
pub fn antigravity_builtin_slash_commands() -> Vec<crate::agent::AcpSlashCommand> {
    const BUILTINS: &[(&str, &str)] = &[
        (
            "goal",
            "Run until the specified goal is completely finished.",
        ),
        (
            "schedule",
            "Run an instruction on a recurring schedule or as a one-time timer.",
        ),
        ("browser", "Invoke a browser agent for web tasks."),
        ("grill-me", "Interview me to align on a plan."),
        (
            "teamwork",
            "Invoke a team of agents to autonomously tackle large projects.",
        ),
        (
            "learn",
            "Reflect on recent successes or corrections to capture reusable skills or rules.",
        ),
        (
            "boost",
            "Invoke the Boost multi-agent orchestrator for complex tasks.",
        ),
        (
            "swarm",
            "Run parallel agents collaborating through a shared message board.",
        ),
    ];
    BUILTINS
        .iter()
        .map(|(name, desc)| crate::agent::AcpSlashCommand {
            name: (*name).to_string(),
            description: (*desc).to_string(),
            input_hint: None,
        })
        .collect()
}

/// Merge dynamically advertised ACP slash commands into `commands`, skipping
/// any command name or alias already registered (so native Claudette commands
/// like `/compact` and `/plan` keep their local handlers without duplicates).
pub fn merge_acp_slash_commands(
    commands: &mut Vec<SlashCommand>,
    acp_commands: &[crate::agent::AcpSlashCommand],
    source_label: &str,
) {
    let mut existing: std::collections::HashSet<String> = std::collections::HashSet::new();
    for cmd in commands.iter() {
        existing.insert(cmd.name.to_ascii_lowercase());
        for alias in &cmd.aliases {
            existing.insert(alias.to_ascii_lowercase());
        }
    }
    for acp in acp_commands {
        let name = acp.name.trim().trim_start_matches('/');
        if name.is_empty() || !existing.insert(name.to_ascii_lowercase()) {
            continue;
        }
        commands.push(SlashCommand {
            name: name.to_string(),
            description: acp.description.clone(),
            source: source_label.to_string(),
            aliases: Vec::new(),
            argument_hint: acp.input_hint.clone(),
            kind: None,
        });
    }
}

/// Build the registry of native slash commands.
///
/// Each entry is fully described here (canonical name, aliases, argument hint, kind).
/// The matching frontend `NATIVE_HANDLERS` table binds handler functions to these
/// canonical names.
pub fn native_command_registry() -> Vec<SlashCommand> {
    let mut commands = vec![
        SlashCommand {
            name: "plugin".to_string(),
            description: "Browse and manage Claude Code plugins in settings".to_string(),
            source: "builtin".to_string(),
            aliases: vec!["plugins".to_string()],
            argument_hint: Some(
                "[install|enable|disable|uninstall|update|manage|browse|marketplace …]".to_string(),
            ),
            kind: Some(NativeKind::SettingsRoute),
        },
        SlashCommand {
            name: "marketplace".to_string(),
            description: "Manage Claude Code plugin marketplaces in settings".to_string(),
            source: "builtin".to_string(),
            aliases: Vec::new(),
            argument_hint: Some("[add|remove|update] <source>".to_string()),
            kind: Some(NativeKind::SettingsRoute),
        },
    ];
    commands.push(SlashCommand {
        name: "review".to_string(),
        description: "Seed a code review of the current branch against its base".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[extra focus areas]".to_string()),
        kind: Some(NativeKind::PromptExpansion),
    });
    commands.push(SlashCommand {
        name: "security-review".to_string(),
        description: "Seed a security-focused review of the current branch".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[extra focus areas]".to_string()),
        kind: Some(NativeKind::PromptExpansion),
    });
    commands.push(SlashCommand {
        name: "pr-comments".to_string(),
        description: "Summarize PR comments for the current branch".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[PR number or extra guidance]".to_string()),
        kind: Some(NativeKind::PromptExpansion),
    });
    commands.push(SlashCommand {
        name: "config".to_string(),
        description: "Open Claudette settings".to_string(),
        source: "builtin".to_string(),
        aliases: vec!["configure".to_string()],
        argument_hint: Some(
            "[general|models|usage|appearance|notifications|git|plugins|experimental]".to_string(),
        ),
        kind: Some(NativeKind::SettingsRoute),
    });
    commands.push(SlashCommand {
        name: "usage".to_string(),
        description: "Open the usage panel".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::SettingsRoute),
    });
    commands.push(SlashCommand {
        name: "extra-usage".to_string(),
        description: "Manage extra usage on claude.ai".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::SettingsRoute),
    });
    commands.push(SlashCommand {
        name: "login".to_string(),
        description: "Start sign-in for the active model provider".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "release-notes".to_string(),
        description: "Open Claudette release notes".to_string(),
        source: "builtin".to_string(),
        aliases: vec!["changelog".to_string()],
        argument_hint: None,
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "version".to_string(),
        description: "Show the current Claudette version".to_string(),
        source: "builtin".to_string(),
        aliases: vec!["about".to_string()],
        argument_hint: None,
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "clear".to_string(),
        description: "Clear the current workspace conversation".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "compact".to_string(),
        description: "Compact the conversation context".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::HarnessAction),
    });
    commands.push(SlashCommand {
        name: "plan".to_string(),
        description: "Show, toggle, or open the current plan".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[on|off|toggle|open]".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "model".to_string(),
        description: "Show or change the workspace model".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[<model>]".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "permissions".to_string(),
        description: "Show or change the workspace permission mode".to_string(),
        source: "builtin".to_string(),
        aliases: vec!["allowed-tools".to_string()],
        argument_hint: Some("[readonly|standard|full]".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "status".to_string(),
        description: "Show a summary of the current workspace".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "help".to_string(),
        description: "List available slash commands".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "init".to_string(),
        description: "Bootstrap repo guidance (CLAUDE.md) via the agent".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[extra guidance]".to_string()),
        kind: Some(NativeKind::PromptExpansion),
    });
    commands.push(SlashCommand {
        name: "loop".to_string(),
        description: "Schedule a recurring cron routine on this chat session".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("<interval> <prompt>".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "schedule".to_string(),
        description: "Schedule a one-shot wakeup on this chat session".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[<when>] [<prompt>]".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "add-dir".to_string(),
        description: "Add or manage extra directories in this session's context".to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[<path>|list|remove <path>|clear]".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands.push(SlashCommand {
        name: "factory".to_string(),
        description: "Set up a factory with this goal. The chat comes along as context."
            .to_string(),
        source: "builtin".to_string(),
        aliases: Vec::new(),
        argument_hint: Some("[goal | status]".to_string()),
        kind: Some(NativeKind::LocalAction),
    });
    commands
}

/// Resolve an input token (command name without the leading `/`) against the native registry,
/// matching canonical names and aliases case-insensitively.
pub fn resolve_native<'a>(token: &str, natives: &'a [SlashCommand]) -> Option<&'a SlashCommand> {
    let needle = token.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }
    natives.iter().find(|cmd| {
        cmd.name.to_ascii_lowercase() == needle
            || cmd
                .aliases
                .iter()
                .any(|alias| alias.to_ascii_lowercase() == needle)
    })
}

/// Project skill directories, lowest priority first: a skill in
/// `.claude/skills` replaces one of the same name in `.agents/skills`.
const PROJECT_SKILL_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];

/// Discover all available slash commands by scanning known Claude Code directories.
///
/// Commands are deduplicated by name with priority: builtin > project > user > plugin.
pub fn discover_slash_commands(project_path: Option<&Path>) -> Vec<SlashCommand> {
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return Vec::new(),
    };
    let plugin_paths = crate::plugin::enabled_plugin_install_paths(project_path);
    discover_slash_commands_in(&home.join(".claude"), &plugin_paths, project_path)
}

/// [`discover_slash_commands`] with the user's `~/.claude` directory and the
/// enabled plugins' install paths supplied, so tests need not touch the real
/// home directory.
fn discover_slash_commands_in(
    claude_dir: &Path,
    plugin_paths: &[std::path::PathBuf],
    project_path: Option<&Path>,
) -> Vec<SlashCommand> {
    let mut commands: Vec<SlashCommand> = Vec::new();

    // Plugin commands and skills (lowest priority — collected first, deduped later).
    for install_path in plugin_paths {
        collect_plugin_commands(install_path, &mut commands);
    }

    // User-level commands and skills (medium priority).
    collect_commands_from_dir(&claude_dir.join("commands"), "user", &mut commands);
    collect_skills_from_dir(&claude_dir.join("skills"), "user", &mut commands);

    // Project-level skills, then commands (highest priority). A project
    // command beats a project skill of the same name, and `.claude/skills`
    // beats `.agents/skills`. A project skill never takes a native command's
    // name or alias (project commands still may, as before).
    if let Some(project) = project_path {
        let mut skills = Vec::new();
        for dir in PROJECT_SKILL_DIRS {
            collect_skills_from_dir(&project.join(dir), "project", &mut skills);
        }
        let natives = native_command_registry();
        skills.retain(|skill| resolve_native(&skill.name, &natives).is_none());
        for skill in skills {
            upsert_command(&mut commands, skill);
        }
        collect_commands_from_dir(&project.join(".claude/commands"), "project", &mut commands);
    }

    // Native app commands must always win.
    collect_native_commands(&mut commands);

    // Sort by name for consistent ordering.
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginManifestFile {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    commands: Option<serde_json::Value>,
    #[serde(default)]
    skills: Option<serde_json::Value>,
}

#[derive(Debug)]
struct PluginCommandSpec {
    base_dir: std::path::PathBuf,
    path: std::path::PathBuf,
    explicit_name: Option<String>,
    explicit_description: Option<String>,
}

/// Native command names that always win against file-based commands.
///
/// `plugin`/`marketplace` control plugin management and cannot be shadowed —
/// their aliases are also reserved so the picker never exposes an unreachable
/// duplicate. `factory` is reserved too: the owner's `/factory` is how a
/// person starts a factory from a chat (and clears a declined proposal),
/// so no file-based command may take it. Other native commands (`config`, `usage`, `version`, `review`, …)
/// use plausible names that users may already have defined as local markdown
/// commands, so they yield to file-based entries when a collision exists.
fn is_reserved_native_name(name: &str) -> bool {
    matches!(
        name,
        "plugin" | "plugins" | "marketplace" | "login" | "factory"
    )
}

fn collect_native_commands(commands: &mut Vec<SlashCommand>) {
    let natives = native_command_registry();
    // For reserved natives (plugin/marketplace), drop any file-based command
    // whose name collides with the native canonical name or alias: the native
    // registry owns those slots outright.
    commands.retain(|cmd| !is_reserved_native_name(&cmd.name.to_ascii_lowercase()));
    for native in natives {
        let lowered = native.name.to_ascii_lowercase();
        if !is_reserved_native_name(&lowered)
            && commands.iter().any(|existing| {
                existing.name.eq_ignore_ascii_case(&native.name)
                    && matches!(existing.source.as_str(), "user" | "project")
            })
        {
            // A user/project markdown command already owns this slot; the
            // native is non-reserved, so let the custom command win. Plugin
            // commands do NOT get this precedence — only humans editing
            // `.claude/commands/*.md` should be able to override built-ins.
            continue;
        }
        upsert_command(commands, native);
    }
}

/// Scan a directory of `*.md` command files.
fn collect_commands_from_dir(dir: &Path, source: &str, commands: &mut Vec<SlashCommand>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "md")
            && let Some(cmd) = parse_command_file(&path, source)
        {
            upsert_command(commands, cmd);
        }
    }
}

/// Scan a directory of skill subdirectories, each containing `SKILL.md`.
fn collect_skills_from_dir(dir: &Path, source: &str, commands: &mut Vec<SlashCommand>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let skill_file = entry.path().join("SKILL.md");
        if skill_file.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Ok(contents) = std::fs::read_to_string(&skill_file) {
                let description = parse_description(&contents);
                upsert_command(
                    commands,
                    SlashCommand::file_based(name, description, source),
                );
            }
        }
    }
}

fn collect_plugin_commands(install_path: &Path, commands: &mut Vec<SlashCommand>) {
    let manifest = load_plugin_manifest(install_path);
    let plugin_name = manifest
        .as_ref()
        .and_then(|manifest| manifest.name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| {
            install_path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "plugin".to_string())
        });

    let mut command_specs = Vec::new();
    let default_commands_dir = install_path.join("commands");
    if default_commands_dir.exists() {
        command_specs.push(PluginCommandSpec {
            base_dir: default_commands_dir.clone(),
            path: default_commands_dir,
            explicit_name: None,
            explicit_description: None,
        });
    }
    if let Some(manifest) = manifest.as_ref() {
        command_specs.extend(parse_manifest_command_specs(install_path, manifest));
    }
    for spec in command_specs {
        collect_plugin_command_path(
            &plugin_name,
            &spec.base_dir,
            &spec.path,
            spec.explicit_name.as_deref(),
            spec.explicit_description.as_deref(),
            commands,
        );
    }

    let mut skill_paths = Vec::new();
    let default_skills_dir = install_path.join("skills");
    if default_skills_dir.exists() {
        skill_paths.push((default_skills_dir.clone(), default_skills_dir));
    }
    if let Some(manifest) = manifest.as_ref() {
        skill_paths.extend(parse_manifest_skill_paths(install_path, manifest));
    }
    for (base_dir, path) in skill_paths {
        collect_plugin_skill_path(&plugin_name, &base_dir, &path, commands);
    }
}

fn load_plugin_manifest(install_path: &Path) -> Option<PluginManifestFile> {
    for path in crate::plugin::plugin_manifest_candidate_paths(install_path) {
        if let Ok(contents) = std::fs::read_to_string(&path)
            && let Ok(manifest) = serde_json::from_str::<PluginManifestFile>(&contents)
        {
            return Some(manifest);
        }
    }
    None
}

fn parse_manifest_command_specs(
    install_path: &Path,
    manifest: &PluginManifestFile,
) -> Vec<PluginCommandSpec> {
    match manifest.commands.as_ref() {
        Some(serde_json::Value::String(path)) => vec![PluginCommandSpec {
            base_dir: install_path.to_path_buf(),
            path: resolve_plugin_relative_path(install_path, path),
            explicit_name: None,
            explicit_description: None,
        }],
        Some(serde_json::Value::Array(values)) => values
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(|path| PluginCommandSpec {
                base_dir: install_path.to_path_buf(),
                path: resolve_plugin_relative_path(install_path, path),
                explicit_name: None,
                explicit_description: None,
            })
            .collect(),
        Some(serde_json::Value::Object(entries)) => entries
            .iter()
            .filter_map(|(name, value)| {
                let value = value.as_object()?;
                let source = value.get("source")?.as_str()?;
                let description = value
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    .map(ToOwned::to_owned);
                Some(PluginCommandSpec {
                    base_dir: install_path.to_path_buf(),
                    path: resolve_plugin_relative_path(install_path, source),
                    explicit_name: Some(name.clone()),
                    explicit_description: description,
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_manifest_skill_paths(
    install_path: &Path,
    manifest: &PluginManifestFile,
) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
    match manifest.skills.as_ref() {
        Some(serde_json::Value::String(path)) => vec![(
            install_path.to_path_buf(),
            resolve_plugin_relative_path(install_path, path),
        )],
        Some(serde_json::Value::Array(values)) => values
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(|path| {
                (
                    install_path.to_path_buf(),
                    resolve_plugin_relative_path(install_path, path),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn resolve_plugin_relative_path(install_path: &Path, raw_path: &str) -> std::path::PathBuf {
    let trimmed = raw_path.strip_prefix("./").unwrap_or(raw_path);
    install_path.join(trimmed)
}

fn collect_plugin_command_path(
    plugin_name: &str,
    base_dir: &Path,
    path: &Path,
    explicit_name: Option<&str>,
    explicit_description: Option<&str>,
    commands: &mut Vec<SlashCommand>,
) {
    if path.is_file() {
        if path.extension().is_some_and(|ext| ext == "md")
            && let Some(mut command) = parse_command_file(path, "plugin")
        {
            command.name = explicit_name
                .map(|name| format!("{plugin_name}:{name}"))
                .unwrap_or_else(|| plugin_markdown_name(plugin_name, base_dir, path));
            if let Some(description) = explicit_description {
                command.description = description.to_string();
            }
            upsert_command(commands, command);
        }
        return;
    }

    if !path.is_dir() {
        return;
    }

    let skill_file = path.join("SKILL.md");
    if skill_file.is_file() {
        if let Ok(contents) = std::fs::read_to_string(&skill_file) {
            let description = explicit_description
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| parse_description(&contents));
            let name = explicit_name
                .map(|name| format!("{plugin_name}:{name}"))
                .unwrap_or_else(|| plugin_skill_name(plugin_name, base_dir, path));
            upsert_command(
                commands,
                SlashCommand::file_based(name, description, "plugin"),
            );
        }
        return;
    }

    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        collect_plugin_command_path(plugin_name, base_dir, &entry.path(), None, None, commands);
    }
}

fn collect_plugin_skill_path(
    plugin_name: &str,
    base_dir: &Path,
    path: &Path,
    commands: &mut Vec<SlashCommand>,
) {
    if !path.exists() {
        return;
    }
    collect_plugin_command_path(plugin_name, base_dir, path, None, None, commands);
}

fn plugin_markdown_name(plugin_name: &str, base_dir: &Path, file_path: &Path) -> String {
    let relative = file_path
        .strip_prefix(base_dir)
        .unwrap_or(file_path)
        .to_path_buf();
    let mut components: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    let filename = components
        .pop()
        .unwrap_or_else(|| "command.md".to_string())
        .trim_end_matches(".md")
        .to_string();
    let mut parts = vec![plugin_name.to_string()];
    parts.extend(components);
    parts.push(filename);
    parts.join(":")
}

fn plugin_skill_name(plugin_name: &str, base_dir: &Path, skill_dir: &Path) -> String {
    let relative = skill_dir
        .strip_prefix(base_dir)
        .unwrap_or(skill_dir)
        .to_path_buf();
    let components: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    let mut parts = vec![plugin_name.to_string()];
    parts.extend(components);
    parts.join(":")
}

/// Parse a `.md` command file into a `SlashCommand`.
fn parse_command_file(path: &Path, source: &str) -> Option<SlashCommand> {
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let contents = std::fs::read_to_string(path).ok()?;
    let description = parse_description(&contents);
    Some(SlashCommand::file_based(name, description, source))
}

/// Extract a description from file contents.
///
/// Checks for YAML frontmatter `description:` field first, then falls back
/// to the first non-empty line of the body.
fn parse_description(contents: &str) -> String {
    if contents.starts_with("---\n") || contents.starts_with("---\r\n") {
        // Find the closing `---`.
        if let Some(end) = contents[3..].find("\n---") {
            let frontmatter = &contents[3..3 + end];
            for line in frontmatter.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("description:") {
                    let desc = rest.trim().trim_matches('"').trim_matches('\'');
                    if !desc.is_empty() {
                        return desc.to_string();
                    }
                }
            }
        }
    }

    // Fallback: first non-empty line of the file body (skip frontmatter if present).
    let body = skip_frontmatter(contents);
    for line in body.lines() {
        let trimmed = line.trim().trim_start_matches('#').trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    String::new()
}

/// Skip YAML frontmatter if present, returning the body text.
fn skip_frontmatter(contents: &str) -> &str {
    if (contents.starts_with("---\n") || contents.starts_with("---\r\n"))
        && let Some(end) = contents[3..].find("\n---")
    {
        let after = 3 + end + 4; // skip past "\n---"
        if after < contents.len() {
            return &contents[after..];
        }
        return "";
    }
    contents
}

/// Re-sort commands by usage frequency (descending), with unused commands sorted alphabetically.
pub fn sort_commands_by_usage(commands: &mut [SlashCommand], usage: &HashMap<String, i64>) {
    commands.sort_by(|a, b| {
        let count_a = usage.get(&a.name).copied().unwrap_or(0);
        let count_b = usage.get(&b.name).copied().unwrap_or(0);
        count_b.cmp(&count_a).then_with(|| a.name.cmp(&b.name))
    });
}

/// Insert or replace a command by name (higher priority sources replace lower).
fn upsert_command(commands: &mut Vec<SlashCommand>, cmd: SlashCommand) {
    if let Some(existing) = commands.iter_mut().find(|c| c.name == cmd.name) {
        *existing = cmd;
    } else {
        commands.push(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_parse_description_with_frontmatter() {
        let contents =
            "---\ndescription: Create a git commit\nallowed-tools: Bash\n---\n\nBody text";
        assert_eq!(parse_description(contents), "Create a git commit");
    }

    #[test]
    fn test_parse_description_quoted_frontmatter() {
        let contents = "---\ndescription: \"Build apps with Claude API\"\n---\n\nBody";
        assert_eq!(parse_description(contents), "Build apps with Claude API");
    }

    #[test]
    fn test_parse_description_no_frontmatter() {
        let contents = "Review all uncommitted changes and create a commit.\n\n## Steps\n...";
        assert_eq!(
            parse_description(contents),
            "Review all uncommitted changes and create a commit."
        );
    }

    #[test]
    fn test_parse_description_heading_first_line() {
        let contents = "# My Command\n\nDoes stuff.";
        assert_eq!(parse_description(contents), "My Command");
    }

    #[test]
    fn test_parse_description_empty() {
        assert_eq!(parse_description(""), String::new());
    }

    #[test]
    fn test_discover_from_temp_dirs() {
        let home = tempfile::tempdir().unwrap();
        let claude_dir = home.path().join(".claude");

        // Create user commands.
        let cmds_dir = claude_dir.join("commands");
        fs::create_dir_all(&cmds_dir).unwrap();
        fs::write(
            cmds_dir.join("my-cmd.md"),
            "---\ndescription: My custom command\n---\n",
        )
        .unwrap();

        // Create user skill.
        let skill_dir = claude_dir.join("skills/my-skill");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: my-skill\ndescription: A test skill\n---\n",
        )
        .unwrap();

        // We can't easily override home_dir, so test the helper functions directly.
        let mut commands = Vec::new();
        collect_commands_from_dir(&cmds_dir, "user", &mut commands);
        collect_skills_from_dir(&claude_dir.join("skills"), "user", &mut commands);

        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].name, "my-cmd");
        assert_eq!(commands[0].description, "My custom command");
        assert_eq!(commands[0].source, "user");
        assert_eq!(commands[1].name, "my-skill");
        assert_eq!(commands[1].description, "A test skill");
    }

    #[test]
    fn test_upsert_replaces_by_name() {
        let mut commands = vec![SlashCommand::file_based(
            "commit".into(),
            "Plugin commit".into(),
            "plugin",
        )];

        upsert_command(
            &mut commands,
            SlashCommand::file_based("commit".into(), "User commit".into(), "user"),
        );

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].description, "User commit");
        assert_eq!(commands[0].source, "user");
    }

    #[test]
    fn test_collect_native_commands_injects_plugin_and_marketplace() {
        let mut commands = Vec::new();
        collect_native_commands(&mut commands);
        let names: Vec<_> = commands.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"plugin"));
        assert!(names.contains(&"marketplace"));
        let plugin = commands.iter().find(|c| c.name == "plugin").unwrap();
        assert_eq!(plugin.source, "builtin");
        assert_eq!(plugin.aliases, vec!["plugins".to_string()]);
        assert_eq!(plugin.kind, Some(NativeKind::SettingsRoute));
        assert!(plugin.argument_hint.is_some());
    }

    #[test]
    fn test_collect_native_commands_includes_plugin_entries_unconditionally() {
        let mut commands = Vec::new();
        collect_native_commands(&mut commands);
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"plugin"));
        assert!(names.contains(&"marketplace"));
        // Review workflow entries are always present too.
        assert!(names.contains(&"review"));
        assert!(names.contains(&"security-review"));
        assert!(names.contains(&"pr-comments"));
        // Non-plugin native settings/version commands are still registered.
        assert!(names.contains(&"config"));
        assert!(names.contains(&"usage"));
        assert!(names.contains(&"login"));
        assert!(names.contains(&"extra-usage"));
        assert!(names.contains(&"release-notes"));
        assert!(names.contains(&"version"));
        // Workspace-control commands are unconditional too.
        assert!(names.contains(&"clear"));
        assert!(names.contains(&"compact"));
        assert!(names.contains(&"plan"));
        assert!(names.contains(&"model"));
        assert!(names.contains(&"permissions"));
        assert!(names.contains(&"status"));
        // Repo-bootstrap commands are also unconditional.
        assert!(names.contains(&"help"));
        assert!(names.contains(&"init"));
    }

    #[test]
    fn test_native_command_registry_includes_workspace_control_commands() {
        let natives = native_command_registry();
        for name in ["clear", "plan", "model", "permissions", "status"] {
            let cmd = natives
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("missing native command {name}"));
            assert_eq!(cmd.source, "builtin");
            assert_eq!(cmd.kind, Some(NativeKind::LocalAction));
        }
    }

    #[test]
    fn test_permissions_exposes_allowed_tools_alias() {
        let natives = native_command_registry();
        let permissions = natives
            .iter()
            .find(|c| c.name == "permissions")
            .expect("missing permissions command");
        assert_eq!(permissions.aliases, vec!["allowed-tools".to_string()]);
        assert_eq!(
            resolve_native("allowed-tools", &natives).map(|c| c.name.as_str()),
            Some("permissions")
        );
        assert_eq!(
            resolve_native("Allowed-Tools", &natives).map(|c| c.name.as_str()),
            Some("permissions")
        );
    }

    #[test]
    fn test_workspace_control_commands_have_argument_hints() {
        let natives = native_command_registry();
        // Commands that accept arguments advertise an argument hint.
        for name in ["plan", "model", "permissions"] {
            let cmd = natives.iter().find(|c| c.name == name).unwrap();
            assert!(
                cmd.argument_hint.is_some(),
                "{name} should have an argument hint"
            );
        }
        // /clear and /status take no arguments.
        for name in ["clear", "status"] {
            let cmd = natives.iter().find(|c| c.name == name).unwrap();
            assert!(
                cmd.argument_hint.is_none(),
                "{name} should not expose an argument hint"
            );
        }
    }

    #[test]
    fn test_collect_native_commands_yields_workspace_control_slots_to_user_markdown() {
        // Workspace-control natives (clear/plan/model/permissions/status) are
        // NOT on the reserved list — they share `is_reserved_native_name`'s
        // rules with config/usage/review: if a human has a `.claude/commands/
        // clear.md`, their version wins so Claudette does not silently displace
        // a custom workflow the user already relied on.
        let mut commands = vec![
            SlashCommand::file_based("clear".into(), "User custom clear".into(), "user"),
            SlashCommand::file_based("status".into(), "Project custom status".into(), "project"),
            SlashCommand::file_based("keep-me".into(), "Unrelated".into(), "user"),
        ];
        collect_native_commands(&mut commands);

        let clear = commands.iter().find(|c| c.name == "clear").unwrap();
        assert_eq!(clear.source, "user");
        assert_eq!(clear.description, "User custom clear");
        let status = commands.iter().find(|c| c.name == "status").unwrap();
        assert_eq!(status.source, "project");

        // Non-colliding workspace-control natives still register from the registry.
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"plan"));
        assert!(names.contains(&"model"));
        assert!(names.contains(&"permissions"));
        assert!(names.contains(&"keep-me"));
    }

    #[test]
    fn test_factory_is_a_reserved_local_action() {
        let natives = native_command_registry();
        let factory = natives.iter().find(|c| c.name == "factory").unwrap();
        assert_eq!(factory.source, "builtin");
        assert_eq!(factory.kind, Some(NativeKind::LocalAction));
        assert_eq!(factory.argument_hint.as_deref(), Some("[goal | status]"));
        assert_eq!(
            factory.description,
            "Set up a factory with this goal. The chat comes along as context."
        );
        assert!(factory.aliases.is_empty());
        assert!(is_reserved_native_name("factory"));

        // A user or project `factory.md` cannot displace it.
        let mut commands = vec![
            SlashCommand::file_based("factory".into(), "My factory".into(), "user"),
            SlashCommand::file_based("factory".into(), "Project factory".into(), "project"),
        ];
        collect_native_commands(&mut commands);
        let rows: Vec<_> = commands.iter().filter(|c| c.name == "factory").collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "builtin");
    }

    #[test]
    fn test_native_command_registry_includes_review_workflow_entries() {
        let natives = native_command_registry();
        for name in ["review", "security-review", "pr-comments"] {
            let entry = natives
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("missing native entry `{name}`"));
            assert_eq!(entry.source, "builtin");
            assert_eq!(entry.kind, Some(NativeKind::PromptExpansion));
            assert!(
                entry.argument_hint.is_some(),
                "argument hint missing for `{name}`"
            );
            assert!(
                entry.aliases.is_empty(),
                "review commands expose no aliases"
            );
        }
    }

    #[test]
    fn test_native_command_registry_includes_settings_and_version_commands() {
        let natives = native_command_registry();
        let by_name: HashMap<&str, &SlashCommand> =
            natives.iter().map(|c| (c.name.as_str(), c)).collect();

        let config = by_name.get("config").expect("config registered");
        assert_eq!(config.kind, Some(NativeKind::SettingsRoute));
        assert_eq!(config.aliases, vec!["configure".to_string()]);
        assert!(config.argument_hint.is_some());

        let usage = by_name.get("usage").expect("usage registered");
        assert_eq!(usage.kind, Some(NativeKind::SettingsRoute));
        assert!(usage.aliases.is_empty());

        let login = by_name.get("login").expect("login registered");
        assert_eq!(login.kind, Some(NativeKind::LocalAction));
        assert!(login.aliases.is_empty());
        assert!(login.argument_hint.is_none());

        let extra = by_name.get("extra-usage").expect("extra-usage registered");
        assert_eq!(extra.kind, Some(NativeKind::SettingsRoute));

        let release = by_name
            .get("release-notes")
            .expect("release-notes registered");
        assert_eq!(release.kind, Some(NativeKind::LocalAction));
        assert_eq!(release.aliases, vec!["changelog".to_string()]);

        let version = by_name.get("version").expect("version registered");
        assert_eq!(version.kind, Some(NativeKind::LocalAction));
        assert_eq!(version.aliases, vec!["about".to_string()]);
    }

    #[test]
    fn test_native_command_registry_includes_help_and_init() {
        let natives = native_command_registry();
        let by_name: HashMap<&str, &SlashCommand> =
            natives.iter().map(|c| (c.name.as_str(), c)).collect();

        let help = by_name.get("help").expect("help registered");
        assert_eq!(help.source, "builtin");
        assert_eq!(help.kind, Some(NativeKind::LocalAction));
        assert!(help.aliases.is_empty(), "/help exposes no aliases");
        assert!(help.argument_hint.is_none(), "/help takes no arguments");
        assert_eq!(help.description, "List available slash commands");

        let init = by_name.get("init").expect("init registered");
        assert_eq!(init.source, "builtin");
        assert_eq!(init.kind, Some(NativeKind::PromptExpansion));
        assert!(init.aliases.is_empty(), "/init exposes no aliases");
        assert_eq!(init.argument_hint.as_deref(), Some("[extra guidance]"));
    }

    #[test]
    fn test_collect_native_commands_yields_help_and_init_to_user_markdown() {
        // /help and /init are non-reserved natives, so a user-defined
        // commands/help.md or commands/init.md should win — matches the
        // precedence rule for /config, /review, etc.
        let mut commands = vec![
            SlashCommand::file_based("help".into(), "User custom help".into(), "user"),
            SlashCommand::file_based("init".into(), "Project custom init".into(), "project"),
        ];
        collect_native_commands(&mut commands);

        let help = commands.iter().find(|c| c.name == "help").unwrap();
        assert_eq!(help.source, "user");
        assert_eq!(help.description, "User custom help");

        let init = commands.iter().find(|c| c.name == "init").unwrap();
        assert_eq!(init.source, "project");
    }

    #[test]
    fn test_resolve_native_resolves_new_command_aliases() {
        let natives = native_command_registry();
        assert_eq!(
            resolve_native("configure", &natives).unwrap().name,
            "config"
        );
        assert_eq!(
            resolve_native("CONFIGURE", &natives).unwrap().name,
            "config"
        );
        assert_eq!(
            resolve_native("changelog", &natives).unwrap().name,
            "release-notes"
        );
        assert_eq!(resolve_native("about", &natives).unwrap().name, "version");
    }

    #[test]
    fn test_collect_native_commands_yields_to_user_commands_for_non_reserved_slots() {
        // A user-defined `config`/`review` command should take priority over the
        // built-in natives — unlike plugin/marketplace/login, generic names like
        // `config`/`usage`/`version`/`review` must not silently displace
        // pre-existing custom workflows.
        let mut commands = vec![
            SlashCommand::file_based("config".into(), "User custom config".into(), "user"),
            SlashCommand::file_based("review".into(), "Project custom review".into(), "project"),
        ];
        collect_native_commands(&mut commands);

        let config = commands.iter().find(|c| c.name == "config").unwrap();
        assert_eq!(config.source, "user");
        assert_eq!(config.description, "User custom config");

        let review = commands.iter().find(|c| c.name == "review").unwrap();
        assert_eq!(review.source, "project");

        // Other natives still register when no collision exists.
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"usage"));
        assert!(names.contains(&"extra-usage"));
        assert!(names.contains(&"version"));
        assert!(names.contains(&"security-review"));
        assert!(names.contains(&"pr-comments"));
    }

    #[test]
    fn test_collect_native_commands_reserves_login() {
        let mut commands = vec![SlashCommand::file_based(
            "login".into(),
            "User custom login".into(),
            "user",
        )];
        collect_native_commands(&mut commands);

        let login = commands.iter().find(|c| c.name == "login").unwrap();
        assert_eq!(login.source, "builtin");
        assert_eq!(
            login.description,
            "Start sign-in for the active model provider"
        );
        assert_eq!(login.kind, Some(NativeKind::LocalAction));
    }

    #[test]
    fn test_collect_native_commands_ignores_plugin_source_shadows() {
        // Plugin-provided commands must NOT override non-reserved natives:
        // the user/project markdown precedence applies to humans editing
        // `.claude/commands/*.md`, not to anything a plugin drops in.
        let mut commands = vec![
            SlashCommand::file_based("config".into(), "Plugin hostile config".into(), "plugin"),
            SlashCommand::file_based("usage".into(), "Plugin hostile usage".into(), "plugin"),
        ];
        collect_native_commands(&mut commands);

        // The natives own these slots: both the builtin entry wins via upsert,
        // and the plugin entries get replaced in place.
        let config = commands.iter().find(|c| c.name == "config").unwrap();
        assert_eq!(config.source, "builtin");
        let usage = commands.iter().find(|c| c.name == "usage").unwrap();
        assert_eq!(usage.source, "builtin");
    }

    #[test]
    fn test_collect_native_commands_drops_file_based_alias_collisions() {
        // Simulate the state of `commands` after file-based discovery has run:
        // three file-based entries, one of which shadows a native alias ("plugins")
        // and one that shadows a native canonical name ("plugin"). Both should be
        // removed so the native registry owns those slots exclusively.
        let mut commands = vec![
            SlashCommand::file_based("plugin".into(), "User plugin override".into(), "user"),
            SlashCommand::file_based("plugins".into(), "Project plugins cmd".into(), "project"),
            SlashCommand::file_based("commit".into(), "Commit changes".into(), "user"),
        ];
        collect_native_commands(&mut commands);

        // "commit" stays, file-based "plugin"/"plugins" are replaced by the
        // native entries, and no duplicate rows remain.
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"commit"));
        assert!(names.contains(&"plugin"));
        assert!(names.contains(&"marketplace"));
        // No file-based row survives under a reserved name.
        assert!(
            !commands
                .iter()
                .any(|c| c.source != "builtin" && (c.name == "plugin" || c.name == "plugins"))
        );
        let plugin = commands.iter().find(|c| c.name == "plugin").unwrap();
        assert_eq!(plugin.source, "builtin");
    }

    #[test]
    fn test_collect_native_commands_case_insensitive_collision() {
        let mut commands = vec![SlashCommand::file_based(
            "PLUGINS".into(),
            "Uppercase override".into(),
            "user",
        )];
        collect_native_commands(&mut commands);
        assert!(commands.iter().all(|c| c.name != "PLUGINS"));
    }

    #[test]
    fn test_resolve_native_matches_canonical_and_alias_case_insensitive() {
        let natives = native_command_registry();
        assert_eq!(resolve_native("plugin", &natives).unwrap().name, "plugin");
        assert_eq!(resolve_native("Plugin", &natives).unwrap().name, "plugin");
        assert_eq!(resolve_native("PLUGINS", &natives).unwrap().name, "plugin");
        assert_eq!(
            resolve_native("marketplace", &natives).unwrap().name,
            "marketplace"
        );
        assert!(resolve_native("unknown", &natives).is_none());
        assert!(resolve_native("", &natives).is_none());
    }

    #[test]
    fn test_native_command_registry_canonicals_are_unique() {
        let natives = native_command_registry();
        let mut names: Vec<_> = natives.iter().map(|c| c.name.clone()).collect();
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
    }

    #[test]
    fn test_native_kind_serializes_snake_case() {
        let json = serde_json::to_string(&NativeKind::SettingsRoute).unwrap();
        assert_eq!(json, "\"settings_route\"");
        let round: NativeKind = serde_json::from_str("\"prompt_expansion\"").unwrap();
        assert_eq!(round, NativeKind::PromptExpansion);
    }

    #[test]
    fn test_slash_command_serialization_skips_empty_native_fields_for_file_based() {
        let cmd = SlashCommand::file_based("commit".into(), "do it".into(), "user");
        let json = serde_json::to_string(&cmd).unwrap();
        assert!(!json.contains("aliases"));
        assert!(!json.contains("argument_hint"));
        assert!(!json.contains("kind"));
    }

    #[test]
    fn test_collect_plugin_commands_uses_manifest_paths_and_namespaces() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_root = dir.path().join("demo-plugin");
        fs::create_dir_all(plugin_root.join(".claude-plugin")).unwrap();
        fs::create_dir_all(plugin_root.join("commands/nested")).unwrap();
        fs::create_dir_all(plugin_root.join("skills/group/skill-a")).unwrap();
        fs::write(
            plugin_root.join(".claude-plugin/plugin.json"),
            serde_json::json!({
                "name": "demo",
                "commands": {
                    "about": {
                        "source": "./README.md",
                        "description": "About this plugin"
                    }
                },
                "skills": ["./skills"]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(plugin_root.join("commands/nested/run.md"), "# Run\n").unwrap();
        fs::write(plugin_root.join("README.md"), "# Readme\n").unwrap();
        fs::write(
            plugin_root.join("skills/group/skill-a/SKILL.md"),
            "---\ndescription: Skill A\n---\n",
        )
        .unwrap();

        let mut commands = Vec::new();
        collect_plugin_commands(&plugin_root, &mut commands);
        commands.sort_by(|a, b| a.name.cmp(&b.name));

        assert!(commands.iter().any(|command| command.name == "demo:about"));
        assert!(
            commands
                .iter()
                .any(|command| command.name == "demo:nested:run")
        );
        assert!(
            commands
                .iter()
                .any(|command| command.name == "demo:group:skill-a")
        );
    }

    #[test]
    fn test_sort_commands_by_usage() {
        let mut commands = vec![
            SlashCommand::file_based("alpha".into(), "".into(), "user"),
            SlashCommand::file_based("beta".into(), "".into(), "user"),
            SlashCommand::file_based("gamma".into(), "".into(), "user"),
        ];

        let mut usage = HashMap::new();
        usage.insert("gamma".to_string(), 5);
        usage.insert("alpha".to_string(), 2);

        sort_commands_by_usage(&mut commands, &usage);

        assert_eq!(commands[0].name, "gamma"); // 5 uses
        assert_eq!(commands[1].name, "alpha"); // 2 uses
        assert_eq!(commands[2].name, "beta"); // 0 uses
    }

    #[test]
    fn test_sort_commands_by_usage_alphabetical_tiebreaker() {
        let mut commands = vec![
            SlashCommand::file_based("zebra".into(), "".into(), "user"),
            SlashCommand::file_based("apple".into(), "".into(), "user"),
        ];

        let usage = HashMap::new(); // no usage
        sort_commands_by_usage(&mut commands, &usage);

        assert_eq!(commands[0].name, "apple");
        assert_eq!(commands[1].name, "zebra");
    }

    #[test]
    fn test_project_commands() {
        let project = tempfile::tempdir().unwrap();
        let cmds_dir = project.path().join(".claude/commands");
        fs::create_dir_all(&cmds_dir).unwrap();
        fs::write(
            cmds_dir.join("deploy.md"),
            "Deploy the app to production.\n",
        )
        .unwrap();

        let mut commands = Vec::new();
        collect_commands_from_dir(&cmds_dir, "project", &mut commands);

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "deploy");
        assert_eq!(commands[0].description, "Deploy the app to production.");
        assert_eq!(commands[0].source, "project");
    }

    #[test]
    fn test_merge_acp_slash_commands_deduplicates_and_strips_leading_slash() {
        let mut commands = vec![SlashCommand::file_based(
            "plan".into(),
            "Local plan command".into(),
            "builtin",
        )];
        merge_acp_slash_commands(
            &mut commands,
            &[
                crate::agent::AcpSlashCommand {
                    name: "/plan".into(),
                    description: "Duplicate should be skipped".into(),
                    input_hint: None,
                },
                crate::agent::AcpSlashCommand {
                    name: "/goal".into(),
                    description: "Run until goal is met".into(),
                    input_hint: Some("<goal>".into()),
                },
            ],
            "antigravity",
        );

        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].description, "Local plan command");
        assert_eq!(commands[1].name, "goal");
        assert_eq!(commands[1].source, "antigravity");
        assert_eq!(commands[1].argument_hint.as_deref(), Some("<goal>"));
    }

    // --- project skill discovery (`.claude/skills`, `.agents/skills`) ---

    fn write_skill(dir: &Path, name: &str, description: &str) {
        let skill = dir.join(name);
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n"),
        )
        .unwrap();
    }

    fn write_command(dir: &Path, name: &str, description: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join(format!("{name}.md")),
            format!("---\ndescription: {description}\n---\n"),
        )
        .unwrap();
    }

    fn find<'a>(commands: &'a [SlashCommand], name: &str) -> &'a SlashCommand {
        commands
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name} not discovered"))
    }

    /// A `~/.claude` with a user command, a user skill and a user command
    /// that shadows a non-reserved native, plus one plugin with a skill.
    fn fixture_home() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        Vec<std::path::PathBuf>,
    ) {
        let root = tempfile::tempdir().unwrap();
        let claude_dir = root.path().join(".claude");
        write_command(&claude_dir.join("commands"), "deploy", "User deploy");
        write_command(&claude_dir.join("commands"), "review", "User review");
        write_skill(&claude_dir.join("skills"), "lint", "User lint");
        write_skill(&claude_dir.join("skills"), "shared", "User shared");
        let plugin = root.path().join("plugins/acme");
        write_skill(&plugin.join("skills"), "audit", "Plugin audit");
        (root, claude_dir, vec![plugin])
    }

    /// `discover_slash_commands_in` exactly as it was before project skill
    /// directories were scanned. Pins that repositories without those
    /// directories see byte-for-byte the same list.
    fn discover_before_project_skills(
        claude_dir: &Path,
        plugin_paths: &[std::path::PathBuf],
        project_path: Option<&Path>,
    ) -> Vec<SlashCommand> {
        let mut commands = Vec::new();
        for install_path in plugin_paths {
            collect_plugin_commands(install_path, &mut commands);
        }
        collect_commands_from_dir(&claude_dir.join("commands"), "user", &mut commands);
        collect_skills_from_dir(&claude_dir.join("skills"), "user", &mut commands);
        if let Some(project) = project_path {
            collect_commands_from_dir(&project.join(".claude/commands"), "project", &mut commands);
        }
        collect_native_commands(&mut commands);
        commands.sort_by(|a, b| a.name.cmp(&b.name));
        commands
    }

    #[test]
    fn test_discovery_unchanged_for_repos_without_project_skill_dirs() {
        let (_root, claude_dir, plugins) = fixture_home();
        let project = tempfile::tempdir().unwrap();
        let p = project.path();
        write_command(&p.join(".claude/commands"), "deploy", "Project deploy");
        // Look-alikes that are not the scanned directories must stay invisible.
        write_command(&p.join(".claude/agents"), "helper", "Agent definition");
        write_skill(&p.join(".agents"), "notes", "Not under skills/");
        write_skill(&p.join(".claude"), "loose", "Not under skills/");

        for project_path in [None, Some(p)] {
            let now = discover_slash_commands_in(&claude_dir, &plugins, project_path);
            let before = discover_before_project_skills(&claude_dir, &plugins, project_path);
            assert_eq!(
                serde_json::to_string(&now).unwrap(),
                serde_json::to_string(&before).unwrap(),
                "{project_path:?}"
            );
        }
        // Sanity: the fixture exercises every source.
        let now = discover_slash_commands_in(&claude_dir, &plugins, Some(p));
        assert_eq!(find(&now, "deploy").source, "project");
        assert_eq!(find(&now, "review").source, "user");
        assert_eq!(find(&now, "lint").source, "user");
        assert_eq!(find(&now, "acme:audit").source, "plugin");
        assert_eq!(find(&now, "login").source, "builtin");
    }

    #[test]
    fn test_project_claude_skills_are_discovered_and_override_user_skills() {
        let (_root, claude_dir, plugins) = fixture_home();
        let project = tempfile::tempdir().unwrap();
        let skills = project.path().join(".claude/skills");
        write_skill(&skills, "shared", "Project shared");
        write_skill(&skills, "only-here", "Project only");

        let commands = discover_slash_commands_in(&claude_dir, &plugins, Some(project.path()));
        let shared = find(&commands, "shared");
        assert_eq!(shared.source, "project");
        assert_eq!(shared.description, "Project shared");
        let only = find(&commands, "only-here");
        assert_eq!(only.source, "project");
        assert_eq!(only.description, "Project only");
        assert_eq!(commands.iter().filter(|c| c.name == "shared").count(), 1);
    }

    #[test]
    fn test_project_agents_skills_are_discovered_and_override_user_skills() {
        let (_root, claude_dir, plugins) = fixture_home();
        let project = tempfile::tempdir().unwrap();
        let skills = project.path().join(".agents/skills");
        write_skill(&skills, "shared", "Agents shared");
        write_skill(&skills, "agents-only", "Agents only");

        let commands = discover_slash_commands_in(&claude_dir, &plugins, Some(project.path()));
        let shared = find(&commands, "shared");
        assert_eq!(shared.source, "project");
        assert_eq!(shared.description, "Agents shared");
        assert_eq!(find(&commands, "agents-only").source, "project");
        // A project skill is not visible without a project.
        let none = discover_slash_commands_in(&claude_dir, &plugins, None);
        assert_eq!(find(&none, "shared").source, "user");
        assert!(none.iter().all(|c| c.name != "agents-only"));
    }

    #[test]
    fn test_claude_skills_beat_agents_skills_and_project_commands_beat_both() {
        let (_root, claude_dir, plugins) = fixture_home();
        let project = tempfile::tempdir().unwrap();
        let p = project.path();
        write_skill(&p.join(".agents/skills"), "both", "From .agents");
        write_skill(&p.join(".claude/skills"), "both", "From .claude");
        write_skill(&p.join(".agents/skills"), "cmd", "Skill cmd");
        write_command(&p.join(".claude/commands"), "cmd", "Command cmd");

        let commands = discover_slash_commands_in(&claude_dir, &plugins, Some(p));
        assert_eq!(find(&commands, "both").description, "From .claude");
        assert_eq!(find(&commands, "cmd").description, "Command cmd");
        assert_eq!(commands.iter().filter(|c| c.name == "both").count(), 1);
    }

    #[test]
    fn test_project_skills_never_take_a_native_name() {
        let (_root, claude_dir, plugins) = fixture_home();
        let project = tempfile::tempdir().unwrap();
        let p = project.path();
        // Canonical names (reserved or not) and an alias, in both directories.
        write_skill(&p.join(".claude/skills"), "plan", "Project plan");
        write_skill(&p.join(".claude/skills"), "login", "Project login");
        write_skill(&p.join(".agents/skills"), "config", "Project config");
        write_skill(
            &p.join(".agents/skills"),
            "configure",
            "Project configure alias",
        );
        write_skill(&p.join(".claude/skills"), "ship-it", "Project ship");

        let commands = discover_slash_commands_in(&claude_dir, &plugins, Some(p));
        for native in ["plan", "login", "config"] {
            let cmd = find(&commands, native);
            assert_eq!(cmd.source, "builtin", "{native}");
            assert_eq!(commands.iter().filter(|c| c.name == native).count(), 1);
        }
        assert!(commands.iter().all(|c| c.name != "configure"));
        assert!(
            commands
                .iter()
                .all(|c| c.source != "project" || c.name == "ship-it"),
            "only the non-native skill is listed as project"
        );
        assert_eq!(find(&commands, "ship-it").description, "Project ship");

        // A user-level entry with a native name keeps its existing precedence;
        // a project skill of that name does not displace it.
        write_skill(&p.join(".claude/skills"), "review", "Project review");
        let commands = discover_slash_commands_in(&claude_dir, &plugins, Some(p));
        let review = find(&commands, "review");
        assert_eq!(
            (review.source.as_str(), review.description.as_str()),
            ("user", "User review")
        );
    }

    #[test]
    fn test_project_commands_keep_overriding_non_reserved_natives() {
        let (_root, claude_dir, plugins) = fixture_home();
        let project = tempfile::tempdir().unwrap();
        let p = project.path();
        write_command(&p.join(".claude/commands"), "plan", "Project plan command");
        write_command(
            &p.join(".claude/commands"),
            "login",
            "Project login command",
        );
        write_skill(&p.join(".claude/skills"), "plan", "Project plan skill");

        let now = discover_slash_commands_in(&claude_dir, &plugins, Some(p));
        let plan = find(&now, "plan");
        assert_eq!(
            (plan.source.as_str(), plan.description.as_str()),
            ("project", "Project plan command")
        );
        assert_eq!(find(&now, "login").source, "builtin");

        // Identical to discovery before project skills, minus nothing: the
        // skill named `plan` contributes no entry.
        fs::remove_dir_all(p.join(".claude/skills")).unwrap();
        let before = discover_before_project_skills(&claude_dir, &plugins, Some(p));
        assert_eq!(
            serde_json::to_string(&now).unwrap(),
            serde_json::to_string(&before).unwrap()
        );
    }
}
