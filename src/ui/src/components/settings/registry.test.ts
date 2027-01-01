import { describe, expect, it, vi } from "vitest";
import en from "../../locales/en/settings.json";
import { useAppStore } from "../../stores/useAppStore";
import { DEFAULT_LIGHT_THEME_ID, DEFAULT_THEME_ID } from "../../styles/themes";
import { TERMINAL_FONT_SIZE_DEFAULT, UI_FONT_SIZE_DEFAULT } from "../../utils/fontSettings";
import {
  REGISTRY_KEYS,
  SETTINGS,
  SETTINGS_GROUPS,
  SETTINGS_SECTIONS,
  countResults,
  defaultOf,
  findSetting,
  groupOfSection,
  isKeyModified,
  isModified,
  modifiedCountBySection,
  resetSetting,
  searchRegistry,
  sectionHasRepoScope,
  type ResetEffects,
  type StoredValues,
} from "./registry";

const dict = en as Record<string, string>;
const t = (key: string) => dict[key] ?? key;

// Section ids that existed before the regroup. None may disappear.
const LEGACY_SECTION_IDS = [
  "general",
  "apps",
  "models",
  "appearance",
  "notifications",
  "automation",
  "editor",
  "environment",
  "diagnostics",
  "storage",
  "git",
  "keyboard",
  "cli",
  "claude-flags",
  "pinned-prompts",
  "plugins",
  "community",
  "help",
  "experimental",
  "factories",
];

function effects(): ResetEffects {
  return {
    setDefaultAgentBackendId: vi.fn(),
    normalizeDefaultsForModel: vi.fn(() => Promise.resolve()),
    setUiFontSize: vi.fn(),
    setTerminalFontSize: vi.fn(),
    setToolDisplayMode: vi.fn(),
    setExtendedToolCallOutput: vi.fn(),
    setRichBlocksEnabled: vi.fn(),
    setFactorySubagentNotifications: vi.fn(),
    setShowSidebarRunningCommands: vi.fn(),
    setEditorGitGutterBase: vi.fn(),
    setEditorMinimapEnabled: vi.fn(),
    setRevealActiveFileInTree: vi.fn(),
    setClaudetteMcpEnabled: vi.fn(),
    setProjectViewIssuesPrsEnabled: vi.fn(),
    changeLanguage: vi.fn(),
  };
}

