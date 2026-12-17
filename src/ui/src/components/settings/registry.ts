// Settings registry: the one list of Settings sections (with their nav group
// and search aliases) and of the searchable settings inside them.
//
// Pure data and helpers, no React, so the nav, the search box and the
// "Modified only" filter all read the same source and tests can pin it.
//
// Defaults live here as the exact strings the section code treats as "unset"
// (the value a fresh install behaves as). Each default is pinned against the
// section's own constant in `registry.test.ts`.
// Pinned against `utils/fontSettings` by registry.test.ts. Not imported here so
// the registry stays free of the i18n and store modules that file pulls in.
const UI_FONT_SIZE_DEFAULT = 13;
const TERMINAL_FONT_SIZE_DEFAULT = 11;
// Mirrors `DEFAULT_CDN_ALLOWLIST` in `src/documents/settings.rs`, serialized the
// way the core stores it, so an untouched or restored list is not "modified".
const DEFAULT_DOCUMENTS_CDN_ALLOWLIST =
  '["cdn.jsdelivr.net","cdnjs.cloudflare.com","unpkg.com"]';

export type SettingsGroupId = "agents" | "workspaces" | "interface" | "system";

export interface SettingsGroupDef {
  id: SettingsGroupId;
  /** `settings` namespace key for the group heading. */
  labelKey: string;
}

export const SETTINGS_GROUPS: readonly SettingsGroupDef[] = [
  { id: "agents", labelKey: "nav_group_agents" },
  { id: "workspaces", labelKey: "nav_group_workspaces" },
  { id: "interface", labelKey: "nav_group_interface" },
  { id: "system", labelKey: "nav_group_system" },
];

export interface SettingsSectionDef {
  /** Persisted in `settingsSection`; never renamed. */
  id: string;
  group: SettingsGroupId;
  /** Current sentence-case label key (`settings` namespace). */
  labelKey: string;
  /** The label key the section carried before the regroup; searchable alias. */
  legacyLabelKey?: string;
  /** Extra search aliases (literal English words, matched case-insensitively). */
  keywords: readonly string[];
}

