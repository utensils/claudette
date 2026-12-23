//! The Settings registry,:
//! the sections (nav groups, order, search aliases) and the searchable
//! settings with the `app_settings` keys and defaults that decide
//! "Modified". Pure data and helpers, so the nav counts, the search box and
//! the "Modified only" filter all read one source, stay in step.

use std::collections::HashMap;

use crate::i18n;

/// `UI_FONT_SIZE_DEFAULT` / `TERMINAL_FONT_SIZE_DEFAULT`.
pub const UI_FONT_SIZE_DEFAULT: &str = "13";
pub const TERMINAL_FONT_SIZE_DEFAULT: &str = "11";
/// `DEFAULT_CDN_ALLOWLIST` as the core stores it.
pub const DEFAULT_DOCUMENTS_CDN_ALLOWLIST: &str =
    r#"["cdn.jsdelivr.net","cdnjs.cloudflare.com","unpkg.com"]"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Agents,
    Workspaces,
    Interface,
    System,
}

impl Group {
    pub const ALL: [Group; 4] = [
        Group::Agents,
        Group::Workspaces,
        Group::Interface,
        Group::System,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Group::Agents => "nav_group_agents",
            Group::Workspaces => "nav_group_workspaces",
            Group::Interface => "nav_group_interface",
            Group::System => "nav_group_system",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Section {
    /// Persisted in `settingsSection`; never renamed.
    pub id: &'static str,
    pub group: Group,
    pub label_key: &'static str,
    pub legacy_label_key: Option<&'static str>,
    pub keywords: &'static [&'static str],
}

const fn sec(
    id: &'static str,
    group: Group,
    label_key: &'static str,
    legacy_label_key: Option<&'static str>,
    keywords: &'static [&'static str],
) -> Section {
    Section {
        id,
        group,
        label_key,
        legacy_label_key,
        keywords,
    }
}

/// Nav order inside each group (`SETTINGS_SECTIONS`).
pub const SECTIONS: &[Section] = &[
    sec(
        "models",
        Group::Agents,
        "nav_models_providers",
        Some("nav_models"),
        &[
            "providers",
            "sign in",
            "login",
            "claude auth",
            "codex",
            "antigravity",
            "backends",
            "api key",
            "ollama",
            "endpoint",
            "workspace naming",
            "naming model",
            "auto rename",
            "branch name",
        ],
    ),
    sec(
        "new-chat-defaults",
        Group::Agents,
        "nav_new_chat_defaults",
        None,
        &[
            "default model",
            "effort",
            "thinking",
            "plan mode",
            "fast mode",
            "chrome",
            "team agents",
            "models",
        ],
    ),
    sec(
        "pinned-prompts",
        Group::Agents,
        "nav_pinned_prompts_sentence",
        Some("nav_pinned_prompts"),
        &["prompts", "pills", "quick prompts", "snippets"],
    ),
    sec(
        "claude-flags",
        Group::Agents,
        "nav_claude_cli_flags",
        Some("nav_claude_flags"),
        &[
            "claude cli",
            "flags",
            "arguments",
            "permissions",
            "settings json",
        ],
    ),
    sec(
        "documents",
        Group::Agents,
        "nav_documents",
        None,
        &[
            "html",
            "reports",
            "artifacts",
            "cdn",
            "publish",
            "claude artifacts",
        ],
    ),
    sec(
        "automation",
        Group::Agents,
        "nav_automation",
        None,
        &["schedule", "routines", "wakeups", "cron", "loops"],
    ),
    sec(
        "experimental",
        Group::Agents,
        "nav_experimental",
        None,
        &["mcp", "labs", "beta", "claudette mcp"],
    ),
    sec(
        "git",
        Group::Workspaces,
        "nav_git_branches",
        Some("nav_git"),
        &[
            "branch",
            "prefix",
            "ci",
            "auto-fix",
            "archive",
            "pull request",
            "scm",
        ],
    ),
    sec(
        "factories",
        Group::Workspaces,
        "nav_factories",
        None,
        &[
            "factory",
            "recipe",
            "templates",
            "roles",
            "lead",
            "workers",
            "reviewers",
        ],
    ),
    sec(
        "storage",
        Group::Workspaces,
        "nav_storage_worktrees",
        Some("nav_storage"),
        &[
            "worktree",
            "disk",
            "checkpoints",
            "retention",
            "cleanup",
            "orphan",
        ],
    ),
    sec(
        "environment",
        Group::Workspaces,
        "nav_environment",
        None,
        &[
            "env",
            "direnv",
            "mise",
            "dotenv",
            "nix",
            "shell",
            "variables",
        ],
    ),
    sec(
        "appearance",
        Group::Interface,
        "nav_appearance",
        None,
        &[
            "theme",
            "font",
            "dark",
            "light",
            "color",
            "size",
            "tool calls",
        ],
    ),
    sec(
        "editor",
        Group::Interface,
        "nav_editor",
        None,
        &["gutter", "minimap", "word wrap", "monaco"],
    ),
    sec(
        "keyboard",
        Group::Interface,
        "nav_keyboard",
        None,
        &["shortcuts", "hotkeys", "keybindings", "voice"],
    ),
    sec(
        "notifications",
        Group::Interface,
        "nav_notifications_sounds",
        Some("nav_notifications"),
        &[
            "sound", "volume", "mute", "alerts", "openpeon", "pack", "command",
        ],
    ),
    sec(
        "general",
        Group::System,
        "nav_general_updates",
        Some("nav_general"),
        &[
            "update",
            "channel",
            "nightly",
            "tray",
            "language",
            "version",
            "worktree directory",
            "archive on merge",
        ],
    ),
    sec(
        "apps",
        Group::System,
        "nav_apps",
        None,
        &["open in", "terminal", "editor apps", "workspace apps"],
    ),
    sec(
        "cli",
        Group::System,
        "nav_command_line",
        Some("nav_cli"),
        &["claudette cli", "path", "install", "terminal command"],
    ),
    sec(
        "plugins",
        Group::System,
        "nav_plugins",
        None,
        &["lua", "scm", "env provider", "extensions"],
    ),
    sec(
        "claude-code-plugins",
        Group::System,
        "nav_claude_code_plugins_sentence",
        Some("nav_claude_code_plugins"),
        &["marketplace", "skills", "claude code plugins"],
    ),
    sec(
        "community",
        Group::System,
        "nav_community",
        None,
        &["registry", "share", "install plugins", "themes"],
    ),
    sec(
        "diagnostics",
        Group::System,
        "nav_diagnostics",
        None,
        &["logs", "debug", "report", "health"],
    ),
    sec(
        "help",
        Group::System,
        "nav_help",
        None,
        &["shortcuts", "changelog", "docs", "about", "support"],
    ),
];

