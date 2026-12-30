import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import i18n, { isSupportedLanguage } from "../i18n";
import {
  APP_SETTING_CHANGED_EVENT,
  type AppSettingChangedPayload,
} from "../services/tauri/appChat";
import { useAppStore } from "../stores/useAppStore";
import {
  TERMINAL_FONT_SIZE_MAX,
  TERMINAL_FONT_SIZE_MIN,
  UI_FONT_SIZE_MAX,
  UI_FONT_SIZE_MIN,
} from "../utils/fontSettings";
import {
  applyTheme,
  applyUserFonts,
  cacheThemePreference,
  clearUserFont,
  findTheme,
  getThemeDataAttr,
  loadAllThemes,
} from "../utils/theme";

async function reapplyThemeFromStore(
  mode: "light" | "dark" | "system",
  darkId: string,
  lightId: string,
): Promise<void> {
  try {
    const allThemes = await loadAllThemes();
    const darkTheme = findTheme(allThemes, darkId);
    const lightTheme = findTheme(allThemes, lightId);
    const systemIsDark =
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches;
    const effective =
      mode === "system"
        ? systemIsDark
          ? darkTheme
          : lightTheme
        : mode === "light"
          ? lightTheme
          : darkTheme;
    const store = useAppStore.getState();
    store.setCurrentThemeId(effective.id);
    applyTheme(effective);
    applyUserFonts(store.fontFamilySans, store.fontFamilyMono, store.uiFontSize);
    cacheThemePreference(
      mode,
      getThemeDataAttr(darkTheme),
      getThemeDataAttr(lightTheme),
    );
  } catch (err) {
    console.error("Failed to live-apply theme setting:", err);
  }
}

/**
 * Applies a single live `app-setting-changed` update to Zustand and DOM/i18n.
 * Exported as a standalone helper so unit tests can exercise every key directly.
 */
export async function applyLiveAppSetting(
  key: string,
  value: string,
): Promise<void> {
  const store = useAppStore.getState();
  switch (key) {
    case "theme_mode": {
      if (value !== "light" && value !== "dark" && value !== "system") return;
      store.setThemeMode(value);
      await reapplyThemeFromStore(value, store.themeDark, store.themeLight);
      return;
    }
    case "theme_dark": {
      if (!value.trim()) return;
      store.setThemeDark(value);
      await reapplyThemeFromStore(store.themeMode, value, store.themeLight);
      return;
    }
    case "theme_light": {
      if (!value.trim()) return;
      store.setThemeLight(value);
      await reapplyThemeFromStore(store.themeMode, store.themeDark, value);
      return;
    }
    case "ui_font_size": {
      const size = Number.parseInt(value, 10);
      if (
        !Number.isFinite(size) ||
        size < UI_FONT_SIZE_MIN ||
        size > UI_FONT_SIZE_MAX
      ) {
        return;
      }
      store.setUiFontSize(size);
      applyUserFonts(store.fontFamilySans, store.fontFamilyMono, size);
      return;
    }
    case "terminal_font_size": {
      const size = Number.parseInt(value, 10);
      if (
        !Number.isFinite(size) ||
        size < TERMINAL_FONT_SIZE_MIN ||
        size > TERMINAL_FONT_SIZE_MAX
      ) {
        return;
      }
      store.setTerminalFontSize(size);
      return;
    }
    case "font_family_sans": {
      store.setFontFamilySans(value);
      if (!value) clearUserFont("font-sans");
      applyUserFonts(value, store.fontFamilyMono, store.uiFontSize);
      return;
    }
    case "font_family_mono": {
      store.setFontFamilyMono(value);
      if (!value) clearUserFont("font-mono");
      applyUserFonts(store.fontFamilySans, value, store.uiFontSize);
      return;
    }
    case "language": {
      if (isSupportedLanguage(value) && value !== i18n.language) {
        await i18n.changeLanguage(value);
      }
      return;
    }
    case "rich_blocks_enabled":
      store.setRichBlocksEnabled(value !== "false");
      return;
    case "claudette_mcp_enabled":
      store.setClaudetteMcpEnabled(value === "true");
      return;
    case "claudette_terminal_enabled":
      store.setClaudetteTerminalEnabled(value !== "false");
      return;
    case "tool_display_mode":
      if (value === "inline" || value === "grouped") {
        store.setToolDisplayMode(value);
      }
      return;
    case "extended_tool_call_output":
      store.setExtendedToolCallOutput(value === "true");
      return;
    case "show_sidebar_running_commands":
      store.setShowSidebarRunningCommands(value === "true");
      return;
    case "factory_subagent_notifications":
      store.setFactorySubagentNotifications(value === "true");
      return;
    case "worktree_base_dir":
      store.setWorktreeBaseDir(value);
      return;
    case "default_agent_backend":
      if (value.trim()) {
        store.setDefaultAgentBackendId(value);
      }
      return;
    case "editor_git_gutter_base":
      if (value === "head" || value === "merge_base") {
        store.setEditorGitGutterBase(value);
      }
      return;
    case "editor_minimap_enabled":
      store.setEditorMinimapEnabled(value === "true");
      return;
    case "editor_word_wrap":
      store.setEditorWordWrap(value !== "false");
      return;
    case "editor_line_numbers":
      store.setEditorLineNumbersEnabled(value !== "false");
      return;
    case "editor_reveal_active_file_in_tree":
      store.setRevealActiveFileInTree(value !== "false");
      return;
    case "project_view_issues_prs_enabled":
      store.setProjectViewIssuesPrsEnabled(value === "true");
      return;
    default:
      return;
  }
}

/**
 * Listens for backend `app-setting-changed` events (e.g. triggered by
 * Claudette Chat's `claudette_update_setting` tool) and live-applies them
 * across Zustand state, CSS theme/font variables, and i18n.
 */
export function useAppSettingSync(): void {
  useEffect(() => {
    let active = true;
    const unlistenPromise = listen<AppSettingChangedPayload>(
      APP_SETTING_CHANGED_EVENT,
      (event) => {
        if (!active) return;
        const { key, value } = event.payload;
        void applyLiveAppSetting(key, value);
      },
    ).catch(() => () => {});

    return () => {
      active = false;
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);
}