// Order is the nav order inside each group.
export const SETTINGS_SECTIONS: readonly SettingsSectionDef[] = [
  // Agents
  {
    id: "models",
    group: "agents",
    labelKey: "nav_models_providers",
    legacyLabelKey: "nav_models",
    keywords: [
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
  },
  {
    id: "new-chat-defaults",
    group: "agents",
    labelKey: "nav_new_chat_defaults",
    keywords: ["default model", "effort", "thinking", "plan mode", "fast mode", "chrome", "team agents", "models"],
  },
  {
    id: "pinned-prompts",
    group: "agents",
    labelKey: "nav_pinned_prompts_sentence",
    legacyLabelKey: "nav_pinned_prompts",
    keywords: ["prompts", "pills", "quick prompts", "snippets"],
  },
  {
    id: "claude-flags",
    group: "agents",
    labelKey: "nav_claude_cli_flags",
    legacyLabelKey: "nav_claude_flags",
    keywords: ["claude cli", "flags", "arguments", "permissions", "settings json"],
  },
  {
    id: "documents",
    group: "agents",
    labelKey: "nav_documents",
    keywords: ["html", "reports", "artifacts", "cdn", "publish", "claude artifacts"],
  },
  { id: "automation", group: "agents", labelKey: "nav_automation", keywords: ["schedule", "routines", "wakeups", "cron", "loops"] },
  { id: "experimental", group: "agents", labelKey: "nav_experimental", keywords: ["mcp", "labs", "beta", "claudette mcp"] },
  // Workspaces
  {
    id: "git",
    group: "workspaces",
    labelKey: "nav_git_branches",
    legacyLabelKey: "nav_git",
    keywords: ["branch", "prefix", "ci", "auto-fix", "archive", "pull request", "scm"],
  },
  {
    id: "factories",
    group: "workspaces",
    labelKey: "nav_factories",
    keywords: ["factory", "recipe", "templates", "roles", "lead", "workers", "reviewers"],
  },
  {
    id: "storage",
    group: "workspaces",
    labelKey: "nav_storage_worktrees",
    legacyLabelKey: "nav_storage",
    keywords: ["worktree", "disk", "checkpoints", "retention", "cleanup", "orphan"],
  },
  {
    id: "sleep",
    group: "workspaces",
    labelKey: "nav_sleep",
    keywords: ["auto-sleep", "idle", "wake", "schedule", "waiting", "suspend", "hibernate"],
  },
  { id: "environment", group: "workspaces", labelKey: "nav_environment", keywords: ["env", "direnv", "mise", "dotenv", "nix", "shell", "variables"] },
  // Interface
  { id: "appearance", group: "interface", labelKey: "nav_appearance", keywords: ["theme", "font", "dark", "light", "color", "size", "tool calls"] },
  { id: "editor", group: "interface", labelKey: "nav_editor", keywords: ["gutter", "minimap", "word wrap", "monaco"] },
  { id: "keyboard", group: "interface", labelKey: "nav_keyboard", keywords: ["shortcuts", "hotkeys", "keybindings", "voice"] },
  {
    id: "notifications",
    group: "interface",
    labelKey: "nav_notifications_sounds",
    legacyLabelKey: "nav_notifications",
    keywords: ["sound", "volume", "mute", "alerts", "openpeon", "pack", "command"],
  },
  // System
  {
    id: "general",
    group: "system",
    labelKey: "nav_general_updates",
    legacyLabelKey: "nav_general",
    keywords: ["update", "channel", "nightly", "tray", "language", "version", "worktree directory", "archive on merge"],
  },
  { id: "apps", group: "system", labelKey: "nav_apps", keywords: ["open in", "terminal", "editor apps", "workspace apps"] },
  {
    id: "cli",
    group: "system",
    labelKey: "nav_command_line",
    legacyLabelKey: "nav_cli",
    keywords: ["claudette cli", "path", "install", "terminal command"],
  },
  { id: "plugins", group: "system", labelKey: "nav_plugins", keywords: ["lua", "scm", "env provider", "extensions"] },
  {
    id: "claude-code-plugins",
    group: "system",
    labelKey: "nav_claude_code_plugins_sentence",
    legacyLabelKey: "nav_claude_code_plugins",
    keywords: ["marketplace", "skills", "claude code plugins"],
  },
  { id: "community", group: "system", labelKey: "nav_community", keywords: ["registry", "share", "install plugins", "themes"] },
  { id: "diagnostics", group: "system", labelKey: "nav_diagnostics", keywords: ["logs", "debug", "report", "health"] },
  { id: "help", group: "system", labelKey: "nav_help", keywords: ["shortcuts", "changelog", "docs", "about", "support"] },
];

/** Prefix of per-repository section ids (`repo:<id>`). */
export const REPO_SECTION_PREFIX = "repo:";

/** Group that holds a section id, including dynamic `repo:<id>` ids. */
export function groupOfSection(sectionId: string): SettingsGroupId | null {
  if (sectionId.startsWith(REPO_SECTION_PREFIX)) return "workspaces";
  return SETTINGS_SECTIONS.find((s) => s.id === sectionId)?.group ?? null;
}

export function sectionsInGroup(group: SettingsGroupId): SettingsSectionDef[] {
  return SETTINGS_SECTIONS.filter((s) => s.group === group);
}

export function findSection(sectionId: string): SettingsSectionDef | undefined {
  return SETTINGS_SECTIONS.find((s) => s.id === sectionId);
}

/** Sections whose settings have per-repository storage (decision D1). */
export const REPO_SCOPED_SECTIONS: readonly string[] = ["pinned-prompts"];

export function sectionHasRepoScope(sectionId: string): boolean {
  return sectionId.startsWith(REPO_SECTION_PREFIX) || REPO_SCOPED_SECTIONS.includes(sectionId);
}

// ---- Searchable settings -------------------------------------------------

export type SettingKind = "bool" | "enum" | "number" | "text";

export interface SettingDef {
  /** Stable id; also the `data-setting-id` of the row. */
  id: string;
  section: string;
  labelKey: string;
  /** Optional description key (omit when the text needs interpolation). */
  descKey?: string;
  keywords?: readonly string[];
  kind: SettingKind;
  /**
   * App-setting keys that hold this setting and the stored value each one has
   * when untouched. A missing key means "default". More than one key means the
   * setting is modified if any of them differs.
   */
  keys: readonly { key: string; default: string }[];
  /** Enum values -> label keys, used to render the current value. */
  optionLabelKeys?: Readonly<Record<string, string>>;
  /** Unit appended to a number value ("px", "s"). */
  unit?: string;
  /**
   * False when the value has no fixed default (it is derived, or "unset" means
   * "pick for me"). The setting is searchable and shows its value but is never
   * counted as modified.
   */
  tracked?: boolean;
  /**
   * The row only renders while another setting is on (or lives inside its
   * row). Opening a hit highlights that setting's row instead.
   */
  revealedBy?: string;
  /**
   * False when putting the default back needs more than writing the keys
   * (confirmation dialogs, cleanup). The row still shows "Modified".
   */
  resettable?: boolean;
  /** Store/DOM syncing after the stored keys were reset. */
  afterReset?: (fx: ResetEffects) => void | Promise<unknown>;
}

/** Side effects a reset needs beyond writing the app-setting keys. */
export interface ResetEffects {
  setDefaultAgentBackendId(id: string): void;
  /** Keep default effort and fast mode valid after the default model changed. */
  normalizeDefaultsForModel(model: string, backendId: string): Promise<void>;
  setClaudetteTerminalEnabled(enabled: boolean): void;
  setUiFontSize(size: number): void;
  setTerminalFontSize(size: number): void;
  setToolDisplayMode(mode: "grouped" | "inline"): void;
  setExtendedToolCallOutput(enabled: boolean): void;
  setRichBlocksEnabled(enabled: boolean): void;
  setFactorySubagentNotifications(enabled: boolean): void;
  setShowSidebarRunningCommands(enabled: boolean): void;
  setEditorGitGutterBase(base: "head" | "merge_base"): void;
  setEditorMinimapEnabled(enabled: boolean): void;
  setRevealActiveFileInTree(enabled: boolean): void;
  setClaudetteMcpEnabled(enabled: boolean): void;
  setProjectViewIssuesPrsEnabled(enabled: boolean): void;
  changeLanguage(lang: string): Promise<unknown> | void;
}

const bool = (key: string, defaultValue: "true" | "false") => [{ key, default: defaultValue }] as const;

export const SETTINGS: readonly SettingDef[] = [
  // New chat defaults
  {
    id: "default-model",
    section: "new-chat-defaults",
    labelKey: "models_default_model",
    descKey: "models_default_model_desc",
    keywords: ["model", "opus", "sonnet", "agent", "harness", "backend"],
    kind: "text",
    keys: [
      { key: "default_model", default: "opus" },
      { key: "default_agent_backend", default: "anthropic" },
    ],
    afterReset: async (fx) => {
      fx.setDefaultAgentBackendId("anthropic");
      // Same effort / fast mode normalisation the picker applies.
      await fx.normalizeDefaultsForModel("opus", "anthropic");
    },
  },
  {
    id: "default-effort",
    section: "new-chat-defaults",
    labelKey: "models_default_effort",
    descKey: "models_default_effort_desc",
    keywords: ["reasoning", "intelligence", "thinking budget"],
    kind: "enum",
    keys: [{ key: "default_effort", default: "auto" }],
  },
  {
    id: "default-show-thinking",
    section: "new-chat-defaults",
    labelKey: "models_show_thinking",
    descKey: "models_show_thinking_desc",
    keywords: ["reasoning", "codex"],
    kind: "bool",
    keys: bool("default_show_thinking", "false"),
  },
  {
    id: "default-plan-mode",
    section: "new-chat-defaults",
    labelKey: "models_default_plan_mode",
    descKey: "models_default_plan_mode_desc",
    kind: "bool",
    keys: bool("default_plan_mode", "false"),
  },
  {
    id: "default-fast-mode",
    section: "new-chat-defaults",
    labelKey: "models_default_fast_mode",
    descKey: "models_default_fast_mode_desc",
    kind: "bool",
    keys: bool("default_fast_mode", "false"),
  },
  {
    id: "team-agent-session-tabs",
    section: "new-chat-defaults",
    labelKey: "models_team_agent_session_tabs",
    descKey: "models_team_agent_session_tabs_desc",
    keywords: ["team agents", "subagents", "tabs"],
    kind: "bool",
    keys: bool("team_agent_session_tabs_enabled", "true"),
  },
  {
    id: "default-chrome",
    section: "new-chat-defaults",
    labelKey: "models_chrome",
    descKey: "models_chrome_desc",
    keywords: ["browser", "extension"],
    kind: "bool",
    keys: bool("default_chrome", "false"),
  },
  // New chat defaults: the thinking switch lives inside the default model row.
  {
    id: "default-thinking",
    section: "new-chat-defaults",
    labelKey: "models_default_thinking",
    descKey: "models_default_thinking_desc",
    keywords: ["extended thinking", "reasoning"],
    kind: "bool",
    keys: bool("default_thinking", "false"),
    revealedBy: "default-model",
  },
  // Models and providers
  {
    id: "alternative-backends",
    section: "models",
    labelKey: "models_alternative_backends",
    descKey: "models_alternative_backends_desc",
    keywords: ["providers", "ollama", "openai", "gateway"],
    kind: "bool",
    keys: bool("alternative_backends_enabled", "false"),
    resettable: false,
  },
  {
    id: "codex",
    section: "models",
    labelKey: "models_codex",
    descKey: "models_codex_desc",
    keywords: ["openai", "gpt"],
    kind: "bool",
    keys: bool("codex_enabled", "false"),
    resettable: false,
  },
  {
    id: "antigravity",
    section: "models",
    labelKey: "models_antigravity",
    descKey: "models_antigravity_desc",
    keywords: ["agy", "google", "gemini", "providers"],
    kind: "bool",
    keys: bool("antigravity_enabled", "false"),
    resettable: false,
  },
  // General and updates
  {
    id: "update-channel",
    section: "general",
    labelKey: "general_update_channel",
    keywords: ["stable", "nightly", "updates"],
    kind: "enum",
    keys: [{ key: "update_channel", default: "stable" }],
    optionLabelKeys: { stable: "general_channel_stable", nightly: "general_channel_nightly" },
    // Nightly opt-in goes through a confirmation modal.
    resettable: false,
  },
  {
    id: "worktree-base-dir",
    section: "general",
    labelKey: "general_worktree_dir",
    descKey: "general_worktree_desc",
    keywords: ["workspaces folder", "path"],
    kind: "text",
    keys: [{ key: "worktree_base_dir", default: "" }],
    tracked: false,
  },
  // Appearance
  {
    id: "color-theme",
    section: "appearance",
    labelKey: "appearance_follow_system",
    descKey: "appearance_follow_system_desc",
    keywords: ["theme", "dark mode", "light mode", "color theme"],
    kind: "enum",
    keys: [{ key: "theme_mode", default: "dark" }],
    resettable: false,
  },
  {
    id: "dark-theme",
    section: "appearance",
    labelKey: "appearance_dark_theme",
    descKey: "appearance_color_theme_desc",
    keywords: ["theme", "colors"],
    kind: "text",
    keys: [{ key: "theme_dark", default: "default-dark" }],
    resettable: false,
  },
  {
    id: "light-theme",
    section: "appearance",
    labelKey: "appearance_light_theme",
    descKey: "appearance_color_theme_desc",
    keywords: ["theme", "colors"],
    kind: "text",
    keys: [{ key: "theme_light", default: "default-light" }],
    resettable: false,
  },
  {
    id: "interface-font",
    section: "appearance",
    labelKey: "appearance_interface_font",
    descKey: "appearance_interface_font_desc",
    keywords: ["font", "typeface", "sans"],
    kind: "text",
    keys: [{ key: "font_family_sans", default: "" }],
    resettable: false,
  },
  {
    id: "monospace-font",
    section: "appearance",
    labelKey: "appearance_monospace_font",
    descKey: "appearance_monospace_font_desc",
    keywords: ["font", "typeface", "code", "terminal"],
    kind: "text",
    keys: [{ key: "font_family_mono", default: "" }],
    resettable: false,
  },
  {
    id: "archive-on-merge",
    section: "general",
    labelKey: "general_archive_on_merge",
    descKey: "general_archive_on_merge_desc",
    keywords: ["pull request", "merged"],
    kind: "bool",
    keys: bool("archive_on_merge", "false"),
  },
  {
    id: "claudette-terminal",
    section: "general",
    labelKey: "general_claudette_terminal",
    descKey: "general_claudette_terminal_desc",
    keywords: ["provisioning", "background tasks"],
    kind: "bool",
    keys: bool("claudette_terminal_enabled", "true"),
    afterReset: (fx) => fx.setClaudetteTerminalEnabled(true),
  },
  {
    id: "system-tray",
    section: "general",
    labelKey: "general_system_tray",
    descKey: "general_system_tray_desc",
    keywords: ["menu bar", "minimize"],
    kind: "bool",
    keys: bool("tray_enabled", "true"),
  },
  {
    id: "tray-icon-style",
    section: "general",
    labelKey: "general_tray_icon_style",
    descKey: "general_tray_icon_style_desc",
    kind: "enum",
    keys: [{ key: "tray_icon_style", default: "auto" }],
    optionLabelKeys: {
      auto: "general_tray_auto",
      light: "general_tray_light",
      dark: "general_tray_dark",
      color: "general_tray_color",
    },
  },
  {
    id: "language",
    section: "general",
    labelKey: "general_language",
    descKey: "general_language_desc",
    keywords: ["locale", "translation"],
    kind: "enum",
    keys: [{ key: "language", default: "en" }],
    afterReset: (fx) => fx.changeLanguage("en"),
  },
  // Appearance
  {
    id: "ui-font-size",
    section: "appearance",
    labelKey: "appearance_ui_font_size",
    keywords: ["zoom", "text size"],
    kind: "number",
    unit: "px",
    keys: [{ key: "ui_font_size", default: String(UI_FONT_SIZE_DEFAULT) }],
    afterReset: (fx) => fx.setUiFontSize(UI_FONT_SIZE_DEFAULT),
  },
  {
    id: "terminal-font-size",
    section: "appearance",
    labelKey: "appearance_terminal_font_size",
    descKey: "appearance_terminal_font_size_desc",
    kind: "number",
    unit: "px",
    keys: [{ key: "terminal_font_size", default: String(TERMINAL_FONT_SIZE_DEFAULT) }],
    afterReset: (fx) => fx.setTerminalFontSize(TERMINAL_FONT_SIZE_DEFAULT),
  },
  {
    id: "group-tool-calls",
    section: "appearance",
    labelKey: "appearance_group_tool_calls",
    descKey: "appearance_group_tool_calls_desc",
    keywords: ["collapse", "inline"],
    kind: "enum",
    keys: [{ key: "tool_display_mode", default: "grouped" }],
    optionLabelKeys: { grouped: "value_on", inline: "value_off" },
    afterReset: (fx) => fx.setToolDisplayMode("grouped"),
  },
  {
    id: "extended-tool-output",
    section: "appearance",
    labelKey: "appearance_extended_tool_call_output",
    descKey: "appearance_extended_tool_call_output_desc",
    kind: "bool",
    keys: bool("extended_tool_call_output", "false"),
    afterReset: (fx) => fx.setExtendedToolCallOutput(false),
  },
  {
    id: "rich-blocks",
    section: "appearance",
    labelKey: "appearance_rich_blocks",
    descKey: "appearance_rich_blocks_desc",
    keywords: ["metrics", "chart", "table", "status", "data"],
    kind: "bool",
    keys: bool("rich_blocks_enabled", "true"),
    afterReset: (fx) => fx.setRichBlocksEnabled(true),
  },
  {
    id: "sidebar-running-commands",
    section: "appearance",
    labelKey: "appearance_show_running_commands",
    descKey: "appearance_show_running_commands_desc",
    keywords: ["processes", "sidebar"],
    kind: "bool",
    keys: bool("show_sidebar_running_commands", "false"),
    afterReset: (fx) => fx.setShowSidebarRunningCommands(false),
  },
  // Editor
  {
    id: "editor-gutter-base",
    section: "editor",
    labelKey: "editor_gutter_base_label",
    descKey: "editor_gutter_base_desc",
    keywords: ["git gutter", "diff markers"],
    kind: "enum",
    keys: [{ key: "editor_git_gutter_base", default: "head" }],
    optionLabelKeys: { head: "editor_gutter_base_head", merge_base: "editor_gutter_base_merge_base" },
    afterReset: (fx) => fx.setEditorGitGutterBase("head"),
  },
  {
    id: "editor-minimap",
    section: "editor",
    labelKey: "editor_minimap_label",
    descKey: "editor_minimap_desc",
    kind: "bool",
    keys: bool("editor_minimap_enabled", "false"),
    afterReset: (fx) => fx.setEditorMinimapEnabled(false),
  },
  {
    id: "editor-reveal-active-file",
    section: "editor",
    labelKey: "editor_reveal_active_file_label",
    descKey: "editor_reveal_active_file_desc",
    keywords: ["file tree", "follow"],
    kind: "bool",
    keys: bool("editor_reveal_active_file_in_tree", "true"),
    afterReset: (fx) => fx.setRevealActiveFileInTree(true),
  },
  // Documents
  {
    id: "documents-enabled",
    section: "documents",
    labelKey: "documents_enabled",
    descKey: "documents_enabled_desc",
    keywords: ["publish", "html", "reports"],
    kind: "bool",
    keys: bool("documents_enabled", "true"),
  },
  {
    id: "documents-cdn-allowlist",
    section: "documents",
    labelKey: "documents_cdn",
    descKey: "documents_cdn_desc",
    keywords: ["cdn", "scripts", "fonts", "hosts", "allowlist", "jsdelivr", "unpkg", "cdnjs"],
    kind: "text",
    // The three defaults, as the compact JSON the core stores (pinned in
    // registry.test.ts).
    keys: [{ key: "documents_cdn_allowlist", default: DEFAULT_DOCUMENTS_CDN_ALLOWLIST }],
  },
  {
    id: "documents-claude-artifacts",
    section: "documents",
    labelKey: "documents_mode",
    descKey: "documents_mode_desc",
    keywords: ["claude artifacts", "artifact", "claude.ai", "prefer"],
    kind: "enum",
    keys: [{ key: "documents_claude_artifacts_mode", default: "prefer_documents" }],
    optionLabelKeys: {
      prefer_documents: "documents_mode_prefer",
      agent_chooses: "documents_mode_agent_chooses",
      artifacts_off: "documents_mode_off",
    },
  },
  // Notifications and sounds
  {
    id: "sound-source",
    section: "notifications",
    labelKey: "notifications_sound_source",
    descKey: "notifications_sound_source_desc",
    kind: "enum",
    keys: [{ key: "sound_source", default: "system" }],
    optionLabelKeys: { system: "notifications_system_sounds", openpeon: "notifications_openpeon" },
  },
  {
    id: "sound-volume",
    section: "notifications",
    labelKey: "notifications_volume",
    descKey: "notifications_volume_desc",
    kind: "number",
    keys: [{ key: "cesp_volume", default: "1.00" }],
  },
  {
    id: "sound-mute",
    section: "notifications",
    labelKey: "notifications_mute",
    descKey: "notifications_mute_desc",
    kind: "bool",
    keys: bool("cesp_muted", "false"),
  },
  {
    id: "factory-subagent-notifications",
    section: "notifications",
    labelKey: "notifications_factory_subagent",
    descKey: "notifications_factory_subagent_desc",
    keywords: ["factory", "subagent", "worker", "reviewer", "sound", "quiet", "mute"],
    kind: "bool",
    keys: bool("factory_subagent_notifications", "false"),
    afterReset: (fx) => fx.setFactorySubagentNotifications(false),
  },
  {
    id: "notification-command",
    section: "notifications",
    labelKey: "notifications_command",
    descKey: "notifications_command_desc",
    keywords: ["shell", "script"],
    kind: "text",
    keys: [{ key: "notification_command", default: "" }],
  },
  // Git and branches
  {
    id: "git-delete-branch",
    section: "git",
    labelKey: "git_delete_branch",
    descKey: "git_delete_branch_desc",
    kind: "bool",
    keys: bool("git_delete_branch_on_archive", "false"),
  },
  {
    id: "ci-auto-fix",
    section: "git",
    labelKey: "git_ci_auto_fix",
    descKey: "git_ci_auto_fix_desc",
    keywords: ["ci", "checks", "failing"],
    kind: "bool",
    keys: bool("ci_auto_fix_enabled", "false"),
  },
  {
    id: "branch-prefix",
    section: "git",
    labelKey: "git_branch_prefix",
    descKey: "git_branch_prefix_desc",
    keywords: ["branch name", "username", "feature/"],
    kind: "enum",
    keys: [{ key: "git_branch_prefix_mode", default: "username" }],
    optionLabelKeys: {
      username: "git_prefix_username_no_git",
      custom: "git_prefix_custom",
      none: "git_prefix_none",
    },
  },
  {
    id: "project-view-issues-prs",
    section: "git",
    labelKey: "git_project_view_issues_prs",
    descKey: "git_project_view_issues_prs_desc",
    keywords: ["issues", "pull requests", "overview"],
    kind: "bool",
    keys: bool("project_view_issues_prs_enabled", "false"),
    afterReset: (fx) => fx.setProjectViewIssuesPrsEnabled(false),
  },
  {
    id: "ci-model",
    section: "git",
    labelKey: "git_ci_model",
    descKey: "git_ci_model_hint",
    keywords: ["auto-fix model", "ci"],
    kind: "text",
    keys: [
      { key: "ci_auto_fix_model", default: "" },
      { key: "ci_auto_fix_model_provider", default: "" },
    ],
    revealedBy: "ci-auto-fix",
  },
  {
    id: "ci-prompt",
    section: "git",
    labelKey: "git_ci_prompt_template",
    keywords: ["auto-fix prompt", "ci", "template"],
    kind: "text",
    keys: [{ key: "ci_auto_fix_prompt", default: "" }],
    revealedBy: "ci-auto-fix",
  },
  {
    id: "ci-cooldown",
    section: "git",
    labelKey: "git_ci_cooldown",
    descKey: "git_ci_cooldown_hint",
    kind: "number",
    unit: "s",
    keys: [{ key: "ci_auto_fix_cooldown_seconds", default: "300" }],
    revealedBy: "ci-auto-fix",
  },
  // Sleep. Defaults mirror `src/sleep_settings.rs`.
  {
    id: "auto-sleep",
    section: "sleep",
    labelKey: "sleep_auto",
    descKey: "sleep_auto_desc",
    keywords: ["idle", "suspend", "hibernate", "automatically"],
    kind: "bool",
    keys: bool("auto_sleep_enabled", "false"),
  },
  {
    id: "auto-sleep-idle",
    section: "sleep",
    labelKey: "sleep_idle_time",
    keywords: ["idle", "minutes", "after"],
    kind: "number",
    unit: "min",
    keys: [{ key: "auto_sleep_idle_minutes", default: "30" }],
    revealedBy: "auto-sleep",
  },
  {
    id: "auto-sleep-only-waiting",
    section: "sleep",
    labelKey: "sleep_only_waiting",
    descKey: "sleep_only_waiting_desc",
    keywords: ["schedule", "scheduled", "waiting"],
    kind: "bool",
    keys: bool("auto_sleep_only_when_waiting", "true"),
  },
  {
    id: "auto-sleep-wake-early",
    section: "sleep",
    labelKey: "sleep_wake_early",
    descKey: "sleep_wake_early_desc",
    keywords: ["minutes", "run", "schedule"],
    kind: "number",
    unit: "min",
    keys: [{ key: "auto_sleep_wake_early_minutes", default: "2" }],
  },
  {
    id: "auto-sleep-return",
    section: "sleep",
    labelKey: "sleep_return_after_run",
    descKey: "sleep_return_after_run_desc",
    keywords: ["result", "run", "back to sleep"],
    kind: "bool",
    keys: bool("auto_sleep_return_after_run", "true"),
  },
  // Apps
  {
    id: "default-terminal",
    section: "apps",
    labelKey: "workspace_apps_default_terminal",
    descKey: "workspace_apps_default_terminal_desc",
    keywords: ["open in terminal", "iterm", "ghostty", "wezterm"],
    kind: "text",
    keys: [{ key: "default_terminal_app_id", default: "" }],
    // "Auto" deletes the key instead of writing a value.
    tracked: false,
  },
  // Worktrees and storage
  {
    id: "checkpoint-retention",
    section: "storage",
    labelKey: "checkpoint_retention_title",
    keywords: ["snapshots", "restore"],
    kind: "number",
    keys: [{ key: "checkpoint_retention_count", default: "50" }],
  },
  // Experimental
  {
    id: "claudette-mcp",
    section: "experimental",
    labelKey: "experimental_claudette_mcp",
    descKey: "experimental_claudette_mcp_desc",
    kind: "bool",
    keys: bool("claudette_mcp_enabled", "false"),
    afterReset: (fx) => fx.setClaudetteMcpEnabled(false),
  },
];

/** The untouched stored value of an app-setting key the registry knows. */
export function defaultOf(key: string): string {
  for (const def of SETTINGS) {
    const entry = def.keys.find((k) => k.key === key);
    if (entry) return entry.default;
  }
  throw new Error(`No registry default for app setting "${key}"`);
}

export function defaultBool(key: string): boolean {
  return defaultOf(key) === "true";
}

export function findSetting(id: string): SettingDef | undefined {
  return SETTINGS.find((s) => s.id === id);
}

/** Row to highlight for a setting: its own, or the one that reveals it. */
export function highlightTargets(settingId: string): string[] {
  const def = findSetting(settingId);
  return def?.revealedBy ? [settingId, def.revealedBy] : [settingId];
}

export function settingsInSection(sectionId: string): SettingDef[] {
  return SETTINGS.filter((s) => s.section === sectionId);
}

/** Every app-setting key the registry reads; one list call covers them all. */
export const REGISTRY_KEYS: readonly string[] = Array.from(
  new Set(SETTINGS.flatMap((s) => s.keys.map((k) => k.key))),
);

// ---- Values ---------------------------------------------------------------

/** Stored app settings by key (missing key = untouched). */
export type StoredValues = Readonly<Record<string, string | undefined>>;

function normalize(kind: SettingKind, raw: string): string {
  if (kind === "number") {
    const n = Number(raw);
    return Number.isFinite(n) ? String(n) : raw;
  }
  return raw;
}

function storedOrDefault(values: StoredValues, key: string, fallback: string): string {
  const stored = values[key];
  return stored === undefined || stored === null ? fallback : stored;
}

/** True when the stored value no longer equals the default. */
export function isModified(def: SettingDef, values: StoredValues): boolean {
  if (def.tracked === false) return false;
  return def.keys.some(({ key, default: dflt }) => {
    const current = storedOrDefault(values, key, dflt);
    return normalize(def.kind, current) !== normalize(def.kind, dflt);
  });
}

/** Same check for one app-setting key and the raw value a section holds now. */
export function isKeyModified(key: string, raw: string | null | undefined): boolean {
  for (const def of SETTINGS) {
    const entry = def.keys.find((k) => k.key === key);
    if (!entry) continue;
    if (def.tracked === false) return false;
    const current = raw === null || raw === undefined ? entry.default : raw;
    return normalize(def.kind, current) !== normalize(def.kind, entry.default);
  }
  return false;
}

export function modifiedSettings(values: StoredValues): SettingDef[] {
  return SETTINGS.filter((s) => isModified(s, values));
}

/** Modified count per section id, only sections with a count above zero. */
export function modifiedCountBySection(values: StoredValues): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const def of modifiedSettings(values)) {
    counts[def.section] = (counts[def.section] ?? 0) + 1;
  }
  return counts;
}