/// Prefix of per-repository section ids (`repo:<id>`).
pub const REPO_SECTION_PREFIX: &str = "repo:";

pub fn find_section(id: &str) -> Option<&'static Section> {
    SECTIONS.iter().find(|s| s.id == id)
}

/// The nav group of a section, including `repo:<id>`.
pub fn group_of_section(id: &str) -> Option<Group> {
    if id.starts_with(REPO_SECTION_PREFIX) {
        return Some(Group::Workspaces);
    }
    find_section(id).map(|s| s.group)
}

pub fn sections_in_group(group: Group) -> impl Iterator<Item = &'static Section> {
    SECTIONS.iter().filter(move |s| s.group == group)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Enum,
    Number,
    Text,
}

#[derive(Debug, Clone, Copy)]
pub struct Key {
    pub key: &'static str,
    pub default: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct SettingDef {
    pub id: &'static str,
    pub section: &'static str,
    pub label_key: &'static str,
    pub desc_key: Option<&'static str>,
    pub keywords: &'static [&'static str],
    pub kind: Kind,
    pub keys: &'static [Key],
    /// Enum value → label key.
    pub options: &'static [(&'static str, &'static str)],
    pub unit: Option<&'static str>,
    /// False: no fixed default; searchable but never "Modified".
    pub tracked: bool,
    /// The row renders only inside / under another setting's row.
    pub revealed_by: Option<&'static str>,
    /// False when a reset needs more than writing the keys.
    pub resettable: bool,
}

const fn def(
    id: &'static str,
    section: &'static str,
    label_key: &'static str,
    desc_key: Option<&'static str>,
    kind: Kind,
    keys: &'static [Key],
) -> SettingDef {
    SettingDef {
        id,
        section,
        label_key,
        desc_key,
        keywords: &[],
        kind,
        keys,
        options: &[],
        unit: None,
        tracked: true,
        revealed_by: None,
        resettable: true,
    }
}

