// Cmd/Ctrl+Z for the editor, without taking it from anything that has its own.
import { useEffect, useRef, type RefObject } from "react";
import { useAppStore } from "../../../stores/useAppStore";

/** Fields that undo their own typing. */
const TYPED = 'textarea, [contenteditable="true"], input:not([type="checkbox"]):not([type="radio"])';

export function useUndoKeys(root: RefObject<HTMLElement | null>, undo: () => void, redo: () => void) {
  const latest = useRef({ undo, redo });
  useEffect(() => {
    latest.current = { undo, redo };
  });
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.defaultPrevented) return;
      const key = e.key.toLowerCase();
      if (key !== "z" && key !== "y") return;
      const s = useAppStore.getState();
      // The editor stays mounted while another view is shown over it.
      if (!s.workflowsOpen || s.workflowsRunId !== null || s.settingsOpen || s.commandPaletteOpen || s.fuzzyFinderOpen || s.activeModal) return;
      // Where the keys were typed: the focused element, or the page.
      const at = e.target instanceof Element ? e.target : null;
      if (at && at !== document.body && !root.current?.contains(at)) return;
      if (at?.matches(TYPED)) return;
      e.preventDefault();
      if (key === "y" || e.shiftKey) latest.current.redo();
      else latest.current.undo();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [root]);
}