export function isResettable(def: SettingDef): boolean {
  return def.resettable !== false;
}

export interface ResetDeps {
  write(key: string, value: string): Promise<void>;
  effects: ResetEffects;
}

/** Put a setting back to its default through the same setter sections use. */
export async function resetSetting(def: SettingDef, deps: ResetDeps): Promise<void> {
  if (!isResettable(def)) return;
  for (const { key, default: dflt } of def.keys) {
    await deps.write(key, dflt);
  }
  await def.afterReset?.(deps.effects);
}

// ---- Search ----------------------------------------------------------------

export type Translate = (key: string, options?: Record<string, unknown>) => string;

/**
 * Registry keys are data, so they can't be checked against the typed i18n
 * resources at compile time; `registry.test.ts` pins that each one resolves.
 */
export function asTranslate(t: unknown): Translate {
  return t as Translate;
}

export interface SearchResultRow {
  def: SettingDef;
  label: string;
  description: string;
  value: string;
  modified: boolean;
}

export interface SearchResultGroup {
  sectionId: string;
  /** "Agents › New chat defaults" */
  path: string;
  /** Present when the match is the section itself rather than a row. */
  sectionMatch: boolean;
  rows: SearchResultRow[];
}

function haystackIncludes(haystack: string, needle: string): boolean {
  return haystack.toLowerCase().includes(needle);
}