impl SettingDef {
    const fn kw(mut self, k: &'static [&'static str]) -> Self {
        self.keywords = k;
        self
    }
    const fn opts(mut self, o: &'static [(&'static str, &'static str)]) -> Self {
        self.options = o;
        self
    }
    const fn unit(mut self, u: &'static str) -> Self {
        self.unit = Some(u);
        self
    }
    const fn untracked(mut self) -> Self {
        self.tracked = false;
        self
    }
    const fn revealed(mut self, by: &'static str) -> Self {
        self.revealed_by = Some(by);
        self
    }
    const fn no_reset(mut self) -> Self {
        self.resettable = false;
        self
    }
}

const fn k(key: &'static str, default: &'static str) -> Key {
    Key { key, default }
}

use Kind::{Bool, Enum, Number, Text};

/// `SETTINGS`, in the same order.
pub const SETTINGS: &[SettingDef] = &[
    def(
        "default-model",
        "new-chat-defaults",
        "models_default_model",
        Some("models_default_model_desc"),
        Text,
        &[
            k("default_model", "opus"),
            k("default_agent_backend", "anthropic"),
        ],
    )
    .kw(&["model", "opus", "sonnet", "agent", "harness", "backend"]),
    def(
        "default-effort",
        "new-chat-defaults",
        "models_default_effort",
        Some("models_default_effort_desc"),
        Enum,
        &[k("default_effort", "auto")],
    )
    .kw(&["reasoning", "intelligence", "thinking budget"]),
    def(
        "default-show-thinking",
        "new-chat-defaults",
        "models_show_thinking",
        Some("models_show_thinking_desc"),
        Bool,
        &[k("default_show_thinking", "false")],
    )
    .kw(&["reasoning", "codex"]),
    def(
        "default-plan-mode",
        "new-chat-defaults",
        "models_default_plan_mode",
        Some("models_default_plan_mode_desc"),
        Bool,
        &[k("default_plan_mode", "false")],
    ),
    def(
        "default-fast-mode",
        "new-chat-defaults",
        "models_default_fast_mode",
        Some("models_default_fast_mode_desc"),
        Bool,
        &[k("default_fast_mode", "false")],
    ),
    def(
        "team-agent-session-tabs",
        "new-chat-defaults",
        "models_team_agent_session_tabs",
        Some("models_team_agent_session_tabs_desc"),
        Bool,
        &[k("team_agent_session_tabs_enabled", "true")],
    )
    .kw(&["team agents", "subagents", "tabs"]),
    def(
        "default-chrome",
        "new-chat-defaults",
        "models_chrome",
        Some("models_chrome_desc"),
        Bool,
        &[k("default_chrome", "false")],
    )
    .kw(&["browser", "extension"]),
    def(
        "default-thinking",
        "new-chat-defaults",
        "models_default_thinking",
        Some("models_default_thinking_desc"),
        Bool,
        &[k("default_thinking", "false")],
    )
    .kw(&["extended thinking", "reasoning"])
    .revealed("default-model"),
    def(
        "alternative-backends",
        "models",
        "models_alternative_backends",
        Some("models_alternative_backends_desc"),
        Bool,
        &[k("alternative_backends_enabled", "false")],
    )
    .kw(&["providers", "ollama", "openai", "gateway"])
    .no_reset(),
    def(
        "codex",
        "models",
        "models_codex",
        Some("models_codex_desc"),
        Bool,
        &[k("codex_enabled", "false")],
    )
    .kw(&["openai", "gpt"])
    .no_reset(),
    def(
        "antigravity",
        "models",
        "models_antigravity",
        Some("models_antigravity_desc"),
        Bool,
        &[k("antigravity_enabled", "false")],
    )
    .kw(&["agy", "google", "gemini", "providers"])
    .no_reset(),
    def(
        "update-channel",
        "general",
        "general_update_channel",
        None,
        Enum,
        &[k("update_channel", "stable")],
    )
    .kw(&["stable", "nightly", "updates"])
    .opts(&[
        ("stable", "general_channel_stable"),
        ("nightly", "general_channel_nightly"),
    ])
    .no_reset(),
    def(
        "worktree-base-dir",
        "general",
        "general_worktree_dir",
        Some("general_worktree_desc"),
        Text,
        &[k("worktree_base_dir", "")],
    )
    .kw(&["workspaces folder", "path"])
    .untracked(),
    def(
        "color-theme",
        "appearance",
        "appearance_follow_system",
        Some("appearance_follow_system_desc"),
        Enum,
        &[k("theme_mode", "dark")],
    )
    .kw(&["theme", "dark mode", "light mode", "color theme"])
    .no_reset(),
    def(
        "dark-theme",
        "appearance",
        "appearance_dark_theme",
        Some("appearance_color_theme_desc"),
        Text,
        &[k("theme_dark", "default-dark")],
    )
    .kw(&["theme", "colors"])
    .no_reset(),
    def(
        "light-theme",
        "appearance",
        "appearance_light_theme",
        Some("appearance_color_theme_desc"),
        Text,
        &[k("theme_light", "default-light")],
    )
    .kw(&["theme", "colors"])
    .no_reset(),
    def(
        "interface-font",
        "appearance",
        "appearance_interface_font",
        Some("appearance_interface_font_desc"),
        Text,
        &[k("font_family_sans", "")],
    )
    .kw(&["font", "typeface", "sans"])
    .no_reset(),
    def(
        "monospace-font",
        "appearance",
        "appearance_monospace_font",
        Some("appearance_monospace_font_desc"),
        Text,
        &[k("font_family_mono", "")],
    )
    .kw(&["font", "typeface", "code", "terminal"])
    .no_reset(),
    def(
        "archive-on-merge",
        "general",
        "general_archive_on_merge",
        Some("general_archive_on_merge_desc"),
        Bool,
        &[k("archive_on_merge", "false")],
    )
    .kw(&["pull request", "merged"]),
    def(
        "claudette-terminal",
        "general",
        "general_claudette_terminal",
        Some("general_claudette_terminal_desc"),
        Bool,
        &[k("claudette_terminal_enabled", "true")],
    )
    .kw(&["provisioning", "background tasks"]),
    def(
        "system-tray",
        "general",
        "general_system_tray",
        Some("general_system_tray_desc"),
        Bool,
        &[k("tray_enabled", "true")],
    )
    .kw(&["menu bar", "minimize"]),
    def(
        "tray-icon-style",
        "general",
        "general_tray_icon_style",
        Some("general_tray_icon_style_desc"),
        Enum,
        &[k("tray_icon_style", "auto")],
    )
    .opts(&[
        ("auto", "general_tray_auto"),
        ("light", "general_tray_light"),
        ("dark", "general_tray_dark"),
        ("color", "general_tray_color"),
    ]),
    def(
        "language",
        "general",
        "general_language",
        Some("general_language_desc"),
        Enum,
        &[k("language", "en")],
    )
    .kw(&["locale", "translation"]),
    def(
        "ui-font-size",
        "appearance",
        "appearance_ui_font_size",
        None,
        Number,
        &[k("ui_font_size", UI_FONT_SIZE_DEFAULT)],
    )
    .kw(&["zoom", "text size"])
    .unit("px"),
    def(
        "terminal-font-size",
        "appearance",
        "appearance_terminal_font_size",
        Some("appearance_terminal_font_size_desc"),
        Number,
        &[k("terminal_font_size", TERMINAL_FONT_SIZE_DEFAULT)],
    )
    .unit("px"),
    def(
        "group-tool-calls",
        "appearance",
        "appearance_group_tool_calls",
        Some("appearance_group_tool_calls_desc"),
        Enum,
        &[k("tool_display_mode", "grouped")],
    )
    .kw(&["collapse", "inline"])
    .opts(&[("grouped", "value_on"), ("inline", "value_off")]),
    def(
        "extended-tool-output",
        "appearance",
        "appearance_extended_tool_call_output",
        Some("appearance_extended_tool_call_output_desc"),
        Bool,
        &[k("extended_tool_call_output", "false")],
    ),
    def(
        "rich-blocks",
        "appearance",
        "appearance_rich_blocks",
        Some("appearance_rich_blocks_desc"),
        Bool,
        &[k("rich_blocks_enabled", "true")],
    )
    .kw(&["metrics", "chart", "table", "status", "data"]),
    def(
        "sidebar-running-commands",
        "appearance",
        "appearance_show_running_commands",
        Some("appearance_show_running_commands_desc"),
        Bool,
        &[k("show_sidebar_running_commands", "false")],
    )
    .kw(&["processes", "sidebar"]),
    def(
        "editor-gutter-base",
        "editor",
        "editor_gutter_base_label",
        Some("editor_gutter_base_desc"),
        Enum,
        &[k("editor_git_gutter_base", "head")],
    )
    .kw(&["git gutter", "diff markers"])
    .opts(&[
        ("head", "editor_gutter_base_head"),
        ("merge_base", "editor_gutter_base_merge_base"),
    ]),
    def(
        "editor-minimap",
        "editor",
        "editor_minimap_label",
        Some("editor_minimap_desc"),
        Bool,
        &[k("editor_minimap_enabled", "false")],
    ),
    def(
        "editor-reveal-active-file",
        "editor",
        "editor_reveal_active_file_label",
        Some("editor_reveal_active_file_desc"),
        Bool,
        &[k("editor_reveal_active_file_in_tree", "true")],
    )
    .kw(&["file tree", "follow"]),
    def(
        "editor-language-servers",
        "editor",
        "editor_servers_label",
        Some("editor_servers_desc"),
        Bool,
        &[k("editor_language_servers_enabled", "true")],
    )
    .kw(&[
        "lsp",
        "intellisense",
        "completion",
        "autocomplete",
        "diagnostics",
        "rust-analyzer",
    ]),
    def(
        "documents-enabled",
        "documents",
        "documents_enabled",
        Some("documents_enabled_desc"),
        Bool,
        &[k("documents_enabled", "true")],
    )
    .kw(&["publish", "html", "reports"]),
    def(
        "documents-cdn-allowlist",
        "documents",
        "documents_cdn",
        Some("documents_cdn_desc"),
        Text,
        &[k(
            "documents_cdn_allowlist",
            DEFAULT_DOCUMENTS_CDN_ALLOWLIST,
        )],
    )
    .kw(&[
        "cdn",
        "scripts",
        "fonts",
        "hosts",
        "allowlist",
        "jsdelivr",
        "unpkg",
        "cdnjs",
    ]),
    def(
        "documents-claude-artifacts",
        "documents",
        "documents_mode",
        Some("documents_mode_desc"),
        Enum,
        &[k("documents_claude_artifacts_mode", "prefer_documents")],
    )
    .kw(&["claude artifacts", "artifact", "claude.ai", "prefer"])
    .opts(&[
        ("prefer_documents", "documents_mode_prefer"),
        ("agent_chooses", "documents_mode_agent_chooses"),
        ("artifacts_off", "documents_mode_off"),
    ]),
    def(
        "sound-source",
        "notifications",
        "notifications_sound_source",
        Some("notifications_sound_source_desc"),
        Enum,
        &[k("sound_source", "system")],
    )
    .opts(&[
        ("system", "notifications_system_sounds"),
        ("openpeon", "notifications_openpeon"),
    ]),
    def(
        "sound-volume",
        "notifications",
        "notifications_volume",
        Some("notifications_volume_desc"),
        Number,
        &[k("cesp_volume", "1.00")],
    ),
    def(
        "sound-mute",
        "notifications",
        "notifications_mute",
        Some("notifications_mute_desc"),
        Bool,
        &[k("cesp_muted", "false")],
    ),
    def(
        "factory-subagent-notifications",
        "notifications",
        "notifications_factory_subagent",
        Some("notifications_factory_subagent_desc"),
        Bool,
        &[k("factory_subagent_notifications", "false")],
    )
    .kw(&[
        "factory", "subagent", "worker", "reviewer", "sound", "quiet", "mute",
    ]),
    def(
        "notification-command",
        "notifications",
        "notifications_command",
        Some("notifications_command_desc"),
        Text,
        &[k("notification_command", "")],
    )
    .kw(&["shell", "script"]),
    def(
        "git-delete-branch",
        "git",
        "git_delete_branch",
        Some("git_delete_branch_desc"),
        Bool,
        &[k("git_delete_branch_on_archive", "false")],
    ),
    def(
        "ci-auto-fix",
        "git",
        "git_ci_auto_fix",
        Some("git_ci_auto_fix_desc"),
        Bool,
        &[k("ci_auto_fix_enabled", "false")],
    )
    .kw(&["ci", "checks", "failing"]),
    def(
        "branch-prefix",
        "git",
        "git_branch_prefix",
        Some("git_branch_prefix_desc"),
        Enum,
        &[k("git_branch_prefix_mode", "username")],
    )
    .kw(&["branch name", "username", "feature/"])
    .opts(&[
        ("username", "git_prefix_username_no_git"),
        ("custom", "git_prefix_custom"),
        ("none", "git_prefix_none"),
    ]),
    def(
        "project-view-issues-prs",
        "git",
        "git_project_view_issues_prs",
        Some("git_project_view_issues_prs_desc"),
        Bool,
        &[k("project_view_issues_prs_enabled", "false")],
    )
    .kw(&["issues", "pull requests", "overview"]),
    def(
        "ci-model",
        "git",
        "git_ci_model",
        Some("git_ci_model_hint"),
        Text,
        &[
            k("ci_auto_fix_model", ""),
            k("ci_auto_fix_model_provider", ""),
        ],
    )
    .kw(&["auto-fix model", "ci"])
    .revealed("ci-auto-fix"),
    def(
        "ci-prompt",
        "git",
        "git_ci_prompt_template",
        None,
        Text,
        &[k("ci_auto_fix_prompt", "")],
    )
    .kw(&["auto-fix prompt", "ci", "template"])
    .revealed("ci-auto-fix"),
    def(
        "ci-cooldown",
        "git",
        "git_ci_cooldown",
        Some("git_ci_cooldown_hint"),
        Number,
        &[k("ci_auto_fix_cooldown_seconds", "300")],
    )
    .unit("s")
    .revealed("ci-auto-fix"),
    def(
        "default-terminal",
        "apps",
        "workspace_apps_default_terminal",
        Some("workspace_apps_default_terminal_desc"),
        Text,
        &[k("default_terminal_app_id", "")],
    )
    .kw(&["open in terminal", "iterm", "ghostty", "wezterm"])
    .untracked(),
    def(
        "checkpoint-retention",
        "storage",
        "checkpoint_retention_title",
        None,
        Number,
        &[k("checkpoint_retention_count", "50")],
    )
    .kw(&["snapshots", "restore"]),
    def(
        "claudette-mcp",
        "experimental",
        "experimental_claudette_mcp",
        Some("experimental_claudette_mcp_desc"),
        Bool,
        &[k("claudette_mcp_enabled", "false")],
    ),
];

