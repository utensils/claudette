// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const db = vi.hoisted(() => new Map<string, string>());

vi.mock("../../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/tauri")>()),
  listAppSettingsWithPrefix: vi.fn(() => Promise.resolve([...db.entries()])),
  getAppSetting: vi.fn((key: string) => Promise.resolve(db.get(key) ?? null)),
  setAppSetting: vi.fn((key: string, value: string) => {
    db.set(key, value);
    return Promise.resolve();
  }),
  deleteAppSetting: vi.fn((key: string) => {
    db.delete(key);
    return Promise.resolve();
  }),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, values?: Record<string, unknown>) =>
      values?.count !== undefined ? `${key}:${String(values.count)}` : key,
  }),
}));

import { useAppStore } from "../../stores/useAppStore";
import { cleanupUi, renderUi } from "../ui/test-render";
import { SettingsPage } from "./SettingsPage";

const sleep = (ms: number) => act(async () => new Promise<void>((r) => setTimeout(r, ms)));

function setValue(el: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(el, value);
  return act(async () => {
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function navButton(container: HTMLElement, label: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll<HTMLButtonElement>("nav button")).find((b) =>
    b.textContent?.startsWith(label),
  );
  if (!found) throw new Error(`No nav button for ${label}`);
  return found;
}

describe("SettingsPage", () => {
  beforeEach(() => {
    db.clear();
    useAppStore.setState({ settingsOpen: true, settingsSection: "appearance", settingsFocus: null });
  });

  afterEach(async () => {
    await cleanupUi();
  });

  it("leaves search mode when a nav section is clicked", async () => {
    const { container } = await renderUi(<SettingsPage />);
    await sleep(50);

    const search = container.querySelector<HTMLInputElement>("input[type='search']");
    if (!search) throw new Error("Expected the search field");
    await setValue(search, "font");
    expect(container.querySelector("section[aria-label='search_results_label']")).not.toBeNull();

    await act(async () => navButton(container, "settings:nav_editor").click());
    await sleep(50);

    expect(useAppStore.getState().settingsSection).toBe("editor");
    expect(search.value).toBe("");
    expect(container.querySelector("section[aria-label='search_results_label']")).toBeNull();
  });

  it("clears Modified only when the section changes", async () => {
    const { container } = await renderUi(<SettingsPage />);
    await sleep(50);
    const chip = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("filter_modified_only"),
    );
    await act(async () => chip?.click());
    expect(container.querySelector("section[aria-label='search_results_label']")).not.toBeNull();

    await act(async () => navButton(container, "settings:nav_editor").click());
    await sleep(50);
    expect(container.querySelector("section[aria-label='search_results_label']")).toBeNull();
  });

  it("shows the Modified tag and updates the nav count when a tracked setting changes", async () => {
    useAppStore.setState({ settingsSection: "editor" });
    const { container } = await renderUi(<SettingsPage />);
    await sleep(50);

    expect(container.textContent).not.toContain("row_modified");
    expect(navButton(container, "settings:nav_editor").querySelector("[aria-label^='nav_modified_count_aria']")).toBeNull();

    const minimap = container.querySelector<HTMLButtonElement>("[role='switch'][aria-label='editor_minimap_label']");
    if (!minimap) throw new Error("Expected the minimap switch");
    await act(async () => minimap.click());
    // The nav re-reads stored values shortly after the row announces the change.
    await sleep(400);

    expect(container.querySelector("[data-setting-id='editor-minimap']")?.textContent).toContain("row_modified");
    expect(navButton(container, "settings:nav_editor").textContent).toContain("1");
  });

  it("gives every themed row the same Modified treatment as the other rows", async () => {
    db.set("theme_mode", "light");
    useAppStore.setState({ settingsSection: "appearance", themeMode: "light" });
    const { container } = await renderUi(<SettingsPage />);
    await sleep(50);
    expect(container.querySelector("[data-setting-id='color-theme']")?.textContent).toContain("row_modified");
  });
});
