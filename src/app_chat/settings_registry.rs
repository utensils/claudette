//! Curated, strongly-typed registry of user-facing `app_settings` keys that
//! Claudette Chat is allowed to inspect and update.
//!
//! Every key name, allowed value set, numeric range, and default value here
//! mirrors the actual keys read/written by `src/ui/src/App.tsx`,
//! `src/ui/src/components/settings/registry.ts`,
//! `src/ui/src/utils/fontSettings.ts`, `src-tauri/src/commands/settings.rs`,
//! `src-tauri/src/tray.rs`, and `src/i18n/mod.rs`.
//!
//! Security-sensitive settings (shell notification commands, credentials,
//! backend secrets, or internal migration flags) are intentionally excluded.

use serde::{Deserialize, Serialize};

use crate::db::Database;

/// Type and validation constraints for an `app_settings` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Enum(&'static [&'static str]),
    Integer { min: i64, max: i64 },
    String { allow_empty: bool },
}

impl SettingKind {
    pub fn as_kind_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Enum(_) => "enum",
            Self::Integer { .. } => "integer",
            Self::String { .. } => "string",
        }
    }
}

/// Static specification of one user-configurable setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub category: &'static str,
    pub kind: SettingKind,
    pub default_value: &'static str,
}

/// Materialized view of a setting returned by [`snapshot_settings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingSnapshot {
    pub key: String,
    pub label: String,
    pub category: String,
    pub description: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_values: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    pub current_value: String,
    pub default_value: String,
    pub is_default: bool,
}

const THEME_MODES: &[&str] = &["system", "dark", "light"];
const TOOL_DISPLAY_MODES: &[&str] = &["grouped", "inline"];
const TRAY_ICON_STYLES: &[&str] = &["auto", "light", "dark", "color"];
const LANGUAGES: &[&str] = &["en", "es", "pt-BR", "ja", "zh-CN", "de", "fr"];
const EFFORT_LEVELS: &[&str] = &["auto", "low", "medium", "high", "xhigh", "max"];
const EDITOR_GUTTER_BASES: &[&str] = &["head", "merge_base"];
const DOCUMENTS_ARTIFACTS_MODES: &[&str] = &["prefer_documents", "agent_chooses", "artifacts_off"];
const GIT_BRANCH_PREFIX_MODES: &[&str] = &["username", "custom", "none"];