/// Stored app settings by key (missing = untouched).
pub type Values = HashMap<String, String>;

pub fn find_setting(id: &str) -> Option<&'static SettingDef> {
    SETTINGS.iter().find(|s| s.id == id)
}

/// The untouched stored value of a key the registry knows.
pub fn default_of(key: &str) -> &'static str {
    SETTINGS
        .iter()
        .flat_map(|d| d.keys.iter())
        .find(|k| k.key == key)
        .map(|k| k.default)
        .unwrap_or("")
}

pub fn default_bool(key: &str) -> bool {
    default_of(key) == "true"
}

/// The row itself, then the row that reveals it.
pub fn highlight_targets(id: &str) -> Vec<&'static str> {
    match find_setting(id) {
        Some(d) => std::iter::once(d.id).chain(d.revealed_by).collect(),
        None => Vec::new(),
    }
}

fn normalize(kind: Kind, raw: &str) -> String {
    if kind == Kind::Number
        && let Ok(n) = raw.trim().parse::<f64>()
        && n.is_finite()
    {
        // JS `String(Number(raw))`: "13.0" → "13", "1.00" → "1".
        return format_js_number(n);
    }
    raw.to_string()
}

fn format_js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn stored_or<'a>(values: &'a Values, key: &str, fallback: &'a str) -> &'a str {
    values.get(key).map(String::as_str).unwrap_or(fallback)
}

