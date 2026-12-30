import { useCallback, useEffect } from "react";
import { getAppSetting, getCodexDaybreakDefault, setAppSetting } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { daybreakSettingKey, daybreakStatus, modelDaybreakSupport, type DaybreakStatus } from "./daybreak";
import type { Model } from "./modelRegistry";

/** Daybreak for a chat: what its next turn runs with (`undefined` when it
 *  doesn't apply to `model`), and the toggle. */
export function useDaybreak(
  sessionId: string,
  model: Model | undefined,
): { status: DaybreakStatus | undefined; toggle: () => Promise<void> } {
  const choice = useAppStore((s) => s.daybreak[sessionId]);
  const codexDefault = useAppStore((s) => s.codexDaybreakDefault);
  const setDaybreak = useAppStore((s) => s.setDaybreak);
  const setCodexDaybreakDefault = useAppStore((s) => s.setCodexDaybreakDefault);
  const support = modelDaybreakSupport(model);
  const applies = support !== undefined;
  const loaded = choice !== undefined;

  useEffect(() => {
    if (!applies || loaded) return;
    let cancelled = false;
    getAppSetting(daybreakSettingKey(sessionId))
      .then((saved) => {
        if (!cancelled) setDaybreak(sessionId, saved === null ? null : saved === "true");
      })
      .catch((err) => console.error("[daybreak] load failed", err));
    return () => {
      cancelled = true;
    };
  }, [applies, loaded, sessionId, setDaybreak]);

  // Read again for each chat: `/daybreak` in the Codex CLI can change it.
  useEffect(() => {
    if (!applies) return;
    let cancelled = false;
    getCodexDaybreakDefault()
      .then((saved) => {
        if (!cancelled) setCodexDaybreakDefault(saved);
      })
      .catch((err) => console.error("[daybreak] reading Codex's preference failed", err));
    return () => {
      cancelled = true;
    };
  }, [applies, sessionId, setCodexDaybreakDefault]);

  const status = support && daybreakStatus(support, choice, codexDefault);
  const toggle = useCallback(async () => {
    const next = status !== "on";
    setDaybreak(sessionId, next);
    await setAppSetting(daybreakSettingKey(sessionId), String(next));
  }, [sessionId, setDaybreak, status]);

  return { status, toggle };
}