/** Display text for the current value of a setting. */
export function formatSettingValue(def: SettingDef, values: StoredValues, t: Translate): string {
  const first = def.keys[0];
  if (!first) return "";
  const raw = storedOrDefault(values, first.key, first.default);
  if (def.kind === "bool") return raw === "true" ? t("value_on") : t("value_off");
  if (def.optionLabelKeys) {
    const labelKey = def.optionLabelKeys[raw];
    if (labelKey) return t(labelKey);
  }
  if (def.id === "documents-cdn-allowlist") {
    try {
      const hosts: unknown = JSON.parse(raw);
      if (Array.isArray(hosts)) return hosts.join(", ");
    } catch {
      // Not JSON: fall through to the raw value.
    }
  }
  if (def.id === "sound-volume") return `${Math.round(Number(raw) * 100)}%`;
  if (def.kind === "number") return def.unit ? `${raw} ${def.unit}` : raw;
  if (raw === "") return t("value_default");
  return raw;
}

export function sectionPath(sectionId: string, t: Translate): string {
  const section = findSection(sectionId);
  if (!section) return sectionId;
  const group = SETTINGS_GROUPS.find((g) => g.id === section.group);
  return `${group ? t(group.labelKey) : ""} › ${t(section.labelKey)}`;
}

/**
 * Search sections and settings. Matches the translated label and description,
 * the section label (new and legacy) and the keyword aliases, all
 * case-insensitive. Rows whose section matches are listed under it as well.
 * `modifiedOnly` keeps only modified rows and drops section-only matches.
 */