/// Does the stored value differ from the default?
pub fn is_modified(def: &SettingDef, values: &Values) -> bool {
    if !def.tracked {
        return false;
    }
    def.keys.iter().any(|k| {
        normalize(def.kind, stored_or(values, k.key, k.default)) != normalize(def.kind, k.default)
    })
}

/// One key against the raw value a section holds now.
pub fn is_key_modified(key: &str, raw: Option<&str>) -> bool {
    for def in SETTINGS {
        let Some(entry) = def.keys.iter().find(|k| k.key == key) else {
            continue;
        };
        if !def.tracked {
            return false;
        }
        let current = raw.unwrap_or(entry.default);
        return normalize(def.kind, current) != normalize(def.kind, entry.default);
    }
    false
}

pub fn modified_settings(values: &Values) -> Vec<&'static SettingDef> {
    SETTINGS.iter().filter(|d| is_modified(d, values)).collect()
}

/// Modified settings per section (only sections above zero).
pub fn modified_count_by_section(values: &Values) -> HashMap<&'static str, usize> {
    let mut out = HashMap::new();
    for d in modified_settings(values) {
        *out.entry(d.section).or_insert(0) += 1;
    }
    out
}

/// A setting's value as shown to the user.
pub fn format_value(def: &SettingDef, values: &Values) -> String {
    let Some(first) = def.keys.first() else {
        return String::new();
    };
    let raw = stored_or(values, first.key, first.default);
    let t = |k: &'static str| i18n::t("settings", k);
    if def.kind == Kind::Bool {
        return if raw == "true" {
            t("value_on")
        } else {
            t("value_off")
        }
        .to_string();
    }
    if let Some((_, label)) = def.options.iter().find(|(v, _)| *v == raw) {
        return t(label).to_string();
    }
    if def.id == "documents-cdn-allowlist"
        && let Ok(hosts) = serde_json::from_str::<Vec<String>>(raw)
    {
        return hosts.join(", ");
    }
    if def.id == "sound-volume" {
        let pct = raw
            .parse::<f64>()
            .map(|v| (v * 100.0).round())
            .unwrap_or(0.0);
        return format!("{pct}%");
    }
    if def.kind == Kind::Number {
        return match def.unit {
            Some(u) => format!("{raw} {u}"),
            None => raw.to_string(),
        };
    }
    if raw.is_empty() {
        return t("value_default").to_string();
    }
    raw.to_string()
}

