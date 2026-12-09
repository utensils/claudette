// Keeps the native window theme in step with the app theme, so documents
// (which switch on `prefers-color-scheme` inside a sandboxed frame) follow
// the app instead of the OS. See #1158 / D30 on #1087.
//
// Once the window theme is forced, the app webview's own
// `matchMedia("(prefers-color-scheme: dark)")` reports the FORCED scheme.
// So in `system` mode the window theme is cleared, and the OS preference
// is only ever read after clearing (`resolveSystemIsDark`).

import { useEffect } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useAppStore } from "../stores/useAppStore";

export type WindowTheme = "light" | "dark" | null;
type ThemeMode = "light" | "dark" | "system";

/** Window theme for the app's mode and the effective theme's color-scheme.
 *  `null` (system mode) clears the override so the OS preference applies. */
export function windowThemeFor(
  colorScheme: string | undefined,
  mode: ThemeMode,
): WindowTheme {
  if (mode === "system") return null;
  // Same rule as applyTheme(): anything not declared light is dark.
  return colorScheme?.trim() === "light" ? "light" : "dark";
}

let current: WindowTheme | undefined; // last value requested; undefined = never set
let queue: Promise<void> = Promise.resolve();
let unsupported = false;

/** Set (or clear with null) the window theme. Calls are serialized and
 *  de-duplicated. A failure is logged once and disables further calls; the
 *  app theme itself is unaffected. */
export function applyWindowTheme(theme: WindowTheme): Promise<void> {
  queue = queue.then(async () => {
    if (unsupported || theme === current) return;
    try {
      await getCurrentWindow().setTheme(theme);
      current = theme;
    } catch (err) {
      unsupported = true;
      console.warn("Window theme is unavailable; documents will follow the OS theme:", err);
    }
  });
  return queue;
}

export const clearWindowTheme = (): Promise<void> => applyWindowTheme(null);

/** The real OS preference. Clears any forced window theme first, because
 *  while it is forced matchMedia reports the forced value. */
export async function resolveSystemIsDark(): Promise<boolean> {
  await clearWindowTheme();
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

/** Test-only: forget module state. */
export function __resetWindowThemeForTests(): void {
  current = undefined;
  queue = Promise.resolve();
  unsupported = false;
}

/** Mirror the app theme onto the window theme. `ready` must stay false until
 *  the saved theme has been loaded and applied, so a default store value is
 *  never forced and the startup OS read stays real. */
export function useWindowTheme(ready: boolean): void {
  const mode = useAppStore((s) => s.themeMode);
  const themeId = useAppStore((s) => s.currentThemeId);
  useEffect(() => {
    if (!ready) return;
    // applyTheme() has already run synchronously when these change.
    const root = document.documentElement;
    const scheme = getComputedStyle(root).colorScheme || root.style.colorScheme;
    void applyWindowTheme(windowThemeFor(scheme, mode));
  }, [ready, mode, themeId]);
}
