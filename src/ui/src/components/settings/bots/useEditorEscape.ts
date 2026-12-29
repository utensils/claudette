import { useEffect, useRef, type RefObject } from "react";
import { shouldDeferSettingsEscapeForElement } from "../../../hooks/useKeyboardShortcuts";
import { useSettingsOverlay } from "../../../hooks/useSettingsOverlay";
import { useAppStore } from "../../../stores/useAppStore";

/**
 * Give Escape to an editor inside Settings while it is mounted, so it never
 * closes Settings under an unsaved draft.
 *
 * It listens on the window because WebKit leaves focus on the page after a
 * click on a button. It runs before the app's own Escape handler and stops
 * it: `onEscape` may close the editor, and that handler would then find no
 * overlay and close Settings as well.
 */
export function useEditorEscape(root: RefObject<HTMLElement | null>, onEscape: () => void) {
  useSettingsOverlay(true);
  const latest = useRef(onEscape);
  useEffect(() => {
    latest.current = onEscape;
  });
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.isComposing) return;
      const { settingsOpen, commandPaletteOpen, fuzzyFinderOpen, activeModal } = useAppStore.getState();
      // Settings stays mounted behind the app once it has been opened.
      if (!settingsOpen) return;
      if (commandPaletteOpen || fuzzyFinderOpen || activeModal) return;
      // Another field on the page, such as the settings search, keeps its own Escape.
      const active = document.activeElement;
      if (!root.current?.contains(active) && shouldDeferSettingsEscapeForElement(active)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      latest.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [root]);
}