describe("sections", () => {
  it("lists every pre-existing section id once", () => {
    const ids = SETTINGS_SECTIONS.map((s) => s.id);
    for (const id of LEGACY_SECTION_IDS) expect(ids).toContain(id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("excludes retired controls from navigation, search and reset", () => {
    expect(groupOfSection("claude-code-plugins")).toBeNull();
    expect(findSetting("claudette-terminal")).toBeUndefined();
    expect(REGISTRY_KEYS).not.toContain("claudette_terminal_enabled");
  });

  it("maps every section to exactly one known group", () => {
    const groupIds = SETTINGS_GROUPS.map((g) => g.id);
    for (const section of SETTINGS_SECTIONS) {
      expect(groupIds.filter((g) => g === section.group)).toHaveLength(1);
      expect(groupOfSection(section.id)).toBe(section.group);
    }
  });

  it("puts the sections named by the design in their groups", () => {
    const placed = (g: string) =>
      SETTINGS_SECTIONS.filter((s) => s.group === g).map((s) => s.id);
    expect(placed("agents")).toEqual([
      "models",
      "new-chat-defaults",
      "pinned-prompts",
      "bots",
      "claude-flags",
      "documents",
      "automation",
      "experimental",
    ]);
    expect(placed("workspaces")).toEqual(["git", "factories", "storage", "environment"]);
    expect(placed("interface")).toEqual(["appearance", "editor", "keyboard", "notifications"]);
    expect(placed("system")).toEqual([
      "general",
      "apps",
      "cli",
      "relay",
      "plugins",
      "community",
      "diagnostics",
      "help",
    ]);
  });

  it("keeps per-repo sections under Workspaces", () => {
    expect(groupOfSection("repo:abc")).toBe("workspaces");
    expect(groupOfSection("nope")).toBeNull();
  });

  it("resolves every label key in English", () => {
    for (const g of SETTINGS_GROUPS) expect(dict[g.labelKey]).toBeTruthy();
    for (const s of SETTINGS_SECTIONS) {
      expect(dict[s.labelKey], s.id).toBeTruthy();
      if (s.legacyLabelKey) expect(dict[s.legacyLabelKey], s.id).toBeTruthy();
    }
  });

  it("only offers the repository scope where per-repo storage exists", () => {
    expect(sectionHasRepoScope("pinned-prompts")).toBe(true);
    expect(sectionHasRepoScope("repo:abc")).toBe(true);
    expect(sectionHasRepoScope("appearance")).toBe(false);
    expect(sectionHasRepoScope("new-chat-defaults")).toBe(false);
  });
});

describe("settings", () => {
  it("points every setting at a known section with resolvable text", () => {
    const sectionIds = SETTINGS_SECTIONS.map((s) => s.id);
    const ids = new Set<string>();
    for (const def of SETTINGS) {
      expect(sectionIds).toContain(def.section);
      expect(dict[def.labelKey], def.id).toBeTruthy();
      if (def.descKey) expect(dict[def.descKey], def.id).toBeTruthy();
      for (const v of Object.values(def.optionLabelKeys ?? {})) {
        expect(["value_on", "value_off"].includes(v) || dict[v], `${def.id}:${v}`).toBeTruthy();
      }
      expect(ids.has(def.id)).toBe(false);
      ids.add(def.id);
    }
    expect(REGISTRY_KEYS.length).toBeGreaterThan(20);
  });

  it("treats a missing key as the default and a changed one as modified", () => {
    const def = findSetting("team-agent-session-tabs")!;
    expect(isModified(def, {})).toBe(false);
    expect(isModified(def, { team_agent_session_tabs_enabled: "true" })).toBe(false);
    expect(isModified(def, { team_agent_session_tabs_enabled: "false" })).toBe(true);
  });

  it("compares numbers numerically", () => {
    const def = findSetting("sound-volume")!;
    expect(isModified(def, { cesp_volume: "1" })).toBe(false);
    expect(isModified(def, { cesp_volume: "0.50" })).toBe(true);
  });

  it("is modified when any key of a multi-key setting differs", () => {
    const def = findSetting("default-model")!;
    expect(isModified(def, { default_model: "opus" })).toBe(false);
    expect(isModified(def, { default_agent_backend: "codex" })).toBe(true);
    expect(isModified(def, { default_model: "sonnet" })).toBe(true);
  });

  it("answers per-key for section-held values", () => {
    expect(isKeyModified("default_plan_mode", "true")).toBe(true);
    expect(isKeyModified("default_plan_mode", "false")).toBe(false);
    expect(isKeyModified("default_plan_mode", null)).toBe(false);
    expect(isKeyModified("no_such_key", "x")).toBe(false);
  });

  it("counts modified settings per section", () => {
    const values: StoredValues = {
      default_plan_mode: "true",
      default_fast_mode: "true",
      editor_minimap_enabled: "true",
    };
    expect(modifiedCountBySection(values)).toEqual({
      "new-chat-defaults": 2,
      editor: 1,
    });
  });

  it("resets through the setter and the store sync", async () => {
    const write = vi.fn().mockResolvedValue(undefined);
    const fx = effects();
    await resetSetting(findSetting("default-model")!, { write, effects: fx });
    expect(write).toHaveBeenCalledWith("default_model", "opus");
    expect(write).toHaveBeenCalledWith("default_agent_backend", "anthropic");
    expect(fx.setDefaultAgentBackendId).toHaveBeenCalledWith("anthropic");

    write.mockClear();
    await resetSetting(findSetting("ui-font-size")!, { write, effects: fx });
    expect(write).toHaveBeenCalledWith("ui_font_size", "13");
    expect(fx.setUiFontSize).toHaveBeenCalledWith(13);
  });
});

// One test per section that holds registry settings: the registry default
// equals what the section used before (its store default, constant or
// useState initial value).
describe("registry defaults match the sections", () => {
  const store = () => useAppStore.getInitialState();

  it("new chat defaults (ModelSettings useState initial values)", () => {
    expect(defaultOf("default_model")).toBe("opus");
    expect(defaultOf("default_agent_backend")).toBe("anthropic");
    expect(store().defaultAgentBackendId).toBe(defaultOf("default_agent_backend"));
    expect(defaultOf("default_effort")).toBe("auto");
    expect(defaultOf("default_show_thinking")).toBe("false");
    expect(defaultOf("default_plan_mode")).toBe("false");
    expect(defaultOf("default_fast_mode")).toBe("false");
    expect(defaultOf("default_chrome")).toBe("false");
    // Absent key means on: `val !== "false"`.
    expect(defaultOf("team_agent_session_tabs_enabled")).toBe("true");
  });

  it("general (GeneralSettings useState initial values and store)", () => {
    expect(defaultOf("tray_enabled")).toBe("true");
    expect(defaultOf("tray_icon_style")).toBe("auto");
    expect(defaultOf("archive_on_merge")).toBe("false");
    expect(defaultOf("language")).toBe("en");
  });

  it("appearance (settings slice)", () => {
    expect(defaultOf("ui_font_size")).toBe(String(UI_FONT_SIZE_DEFAULT));
    expect(defaultOf("terminal_font_size")).toBe(String(TERMINAL_FONT_SIZE_DEFAULT));
    expect(String(store().uiFontSize)).toBe(defaultOf("ui_font_size"));
    expect(String(store().terminalFontSize)).toBe(defaultOf("terminal_font_size"));
    expect(store().toolDisplayMode).toBe(defaultOf("tool_display_mode"));
    expect(String(store().extendedToolCallOutput)).toBe(defaultOf("extended_tool_call_output"));
    expect(String(store().richBlocksEnabled)).toBe(defaultOf("rich_blocks_enabled"));
    expect(String(store().showSidebarRunningCommands)).toBe(
      defaultOf("show_sidebar_running_commands"),
    );
  });

  it("editor (settings slice)", () => {
    expect(store().editorGitGutterBase).toBe(defaultOf("editor_git_gutter_base"));
    expect(String(store().editorMinimapEnabled)).toBe(defaultOf("editor_minimap_enabled"));
    expect(String(store().revealActiveFileInTree)).toBe(
      defaultOf("editor_reveal_active_file_in_tree"),
    );
  });

  it("experimental (settings slice)", () => {
    expect(String(store().claudetteMcpEnabled)).toBe(defaultOf("claudette_mcp_enabled"));
  });

  it("documents (core defaults in src/documents/settings.rs)", () => {
    expect(defaultOf("documents_enabled")).toBe("true");
    expect(JSON.parse(defaultOf("documents_cdn_allowlist"))).toEqual([
      "cdn.jsdelivr.net",
      "cdnjs.cloudflare.com",
      "unpkg.com",
    ]);
    // Compact, so a list saved back to the defaults reads as untouched.
    expect(defaultOf("documents_cdn_allowlist")).toBe(
      JSON.stringify(JSON.parse(defaultOf("documents_cdn_allowlist"))),
    );
    expect(defaultOf("documents_claude_artifacts_mode")).toBe("prefer_documents");
    const allowlist = findSetting("documents-cdn-allowlist")!;
    expect(isModified(allowlist, {})).toBe(false);
    expect(isModified(allowlist, { documents_cdn_allowlist: '["unpkg.com"]' })).toBe(true);
    expect(searchRegistry("jsdelivr", {}, t).flatMap((g) => g.rows.map((r) => r.def.id))).toContain(
      "documents-cdn-allowlist",
    );
  });

  it("documents reset writes the core defaults", async () => {
    const write = vi.fn().mockResolvedValue(undefined);
    await resetSetting(findSetting("documents-cdn-allowlist")!, { write, effects: effects() });
    expect(write).toHaveBeenCalledWith(
      "documents_cdn_allowlist",
      '["cdn.jsdelivr.net","cdnjs.cloudflare.com","unpkg.com"]',
    );
    write.mockClear();
    await resetSetting(findSetting("documents-claude-artifacts")!, { write, effects: effects() });
    expect(write).toHaveBeenCalledWith("documents_claude_artifacts_mode", "prefer_documents");
  });

  it("git (GitSettings useState initial values)", () => {
    expect(defaultOf("git_delete_branch_on_archive")).toBe("false");
    expect(defaultOf("ci_auto_fix_enabled")).toBe("false");
    expect(defaultOf("ci_auto_fix_cooldown_seconds")).toBe("300");
  });

  it("theme (settings slice and DEFAULT_THEME_ID)", () => {
    expect(defaultOf("theme_mode")).toBe(store().themeMode);
    expect(defaultOf("theme_dark")).toBe(DEFAULT_THEME_ID);
    expect(defaultOf("theme_dark")).toBe(store().themeDark);
    expect(defaultOf("theme_light")).toBe(DEFAULT_LIGHT_THEME_ID);
    expect(defaultOf("theme_light")).toBe(store().themeLight);
  });

  it("update channel, project view, providers and default thinking", () => {
    expect(defaultOf("update_channel")).toBe(store().updateChannel);
    expect(defaultOf("project_view_issues_prs_enabled")).toBe(String(store().projectViewIssuesPrsEnabled));
    expect(defaultOf("codex_enabled")).toBe(String(store().codexEnabled));
    expect(defaultOf("antigravity_enabled")).toBe(String(store().antigravityEnabled));
    expect(defaultOf("alternative_backends_enabled")).toBe(String(store().alternativeBackendsEnabled));
    // ModelSettings starts `defaultThinking` as false until the stored value loads.
    expect(defaultOf("default_thinking")).toBe("false");
  });

  it("storage (StorageSettings retention, mirrors DEFAULT_CHECKPOINT_RETENTION_COUNT in src/snapshot.rs)", () => {
    expect(defaultOf("checkpoint_retention_count")).toBe("50");
  });

  it("notifications (NotificationsSettings useState initial values)", () => {
    expect(defaultOf("sound_source")).toBe("system");
    expect(Number(defaultOf("cesp_volume")) * 100).toBe(100);
    expect(defaultOf("cesp_muted")).toBe("false");
    expect(defaultOf("notification_command")).toBe("");
  });
});

describe("searchRegistry", () => {
  it("matches a setting label", () => {
    const groups = searchRegistry("minimap", {}, t);
    expect(groups.map((g) => g.sectionId)).toEqual(["editor"]);
    expect(groups[0].rows.map((r) => r.def.id)).toEqual(["editor-minimap"]);
    expect(groups[0].path).toBe("Interface › Editor");
  });

  it("matches a setting description", () => {
    const groups = searchRegistry("scaled-down overview", {}, t);
    expect(groups[0].rows[0].def.id).toBe("editor-minimap");
  });

  it("matches keyword aliases on settings and sections", () => {
    expect(searchRegistry("opus", {}, t)[0].rows.map((r) => r.def.id)).toContain("default-model");
    const flags = searchRegistry("settings json", {}, t);
    expect(flags.map((g) => g.sectionId)).toContain("claude-flags");
  });

  it("finds the Antigravity switch by name and by its CLI", () => {
    for (const query of ["antigravity", "agy"]) {
      const rows = searchRegistry(query, {}, t).flatMap((g) => g.rows.map((r) => r.def.id));
      expect(rows).toContain("antigravity");
    }
  });

  it("keeps old section names searchable", () => {
    // "Pinned Prompts" and "Models" were the old names.
    expect(searchRegistry("claude flags", {}, t).map((g) => g.sectionId)).toContain("claude-flags");
    expect(searchRegistry("storage", {}, t).map((g) => g.sectionId)).toContain("storage");
    expect(searchRegistry("cli", {}, t).map((g) => g.sectionId)).toContain("cli");
    expect(searchRegistry("git", {}, t).map((g) => g.sectionId)).toContain("git");
  });

  it("lists every row of a section whose own name matches", () => {
    const groups = searchRegistry("new chat defaults", {}, t);
    expect(groups.map((g) => g.sectionId)).toEqual(["new-chat-defaults"]);
    expect(groups[0].rows.length).toBeGreaterThan(3);
  });

  it("reports section-only matches without rows", () => {
    const groups = searchRegistry("pinned", {}, t);
    expect(groups.some((g) => g.sectionId === "pinned-prompts" && g.sectionMatch)).toBe(true);
    expect(countResults(groups)).toBeGreaterThan(0);
  });

  it("returns nothing for a miss", () => {
    expect(searchRegistry("zzzzqqq", {}, t)).toEqual([]);
  });

  it("shows the current value and the modified flag", () => {
    const groups = searchRegistry("ui font size", { ui_font_size: "15" }, t);
    const row = groups[0].rows[0];
    expect(row.value).toBe("15 px");
    expect(row.modified).toBe(true);
  });

  it("modified-only keeps changed settings and drops section matches", () => {
    const values: StoredValues = { default_plan_mode: "true" };
    const groups = searchRegistry("", values, t, { modifiedOnly: true });
    expect(groups).toHaveLength(1);
    expect(groups[0].rows.map((r) => r.def.id)).toEqual(["default-plan-mode"]);
    expect(searchRegistry("editor", values, t, { modifiedOnly: true })).toEqual([]);
  });
});