/// "Agents › New chat defaults".
pub fn section_path(id: &str) -> String {
    let Some(s) = find_section(id) else {
        return id.to_string();
    };
    format!(
        "{} › {}",
        i18n::t("settings", s.group.label_key()),
        i18n::t("settings", s.label_key)
    )
}

#[derive(Debug, Clone)]
pub struct ResultRow {
    pub def: &'static SettingDef,
    pub label: &'static str,
    pub description: &'static str,
    pub value: String,
    pub modified: bool,
}

#[derive(Debug, Clone)]
pub struct ResultGroup {
    pub section_id: &'static str,
    pub path: String,
    /// The section itself matched (no row did).
    pub section_match: bool,
    pub rows: Vec<ResultRow>,
}

fn has(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(needle)
}

/// Search the sections and settings.
pub fn search(query: &str, values: &Values, modified_only: bool) -> Vec<ResultGroup> {
    let needle = query.trim().to_lowercase();
    let t = |k: &'static str| i18n::t("settings", k);
    let mut out = Vec::new();
    for section in SECTIONS {
        let name_hit = !needle.is_empty()
            && (has(t(section.label_key), &needle)
                || section.legacy_label_key.is_some_and(|l| has(t(l), &needle)));
        let alias_hit = !needle.is_empty() && section.keywords.iter().any(|k| has(k, &needle));
        let mut rows = Vec::new();
        for def in SETTINGS.iter().filter(|d| d.section == section.id) {
            let modified = is_modified(def, values);
            if modified_only && !modified {
                continue;
            }
            let label = t(def.label_key);
            let description = def.desc_key.map(t).unwrap_or("");
            let row_hit = needle.is_empty()
                || has(label, &needle)
                || has(description, &needle)
                || def.keywords.iter().any(|k| has(k, &needle));
            if !row_hit && !name_hit {
                continue;
            }
            rows.push(ResultRow {
                def,
                label,
                description,
                value: format_value(def, values),
                modified,
            });
        }
        let show_section = (name_hit || alias_hit) && !modified_only && rows.is_empty();
        if rows.is_empty() && !show_section {
            continue;
        }
        out.push(ResultGroup {
            section_id: section.id,
            path: section_path(section.id),
            section_match: show_section,
            rows,
        });
    }
    out
}