static SPECS: &[SettingSpec] = &[
    // --- Appearance ---
    SettingSpec {
        key: "theme_mode",
        label: "Theme mode",
        description: "Color appearance mode: follow the OS (`system`), always `dark`, or always `light`.",
        category: "appearance",
        kind: SettingKind::Enum(THEME_MODES),
        default_value: "dark",
    },
    SettingSpec {
        key: "theme_dark",
        label: "Dark theme",
        description: "Theme ID used when dark mode is active (e.g. `default-dark`).",
        category: "appearance",
        kind: SettingKind::String { allow_empty: false },
        default_value: "default-dark",
    },
    SettingSpec {
        key: "theme_light",
        label: "Light theme",
        description: "Theme ID used when light mode is active (e.g. `default-light`).",
        category: "appearance",
        kind: SettingKind::String { allow_empty: false },
        default_value: "default-light",
    },
    SettingSpec {
        key: "ui_font_size",
        label: "UI font size",
        description: "Base interface font size in pixels (10 to 20).",
        category: "appearance",
        kind: SettingKind::Integer { min: 10, max: 20 },
        default_value: "13",
    },
    SettingSpec {
        key: "terminal_font_size",
        label: "Terminal font size",
        description: "Embedded terminal font size in pixels (8 to 32).",
        category: "appearance",
        kind: SettingKind::Integer { min: 8, max: 32 },
        default_value: "11",
    },
    SettingSpec {
        key: "font_family_sans",
        label: "Interface font",
        description: "Custom sans-serif font family for the UI; empty uses the built-in default.",
        category: "appearance",
        kind: SettingKind::String { allow_empty: true },
        default_value: "",
    },
    SettingSpec {
        key: "font_family_mono",
        label: "Monospace font",
        description: "Custom monospace font family for code and terminals; empty uses the built-in default.",
        category: "appearance",
        kind: SettingKind::String { allow_empty: true },
        default_value: "",
    },
    SettingSpec {
        key: "tool_display_mode",
        label: "Tool call display mode",
        description: "How tool calls are rendered in chat: `grouped` (collapsed summary) or `inline`.",
        category: "appearance",
        kind: SettingKind::Enum(TOOL_DISPLAY_MODES),
        default_value: "grouped",
    },
    SettingSpec {
        key: "extended_tool_call_output",
        label: "Extended tool call output",
        description: "Show expandable, copyable input/output details beneath tool call rows.",
        category: "appearance",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "rich_blocks_enabled",
        label: "Rich data blocks",
        description: "Render rich fenced data/decision blocks (metrics, charts, tables, choices) in chat.",
        category: "appearance",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    SettingSpec {
        key: "show_sidebar_running_commands",
        label: "Show sidebar running commands",
        description: "Show currently running terminal commands under each workspace in the sidebar.",
        category: "appearance",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    // --- Agents / New Chat Defaults ---
    SettingSpec {
        key: "default_agent_backend",
        label: "Default agent backend",
        description: "Backend ID used for newly created chats (e.g. `anthropic`, `codex`, `antigravity`).",
        category: "agents",
        kind: SettingKind::String { allow_empty: false },
        default_value: "anthropic",
    },
    SettingSpec {
        key: "default_model",
        label: "Default model",
        description: "Model ID used for newly created chats (e.g. `opus`, `sonnet`).",
        category: "agents",
        kind: SettingKind::String { allow_empty: false },
        default_value: "opus",
    },
    SettingSpec {
        key: "default_effort",
        label: "Default effort level",
        description: "Reasoning effort level for new chats.",
        category: "agents",
        kind: SettingKind::Enum(EFFORT_LEVELS),
        default_value: "auto",
    },
    SettingSpec {
        key: "default_thinking",
        label: "Default extended thinking",
        description: "Enable extended thinking by default in new chats.",
        category: "agents",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "default_show_thinking",
        label: "Show thinking by default",
        description: "Expand thinking/reasoning blocks by default in new chats.",
        category: "agents",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "default_plan_mode",
        label: "Default plan mode",
        description: "Start new chats in plan mode by default.",
        category: "agents",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "default_fast_mode",
        label: "Default fast mode",
        description: "Enable fast mode by default in new chats.",
        category: "agents",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "default_chrome",
        label: "Default Chrome integration",
        description: "Enable Claude Chrome integration by default in new chats.",
        category: "agents",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "team_agent_session_tabs_enabled",
        label: "Team agent session tabs",
        description: "Show separate tabs for team subagent sessions.",
        category: "agents",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    // --- General ---
    SettingSpec {
        key: "worktree_base_dir",
        label: "Worktree base directory",
        description: "Directory where Claudette creates git worktrees; empty uses the default location.",
        category: "general",
        kind: SettingKind::String { allow_empty: true },
        default_value: "",
    },
    SettingSpec {
        key: "tray_enabled",
        label: "System tray icon",
        description: "Show the Claudette icon in the OS menu bar / system tray.",
        category: "general",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    SettingSpec {
        key: "tray_icon_style",
        label: "Tray icon style",
        description: "Icon rendering style in the menu bar / system tray.",
        category: "general",
        kind: SettingKind::Enum(TRAY_ICON_STYLES),
        default_value: "auto",
    },
    SettingSpec {
        key: "language",
        label: "Interface language",
        description: "Display language for the Claudette UI and system tray.",
        category: "general",
        kind: SettingKind::Enum(LANGUAGES),
        default_value: "en",
    },
    SettingSpec {
        key: "claudette_terminal_enabled",
        label: "Claudette Terminal",
        description: "Show the read-only Claudette Terminal mirroring provisioning and agent shell output.",
        category: "general",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    SettingSpec {
        key: "archive_on_merge",
        label: "Archive workspace on merge",
        description: "Automatically archive a workspace once its pull request is merged.",
        category: "general",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    // --- Editor ---
    SettingSpec {
        key: "editor_git_gutter_base",
        label: "Editor git gutter base",
        description: "Compare Monaco gutter diff markers against `head` or `merge_base`.",
        category: "editor",
        kind: SettingKind::Enum(EDITOR_GUTTER_BASES),
        default_value: "head",
    },
    SettingSpec {
        key: "editor_minimap_enabled",
        label: "Editor minimap",
        description: "Show the code minimap in the built-in file viewer.",
        category: "editor",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "editor_word_wrap",
        label: "Editor word wrap",
        description: "Soft-wrap long lines in the built-in file viewer.",
        category: "editor",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    SettingSpec {
        key: "editor_line_numbers",
        label: "Editor line numbers",
        description: "Show line numbers in the built-in file viewer.",
        category: "editor",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    SettingSpec {
        key: "editor_reveal_active_file_in_tree",
        label: "Reveal active file in tree",
        description: "Automatically highlight and scroll to the active file in the file tree.",
        category: "editor",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    // --- Documents ---
    SettingSpec {
        key: "documents_enabled",
        label: "Claudette documents",
        description: "Allow agents to publish reusable self-contained HTML documents.",
        category: "documents",
        kind: SettingKind::Bool,
        default_value: "true",
    },
    SettingSpec {
        key: "documents_claude_artifacts_mode",
        label: "Documents vs. Claude artifacts",
        description: "How Claude Code sessions choose between Claudette documents and Claude artifacts.",
        category: "documents",
        kind: SettingKind::Enum(DOCUMENTS_ARTIFACTS_MODES),
        default_value: "prefer_documents",
    },
    // --- Notifications ---
    SettingSpec {
        key: "factory_subagent_notifications",
        label: "Factory subagent notifications",
        description: "Play sounds, notifications, and unread badges for individual factory worker/reviewer completions.",
        category: "notifications",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "cesp_muted",
        label: "Mute notification sounds",
        description: "Mute all notification sound playback.",
        category: "notifications",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    // --- Git ---
    SettingSpec {
        key: "git_delete_branch_on_archive",
        label: "Delete branch on archive",
        description: "Delete the local git branch when archiving a workspace.",
        category: "git",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    SettingSpec {
        key: "git_branch_prefix_mode",
        label: "Git branch prefix mode",
        description: "Prefix style for auto-created workspace branches (`username`, `custom`, or `none`).",
        category: "git",
        kind: SettingKind::Enum(GIT_BRANCH_PREFIX_MODES),
        default_value: "username",
    },
    SettingSpec {
        key: "project_view_issues_prs_enabled",
        label: "Project view open issues",
        description: "List open issues alongside pull requests on the repository overview page.",
        category: "git",
        kind: SettingKind::Bool,
        default_value: "false",
    },
    // --- Storage ---
    SettingSpec {
        key: "checkpoint_retention_count",
        label: "Checkpoint retention count",
        description: "Maximum number of file checkpoints retained per workspace (1 to 1000).",
        category: "storage",
        kind: SettingKind::Integer { min: 1, max: 1000 },
        default_value: "50",
    },
    // --- Experimental ---
    SettingSpec {
        key: "claudette_mcp_enabled",
        label: "Claudette MCP interaction tools",
        description: "Enable experimental agent-initiated interaction tools (`ask_user`, `request_review`, `present_conclusion`).",
        category: "experimental",
        kind: SettingKind::Bool,
        default_value: "false",
    },
];

/// Return all settings registered for Claudette Chat.
pub fn all_specs() -> &'static [SettingSpec] {
    SPECS
}

/// Look up a setting specification by its exact `app_settings` key.
pub fn find_spec(key: &str) -> Option<&'static SettingSpec> {
    SPECS.iter().find(|s| s.key == key)
}

/// Validate and normalize a value for `key`. Returns the canonical string to
/// persist into `app_settings`, or a clear user/agent-facing error message.
pub fn validate_setting_value(key: &str, value: &str) -> Result<String, String> {
    let spec = find_spec(key).ok_or_else(|| {
        format!(
            "setting {key:?} is not configurable via Claudette Chat; call claudette_list_settings to see supported keys"
        )
    })?;

    let trimmed = value.trim();
    match spec.kind {
        SettingKind::Bool => match trimmed.to_ascii_lowercase().as_str() {
            "true" => Ok("true".to_string()),
            "false" => Ok("false".to_string()),
            _ => Err(format!(
                "setting {key:?} expects a boolean (`true` or `false`), got {value:?}"
            )),
        },
        SettingKind::Enum(allowed) => {
            if let Some(&exact) = allowed.iter().find(|&&v| v == trimmed) {
                return Ok(exact.to_string());
            }
            if let Some(&matched) = allowed.iter().find(|&&v| v.eq_ignore_ascii_case(trimmed)) {
                return Ok(matched.to_string());
            }
            Err(format!(
                "setting {key:?} must be one of [{}], got {value:?}",
                allowed.join(", ")
            ))
        }
        SettingKind::Integer { min, max } => {
            let parsed = trimmed.parse::<i64>().map_err(|_| {
                format!("setting {key:?} expects an integer between {min} and {max}, got {value:?}")
            })?;
            if parsed < min || parsed > max {
                return Err(format!(
                    "setting {key:?} must be between {min} and {max}, got {parsed}"
                ));
            }
            Ok(parsed.to_string())
        }
        SettingKind::String { allow_empty } => {
            if trimmed.chars().any(|c| c.is_control()) {
                return Err(format!(
                    "setting {key:?} must not contain control characters"
                ));
            }
            if !allow_empty && trimmed.is_empty() {
                return Err(format!("setting {key:?} cannot be empty"));
            }
            Ok(trimmed.to_string())
        }
    }
}

/// Read the current value of every registered setting from `db`, falling back
/// to each setting's documented default when unset.
pub fn snapshot_settings(db: &Database) -> Vec<SettingSnapshot> {
    SPECS
        .iter()
        .map(|spec| {
            let stored = db.get_app_setting(spec.key).ok().flatten();
            let current_value = stored.as_deref().unwrap_or(spec.default_value).to_string();
            let is_default = stored.is_none() || current_value == spec.default_value;
            let (allowed_values, min, max) = match spec.kind {
                SettingKind::Bool => (Some(vec!["true".into(), "false".into()]), None, None),
                SettingKind::Enum(values) => (
                    Some(values.iter().map(|v| (*v).to_string()).collect()),
                    None,
                    None,
                ),
                SettingKind::Integer { min, max } => (None, Some(min), Some(max)),
                SettingKind::String { .. } => (None, None, None),
            };
            SettingSnapshot {
                key: spec.key.to_string(),
                label: spec.label.to_string(),
                category: spec.category.to_string(),
                description: spec.description.to_string(),
                kind: spec.kind.as_kind_str().to_string(),
                allowed_values,
                min,
                max,
                current_value,
                default_value: spec.default_value.to_string(),
                is_default,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Claudette Chat never configures the relay or who may reach this
    /// machine: the settings a remote caller may not write are not its
    /// to write either (D79).
    #[test]
    fn no_spec_is_a_relay_or_remote_access_setting() {
        for spec in all_specs() {
            assert!(
                crate::remote_access::check_remote_setting_write(spec.key).is_ok(),
                "{}",
                spec.key
            );
        }
        for key in ["relay_enabled", "relay_url", "Relay_Enabled"] {
            assert!(find_spec(key).is_none(), "{key}");
            assert!(validate_setting_value(key, "true").is_err(), "{key}");
        }
    }

    #[test]
    fn all_specs_have_unique_keys_and_valid_defaults() {
        let mut seen = HashSet::new();
        for spec in all_specs() {
            assert!(
                seen.insert(spec.key),
                "duplicate setting key in registry: {}",
                spec.key
            );
            assert!(!spec.label.is_empty(), "{} missing label", spec.key);
            assert!(
                !spec.description.is_empty(),
                "{} missing description",
                spec.key
            );
            assert!(!spec.category.is_empty(), "{} missing category", spec.key);
            let normalized = validate_setting_value(spec.key, spec.default_value)
                .unwrap_or_else(|e| panic!("default for {} failed validation: {e}", spec.key));
            assert_eq!(
                normalized, spec.default_value,
                "default for {} is not canonical",
                spec.key
            );
        }
    }

    #[test]
    fn validates_bool_enum_integer_and_string_settings() {
        // Bool normalization
        assert_eq!(
            validate_setting_value("tray_enabled", "TRUE").unwrap(),
            "true"
        );
        assert_eq!(
            validate_setting_value("tray_enabled", " false ").unwrap(),
            "false"
        );
        assert!(validate_setting_value("tray_enabled", "yes").is_err());

        // Enum exact & case-insensitive canonicalization
        assert_eq!(
            validate_setting_value("theme_mode", "system").unwrap(),
            "system"
        );
        assert_eq!(
            validate_setting_value("theme_mode", "LIGHT").unwrap(),
            "light"
        );
        assert_eq!(
            validate_setting_value("language", "pt-br").unwrap(),
            "pt-BR"
        );
        assert_eq!(
            validate_setting_value("language", "zh-cn").unwrap(),
            "zh-CN"
        );
        assert!(validate_setting_value("theme_mode", "neon").is_err());

        // Integer bounds
        assert_eq!(validate_setting_value("ui_font_size", "10").unwrap(), "10");
        assert_eq!(
            validate_setting_value("ui_font_size", " 20 ").unwrap(),
            "20"
        );
        assert!(validate_setting_value("ui_font_size", "9").is_err());
        assert!(validate_setting_value("ui_font_size", "21").is_err());
        assert!(validate_setting_value("ui_font_size", "13.5").is_err());
        assert_eq!(
            validate_setting_value("terminal_font_size", "8").unwrap(),
            "8"
        );
        assert_eq!(
            validate_setting_value("terminal_font_size", "32").unwrap(),
            "32"
        );
        assert!(validate_setting_value("terminal_font_size", "7").is_err());
        assert!(validate_setting_value("terminal_font_size", "33").is_err());

        // String allow_empty vs non-empty & control chars
        assert_eq!(
            validate_setting_value("worktree_base_dir", "  ").unwrap(),
            ""
        );
        assert_eq!(
            validate_setting_value("worktree_base_dir", " /tmp/wt ").unwrap(),
            "/tmp/wt"
        );
        assert!(validate_setting_value("theme_dark", "   ").is_err());
        assert!(validate_setting_value("theme_dark", "dark\nmode").is_err());
    }

    #[test]
    fn excludes_dangerous_and_unknown_keys() {
        for forbidden in [
            "notification_command",
            "api_key",
            "unknown_key",
            "editor_line_numbers_enabled",
            "disable_1m_context",
        ] {
            assert!(
                find_spec(forbidden).is_none(),
                "{forbidden} must not be in registry"
            );
            assert!(validate_setting_value(forbidden, "true").is_err());
        }
        // Actual persisted key for line numbers is `editor_line_numbers`.
        assert!(find_spec("editor_line_numbers").is_some());
    }

    #[test]
    fn snapshot_settings_reads_db_values_and_defaults() {
        let db = Database::open_in_memory().unwrap();
        db.set_app_setting("theme_mode", "light").unwrap();
        db.set_app_setting("ui_font_size", "16").unwrap();

        let snap = snapshot_settings(&db);
        assert_eq!(snap.len(), all_specs().len());

        let theme = snap.iter().find(|s| s.key == "theme_mode").unwrap();
        assert_eq!(theme.current_value, "light");
        assert_eq!(theme.default_value, "dark");
        assert!(!theme.is_default);
        assert_eq!(
            theme.allowed_values.as_deref(),
            Some(
                &[
                    "system".to_string(),
                    "dark".to_string(),
                    "light".to_string()
                ][..]
            )
        );

        let font = snap.iter().find(|s| s.key == "ui_font_size").unwrap();
        assert_eq!(font.current_value, "16");
        assert_eq!(font.min, Some(10));
        assert_eq!(font.max, Some(20));
        assert!(!font.is_default);

        let tray = snap.iter().find(|s| s.key == "tray_enabled").unwrap();
        assert_eq!(tray.current_value, "true");
        assert!(tray.is_default);
    }
}