export function searchRegistry(
  query: string,
  values: StoredValues,
  t: Translate,
  options: { modifiedOnly?: boolean } = {},
): SearchResultGroup[] {
  const needle = query.trim().toLowerCase();
  const groups: SearchResultGroup[] = [];
  for (const section of SETTINGS_SECTIONS) {
    const nameHit =
      needle !== "" &&
      [t(section.labelKey), section.legacyLabelKey ? t(section.legacyLabelKey) : ""].some((n) =>
        haystackIncludes(n, needle),
      );
    const aliasHit = needle !== "" && section.keywords.some((k) => haystackIncludes(k, needle));
    const rows: SearchResultRow[] = [];
    for (const def of settingsInSection(section.id)) {
      const modified = isModified(def, values);
      if (options.modifiedOnly && !modified) continue;
      const label = t(def.labelKey);
      const description = def.descKey ? t(def.descKey) : "";
      const rowHit =
        needle === "" ||
        haystackIncludes(label, needle) ||
        haystackIncludes(description, needle) ||
        (def.keywords ?? []).some((k) => haystackIncludes(k, needle));
      if (!rowHit && !nameHit) continue;
      rows.push({ def, label, description, value: formatSettingValue(def, values, t), modified });
    }
    const showSection = (nameHit || aliasHit) && !options.modifiedOnly && rows.length === 0;
    if (rows.length === 0 && !showSection) continue;
    groups.push({
      sectionId: section.id,
      path: sectionPath(section.id, t),
      sectionMatch: showSection,
      rows,
    });
  }
  return groups;
}

export function countResults(groups: readonly SearchResultGroup[]): number {
  return groups.reduce((n, g) => n + Math.max(g.rows.length, g.sectionMatch ? 1 : 0), 0);
}
