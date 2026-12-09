// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";

const setTheme = vi.fn<(t: "light" | "dark" | null) => Promise<void>>();
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setTheme }) }));
vi.mock("../../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../services/tauri")>()),
  listUserThemes: vi.fn().mockResolvedValue([]),
  setAppSetting: vi.fn().mockResolvedValue(undefined),
}));

import { useAppStore } from "../../../stores/useAppStore";
import { __resetWindowThemeForTests, applyWindowTheme } from "../../../utils/windowTheme";
import { AppearanceSettings } from "./AppearanceSettings";

describe("AppearanceSettings follow-system switch", () => {
  let forced: "light" | "dark" | null = null;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    forced = null;
    setTheme.mockReset();
    setTheme.mockImplementation(async (t) => {
      forced = t;
    });
    // The OS is dark; matchMedia echoes the forced window theme when set.
    window.matchMedia = ((q: string) => ({
      matches: q.includes("dark") && (forced ?? "dark") === "dark",
    })) as unknown as typeof window.matchMedia;
    __resetWindowThemeForTests();
    useAppStore.setState({
      themeMode: "light",
      themeDark: "default-dark",
      themeLight: "default-light",
      currentThemeId: "default-light",
    });
  });

  it("reads the OS value, not the forced light theme, when switching to system", async () => {
    await applyWindowTheme("light"); // app is in light mode: window forced light
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => root.render(<AppearanceSettings />));
    await act(async () => {}); // let loadAllThemes resolve
    const toggle = container.querySelector<HTMLElement>(
      "[role=switch], input[type=checkbox]",
    );
    expect(toggle).not.toBeNull();
    await act(async () => {
      toggle!.click();
    });
    await act(async () => {});
    expect(setTheme).toHaveBeenLastCalledWith(null);
    expect(useAppStore.getState().themeMode).toBe("system");
    // An echo of the forced light theme would have picked default-light.
    expect(useAppStore.getState().currentThemeId).toBe("default-dark");
    await act(async () => root.unmount());
  });
});
