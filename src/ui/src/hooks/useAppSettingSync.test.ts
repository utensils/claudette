// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../i18n";
import { useAppStore } from "../stores/useAppStore";
import { DEFAULT_LIGHT_THEME_ID, DEFAULT_THEME_ID } from "../styles/themes";

vi.mock("../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../services/tauri")>();
  return {
    ...actual,
    listUserThemes: vi.fn().mockResolvedValue([]),
  };
});

import { applyLiveAppSetting } from "./useAppSettingSync";

describe("applyLiveAppSetting", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("en");
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.style.cssText = "";
    useAppStore.setState({
      themeMode: "dark",
      themeDark: DEFAULT_THEME_ID,
      themeLight: DEFAULT_LIGHT_THEME_ID,
      currentThemeId: DEFAULT_THEME_ID,
      uiFontSize: 13,
      terminalFontSize: 11,
      fontFamilySans: "",
      fontFamilyMono: "",
      richBlocksEnabled: true,
      claudetteMcpEnabled: false,
      claudetteTerminalEnabled: true,
      toolDisplayMode: "grouped",
      extendedToolCallOutput: false,
      showSidebarRunningCommands: false,
      factorySubagentNotifications: false,
      worktreeBaseDir: "",
      defaultAgentBackendId: "anthropic",
      editorGitGutterBase: "head",
      editorMinimapEnabled: false,
      editorWordWrap: true,
      editorLineNumbersEnabled: true,
      revealActiveFileInTree: true,
      projectViewIssuesPrsEnabled: false,
    });
  });

  afterEach(async () => {
    await i18n.changeLanguage("en");
  });

  it("updates theme_mode and applies the matching theme to documentElement", async () => {
    await applyLiveAppSetting("theme_mode", "light");
    expect(useAppStore.getState().themeMode).toBe("light");
    expect(useAppStore.getState().currentThemeId).toBe(DEFAULT_LIGHT_THEME_ID);
    expect(document.documentElement.getAttribute("data-theme")).toBe(DEFAULT_LIGHT_THEME_ID);
  });

  it("updates ui_font_size and terminal_font_size within valid bounds", async () => {
    await applyLiveAppSetting("ui_font_size", "16");
    expect(useAppStore.getState().uiFontSize).toBe(16);
    expect(document.documentElement.style.getPropertyValue("--ui-zoom")).toBe(
      String(16 / 13),
    );

    await applyLiveAppSetting("ui_font_size", "99");
    expect(useAppStore.getState().uiFontSize).toBe(16);

    await applyLiveAppSetting("terminal_font_size", "15");
    expect(useAppStore.getState().terminalFontSize).toBe(15);
  });

  it("updates language via i18n.changeLanguage", async () => {
    await applyLiveAppSetting("language", "fr");
    expect(i18n.language).toBe("fr");

    await applyLiveAppSetting("language", "not-a-lang");
    expect(i18n.language).toBe("fr");
  });

  it("updates boolean, enum, and string settings in the store", async () => {
    await applyLiveAppSetting("rich_blocks_enabled", "false");
    await applyLiveAppSetting("claudette_mcp_enabled", "true");
    await applyLiveAppSetting("claudette_terminal_enabled", "false");
    await applyLiveAppSetting("tool_display_mode", "inline");
    await applyLiveAppSetting("extended_tool_call_output", "true");
    await applyLiveAppSetting("show_sidebar_running_commands", "true");
    await applyLiveAppSetting("factory_subagent_notifications", "true");
    await applyLiveAppSetting("worktree_base_dir", "/tmp/worktrees");
    await applyLiveAppSetting("default_agent_backend", "codex");
    await applyLiveAppSetting("editor_git_gutter_base", "merge_base");
    await applyLiveAppSetting("editor_minimap_enabled", "true");
    await applyLiveAppSetting("editor_word_wrap", "false");
    await applyLiveAppSetting("editor_line_numbers", "false");
    await applyLiveAppSetting("editor_reveal_active_file_in_tree", "false");
    await applyLiveAppSetting("project_view_issues_prs_enabled", "true");

    const s = useAppStore.getState();
    expect(s.richBlocksEnabled).toBe(false);
    expect(s.claudetteMcpEnabled).toBe(true);
    expect(s.claudetteTerminalEnabled).toBe(false);
    expect(s.toolDisplayMode).toBe("inline");
    expect(s.extendedToolCallOutput).toBe(true);
    expect(s.showSidebarRunningCommands).toBe(true);
    expect(s.factorySubagentNotifications).toBe(true);
    expect(s.worktreeBaseDir).toBe("/tmp/worktrees");
    expect(s.defaultAgentBackendId).toBe("codex");
    expect(s.editorGitGutterBase).toBe("merge_base");
    expect(s.editorMinimapEnabled).toBe(true);
    expect(s.editorWordWrap).toBe(false);
    expect(s.editorLineNumbersEnabled).toBe(false);
    expect(s.revealActiveFileInTree).toBe(false);
    expect(s.projectViewIssuesPrsEnabled).toBe(true);
  });
});
