// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../stores/useAppStore";

const setTheme = vi.fn<(t: "light" | "dark" | null) => Promise<void>>();
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ setTheme }),
}));

import {
  __resetWindowThemeForTests,
  applyWindowTheme,
  clearWindowTheme,
  resolveSystemIsDark,
  useWindowTheme,
  windowThemeFor,
} from "./windowTheme";

// Fake webview: matchMedia reports the forced window theme when set,
// otherwise the OS preference, like WebKit does.
let os: "light" | "dark";
let forced: "light" | "dark" | null;

beforeEach(() => {
  __resetWindowThemeForTests();
  os = "light";
  forced = null;
  setTheme.mockReset();
  setTheme.mockImplementation(async (t) => {
    forced = t;
  });
  window.matchMedia = ((q: string) => ({
    matches: q.includes("dark") && (forced ?? os) === "dark",
  })) as unknown as typeof window.matchMedia;
});

describe("windowThemeFor", () => {
  it("clears the override in system mode whatever the theme", () => {
    expect(windowThemeFor("dark", "system")).toBeNull();
    expect(windowThemeFor("light", "system")).toBeNull();
  });
  it("maps the effective theme's color-scheme in light and dark mode", () => {
    expect(windowThemeFor("light", "light")).toBe("light");
    expect(windowThemeFor("dark", "dark")).toBe("dark");
    // A custom dark theme chosen as the "light" slot still counts as dark.
    expect(windowThemeFor("dark", "light")).toBe("dark");
    expect(windowThemeFor("light", "dark")).toBe("light");
  });
  it("treats missing or unknown schemes as dark, like applyTheme", () => {
    expect(windowThemeFor(undefined, "dark")).toBe("dark");
    expect(windowThemeFor("", "light")).toBe("dark");
    expect(windowThemeFor(" light ", "dark")).toBe("light");
  });
});

describe("window theme sequencing", () => {
  it("system detection is not fooled by a forced theme", async () => {
    os = "light";
    await applyWindowTheme("dark");
    // The webview now echoes the forced value...
    expect(window.matchMedia("(prefers-color-scheme: dark)").matches).toBe(true);
    // ...but resolving the system value clears first and reads the OS.
    expect(await resolveSystemIsDark()).toBe(false);
    expect(setTheme).toHaveBeenLastCalledWith(null);
  });

  it("follows the OS again after leaving a forced theme", async () => {
    await applyWindowTheme("light");
    os = "dark"; // OS changed while forced
    expect(await resolveSystemIsDark()).toBe(true);
  });

  it("holds the second call until the first resolves, and ends on the last request", async () => {
    let release!: () => void;
    const held = new Promise<void>((r) => (release = r));
    setTheme.mockImplementationOnce(async (t) => {
      await held;
      forced = t;
    });
    const first = applyWindowTheme("dark");
    const second = applyWindowTheme("light");
    await Promise.resolve();
    await Promise.resolve();
    expect(setTheme).toHaveBeenCalledTimes(1);
    expect(setTheme).toHaveBeenLastCalledWith("dark");
    release();
    await Promise.all([first, second]);
    expect(setTheme.mock.calls.map((c) => c[0])).toEqual(["dark", "light"]);
    expect(forced).toBe("light");
  });

  it("de-duplicates repeated requests", async () => {
    await applyWindowTheme("dark");
    await applyWindowTheme("dark");
    await clearWindowTheme();
    await clearWindowTheme();
    expect(setTheme.mock.calls.map((c) => c[0])).toEqual(["dark", null]);
  });

  it("logs a failure once and keeps the app working", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    setTheme.mockRejectedValue(new Error("not allowed"));
    await applyWindowTheme("dark");
    await applyWindowTheme("light");
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
  });

  it("after a failed clear, keeps the last known OS value and retries the clear", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    os = "light";
    __resetWindowThemeForTests(); // learns OS = light while nothing is forced
    await applyWindowTheme("dark"); // window now forced dark, matchMedia echoes dark
    setTheme.mockRejectedValueOnce(new Error("boom"));
    // The clear fails: matchMedia still says dark, but that is the forced value.
    expect(await resolveSystemIsDark()).toBe(false);
    expect(forced).toBe("dark");
    // Next change retries the clear, and now the OS value is read for real.
    os = "dark";
    expect(await resolveSystemIsDark()).toBe(true);
    expect(forced).toBeNull();
    warn.mockRestore();
  });
});

describe("useWindowTheme", () => {
  async function mount(ready: boolean): Promise<(r: boolean) => Promise<void>> {
    const container = document.createElement("div");
    const root = createRoot(container);
    function Probe({ ready }: { ready: boolean }) {
      useWindowTheme(ready);
      return null;
    }
    await act(async () => root.render(createElement(Probe, { ready })));
    return async (r) => {
      await act(async () => root.render(createElement(Probe, { ready: r })));
    };
  }

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    document.documentElement.style.colorScheme = "light";
    useAppStore.setState({ themeMode: "dark", currentThemeId: "default-light" });
  });

  it("does not touch the window before the saved theme is applied", async () => {
    const rerender = await mount(false);
    expect(setTheme).not.toHaveBeenCalled();
    await rerender(true);
    expect(setTheme).toHaveBeenCalledTimes(1);
    expect(setTheme).toHaveBeenCalledWith("light");
  });

  it("clears in system mode and follows later theme changes", async () => {
    const rerender = await mount(true);
    await rerender(true);
    await act(async () => {
      document.documentElement.style.colorScheme = "dark";
      useAppStore.setState({ themeMode: "system", currentThemeId: "default-dark" });
    });
    expect(setTheme.mock.calls.map((c) => c[0])).toEqual(["light", null]);
  });
});