/// How many results a search has.
pub fn count_results(groups: &[ResultGroup]) -> usize {
    groups
        .iter()
        .map(|g| g.rows.len().max(usize::from(g.section_match)))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> Values {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn nav_order_matches_registry_ts() {
        let ids = |g| sections_in_group(g).map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(
            ids(Group::Agents),
            [
                "models",
                "new-chat-defaults",
                "pinned-prompts",
                "claude-flags",
                "documents",
                "automation",
                "experimental"
            ]
        );
        assert_eq!(
            ids(Group::Workspaces),
            ["git", "factories", "storage", "environment"]
        );
        assert_eq!(
            ids(Group::Interface),
            ["appearance", "editor", "keyboard", "notifications"]
        );
        assert_eq!(group_of_section("repo:abc"), Some(Group::Workspaces));
        // Every key the registry names resolves in the English catalog.
        crate::i18n::set_language("en");
        for s in SECTIONS {
            assert!(
                crate::i18n::try_t("settings", s.label_key).is_some(),
                "{}",
                s.id
            );
        }
        for d in SETTINGS {
            assert!(
                crate::i18n::try_t("settings", d.label_key).is_some(),
                "{}",
                d.id
            );
            if let Some(k) = d.desc_key {
                assert!(crate::i18n::try_t("settings", k).is_some(), "{}", d.id);
            }
        }
    }

    #[test]
    fn modified_counts_follow_defaults() {
        // The parity clone's 15 modified settings came from rows like these.
        let v = values(&[
            ("theme_dark", "brink"),
            ("ui_font_size", "15"),
            ("terminal_font_size", "13"),
            ("tool_display_mode", "inline"),
            ("extended_tool_call_output", "true"),
            ("rich_blocks_enabled", "true"), // equals the default
            ("default_model", "opus"),       // equals the default
            ("codex_enabled", "true"),
            ("worktree_base_dir", "/tmp/w"), // untracked
            ("cesp_volume", "1"),            // "1" == "1.00" as numbers
        ]);
        let counts = modified_count_by_section(&v);
        assert_eq!(counts.get("appearance"), Some(&5));
        assert_eq!(counts.get("models"), Some(&1));
        assert_eq!(counts.get("general"), None);
        assert_eq!(counts.get("notifications"), None);
        assert_eq!(modified_settings(&v).len(), 6);
        assert!(is_key_modified("ui_font_size", Some("15")));
        assert!(!is_key_modified("ui_font_size", Some("13.0")));
        assert!(!is_key_modified("worktree_base_dir", Some("/x")));
        assert!(!is_key_modified("unknown_key", Some("x")));
        // Either key of a two-key setting counts once.
        let two = values(&[("default_agent_backend", "codex")]);
        assert_eq!(
            modified_count_by_section(&two).get("new-chat-defaults"),
            Some(&1)
        );
    }

    #[test]
    fn search_matches_labels_keywords_and_sections() {
        crate::i18n::set_language("en");
        let v = values(&[("ui_font_size", "15")]);
        let hits = search("font", &v, false);
        let appearance = hits.iter().find(|g| g.section_id == "appearance").unwrap();
        assert!(appearance.rows.iter().any(|r| r.def.id == "ui-font-size"));
        assert_eq!(appearance.path, "Interface › Appearance");
        let ui = appearance
            .rows
            .iter()
            .find(|r| r.def.id == "ui-font-size")
            .unwrap();
        assert!(ui.modified);
        assert_eq!(ui.value, "15 px");
        // Keyword alias on a section with no matching rows → section match.
        let loops = search("routines", &v, false);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].section_id, "automation");
        assert!(loops[0].section_match);
        assert_eq!(count_results(&loops), 1);
        // Modified only: just modified rows, no section-only matches.
        let only = search("", &v, true);
        assert_eq!(count_results(&only), 1);
        assert!(search("routines", &v, true).is_empty());
        assert!(search("zzzz-nothing", &v, false).is_empty());
    }

    #[test]
    fn values_format_like_format_setting_value() {
        crate::i18n::set_language("en");
        let v = values(&[
            ("cesp_volume", "0.5"),
            ("tool_display_mode", "inline"),
            ("documents_cdn_allowlist", r#"["a.com","b.com"]"#),
        ]);
        let f = |id| format_value(find_setting(id).unwrap(), &v);
        assert_eq!(f("sound-volume"), "50%");
        assert_eq!(f("group-tool-calls"), "Off");
        assert_eq!(f("documents-cdn-allowlist"), "a.com, b.com");
        assert_eq!(f("rich-blocks"), "On");
        assert_eq!(f("notification-command"), "Default");
        assert_eq!(f("ci-cooldown"), "300 s");
        assert_eq!(highlight_targets("ci-model"), ["ci-model", "ci-auto-fix"]);
        assert_eq!(default_of("checkpoint_retention_count"), "50");
        assert!(default_bool("rich_blocks_enabled"));
    }
}
