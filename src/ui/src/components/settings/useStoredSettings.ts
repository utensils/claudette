import { useCallback, useEffect, useRef, useState } from "react";
import i18n from "../../i18n";
import { getAppSetting, listAppSettingsWithPrefix, setAppSetting } from "../../services/tauri";
import { normalizeDefaultsForModel } from "./defaultModelNormalization";
import { useAppStore } from "../../stores/useAppStore";
import { applyUserFonts } from "../../utils/theme";
import {
  REGISTRY_KEYS,
  resetSetting,
  type ResetEffects,
  type SettingDef,
  type StoredValues,
} from "./registry";
import { notifySettingsChanged, onSettingsChanged } from "./settingsChangeEvents";

const TRACKED = new Set<string>(REGISTRY_KEYS);

/**
 * Stored values for every registry key. Re-reads when a section changes, when
 * a settings row announces a change, and on `refresh()`.
 */
export function useStoredSettings(reloadKey?: string | null): {
  values: StoredValues;
  refresh: () => void;
} {
  const [values, setValues] = useState<StoredValues>({});
  const alive = useRef(true);

  const load = useCallback(() => {
    listAppSettingsWithPrefix("")
      .then((rows) => {
        if (!alive.current) return;
        const next: Record<string, string> = {};
        for (const [key, value] of rows) {
          if (TRACKED.has(key)) next[key] = value;
        }
        setValues(next);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    load();
  }, [load, reloadKey]);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const off = onSettingsChanged(() => {
      // The row fires as soon as local state flips; give the write a beat.
      clearTimeout(timer);
      timer = setTimeout(load, 200);
    });
    return () => {
      clearTimeout(timer);
      off();
    };
  }, [load]);

  return { values, refresh: load };
}

export function buildResetEffects(): ResetEffects {
  const s = useAppStore.getState();
  return {
    setDefaultAgentBackendId: s.setDefaultAgentBackendId,
    normalizeDefaultsForModel: async (model) => {
      // The reset target is a curated Claude model, so the capability tables
      // answer without a registry lookup.
      const [effort, fast] = await Promise.all([getAppSetting("default_effort"), getAppSetting("default_fast_mode")]);
      const current = { effort: effort || "auto", fastMode: fast === "true" };
      const next = normalizeDefaultsForModel(model, undefined, current);
      if (next.effort !== current.effort) await setAppSetting("default_effort", next.effort);
      if (next.fastMode !== current.fastMode) await setAppSetting("default_fast_mode", String(next.fastMode));
    },
    setClaudetteTerminalEnabled: s.setClaudetteTerminalEnabled,
    setUiFontSize: (size) => {
      const state = useAppStore.getState();
      state.setUiFontSize(size);
      applyUserFonts(state.fontFamilySans, state.fontFamilyMono, size);
    },
    setTerminalFontSize: s.setTerminalFontSize,
    setToolDisplayMode: s.setToolDisplayMode,
    setExtendedToolCallOutput: s.setExtendedToolCallOutput,
    setRichBlocksEnabled: s.setRichBlocksEnabled,
    setFactorySubagentNotifications: s.setFactorySubagentNotifications,
    setShowSidebarRunningCommands: s.setShowSidebarRunningCommands,
    setEditorGitGutterBase: s.setEditorGitGutterBase,
    setEditorMinimapEnabled: s.setEditorMinimapEnabled,
    setRevealActiveFileInTree: s.setRevealActiveFileInTree,
    setClaudetteMcpEnabled: s.setClaudetteMcpEnabled,
    setProjectViewIssuesPrsEnabled: s.setProjectViewIssuesPrsEnabled,
    changeLanguage: (lang) => i18n.changeLanguage(lang),
  };
}

/** Reset a registry setting from outside its section (search results). */
export async function resetRegistrySetting(def: SettingDef): Promise<void> {
  await resetSetting(def, { write: setAppSetting, effects: buildResetEffects() });
  notifySettingsChanged();
}
