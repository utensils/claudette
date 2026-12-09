// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";

const setTheme = vi.fn<(t: "light" | "dark" | null) => Promise<void>>();
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ setTheme }),
}));

import {
  __resetWindowThemeForTests,
  applyWindowTheme,
  clearWindowTheme,
  resolveSystemIsDark,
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

  it("de-duplicates and serializes calls in order", async () => {
    const order: Array<"light" | "dark" | null> = [];
    setTheme.mockImplementation(async (t) => {
      await Promise.resolve();
      order.push(t);
    });
    void applyWindowTheme("dark");
    void applyWindowTheme("dark");
    void applyWindowTheme("light");
    await clearWindowTheme();
    expect(order).toEqual(["dark", "light", null]);
  });

  it("logs a failure once, stops calling, and does not throw", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    setTheme.mockRejectedValue(new Error("not allowed"));
    await applyWindowTheme("dark");
    await applyWindowTheme("light");
    expect(setTheme).toHaveBeenCalledTimes(1);
    expect(warn).toHaveBeenCalledTimes(1);
    // System detection still works and reads matchMedia.
    expect(await resolveSystemIsDark()).toBe(false);
    warn.mockRestore();
  });
});
