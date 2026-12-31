// @vitest-environment happy-dom
// Leaving the bot form through the real Settings page.

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listBots: vi.fn(),
  createBot: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
  listAppSettingsWithPrefix: vi.fn(),
  getAppSetting: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});
// The sections a move ends on are not under test.
vi.mock("../sections/GeneralSettings", () => ({ GeneralSettings: () => null }));
vi.mock("../sections/EditorSettings", () => ({ EditorSettings: () => null }));
vi.mock("../sections/ClaudeCodePluginsSettings", () => ({ ClaudeCodePluginsSettings: () => null }));

import { useAppStore } from "../../../stores/useAppStore";
import { hasUnsavedWork } from "../../../utils/unsavedWork";
import type { Bot } from "../../../types/bots";
import { click, field, flush, mustField, setText } from "../../factory/recipe/recipeTestKit";
import { SettingsPage } from "../SettingsPage";

let root: Root;
let container: HTMLElement;
const store = () => useAppStore.getState();
const search = () => container.querySelector<HTMLInputElement>('input[type="search"]')!;
const button = (label: string) => {
  const found = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
    b.textContent?.trim().startsWith(label),
  );
  if (!found) throw new Error(`no button ${label}`);
  return found;
};
const place = () => ({
  open: store().settingsOpen,
  section: store().settingsSection,
  query: search().value,
  modified: button("Modified").getAttribute("aria-pressed"),
});
const HERE = { open: true, section: "bots", query: "", modified: "false" };

beforeEach(async () => {
  for (const fn of Object.values(mocks)) fn.mockReset();
  mocks.listBots.mockResolvedValue({ bots: [], repository_problem: null });
  mocks.listFactoryBuiltinBriefs.mockResolvedValue([]);
  mocks.listSlashCommands.mockResolvedValue([]);
  mocks.listAppSettingsWithPrefix.mockResolvedValue([]);
  mocks.getAppSetting.mockResolvedValue(null);
  useAppStore.setState({
    repositories: [],
    workspaces: [],
    selectedWorkspaceId: null,
    settingsOpen: true,
    settingsSection: "bots",
    settingsFocus: null,
    documentsOpen: false,
    schedulerOpen: false,
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => root.render(<SettingsPage />));
  await vi.waitFor(async () => {
    await flush();
    mustField("new");
  }, 8000);
  await click(mustField("new"));
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const change = () => setText(mustField<HTMLInputElement>("name"), "Sec");

const MOVES: [string, () => Promise<void>, ReturnType<typeof place>][] = [
  ["the settings search", () => setText(search(), "f"), { ...HERE, query: "f" }],
  ["the Modified filter", () => click(button("Modified")), { ...HERE, modified: "true" }],
  ["another section", () => click(button("Editor")), { ...HERE, section: "editor" }],
  ["Back to app", () => click(button("Back to app")), { ...HERE, open: false, section: null }],
  [
    "a command that opens another section",
    () => act(async () => store().openSettings("editor")),
    { ...HERE, section: "editor" },
  ],
  [
    "a command that opens the plugins",
    () => act(async () => store().openPluginSettings()),
    { ...HERE, section: "claude-code-plugins" },
  ],
];

describe.each(MOVES)("leaving the bot form through %s", (_name, move, there) => {
  it("asks first, and Keep editing leaves everything as it was", async () => {
    await change();
    await move();
    expect(place()).toEqual(HERE);
    expect(document.activeElement).toBe(mustField("discard.keep"));
    await click(mustField("discard.keep"));
    expect(field("discard")).toBeNull();
    expect(place()).toEqual(HERE);
    expect(mustField<HTMLInputElement>("name").value).toBe("Sec");
  });

  it("goes there after Discard", async () => {
    await change();
    await move();
    await click(mustField("discard.confirm"));
    await flush();
    expect(field("save")).toBeNull();
    expect(place()).toEqual(there);
  });

  it("asks nothing when the form is unchanged", async () => {
    await move();
    await flush();
    expect(field("save")).toBeNull();
    expect(place()).toEqual(there);
  });
});

describe("Cancel", () => {
  it("asks first when there are unsaved changes, and Keep editing keeps them", async () => {
    await change();
    await click(mustField("close"));
    expect(document.activeElement).toBe(mustField("discard.keep"));
    await click(mustField("discard.keep"));
    expect(field("discard")).toBeNull();
    expect(mustField<HTMLInputElement>("name").value).toBe("Sec");
  });

  it("closes the form after Discard", async () => {
    await change();
    expect(hasUnsavedWork(store())).toBe(true);
    await click(mustField("close"));
    await click(mustField("discard.confirm"));
    expect(hasUnsavedWork(store())).toBe(false);
    expect(field("save")).toBeNull();
    expect(place()).toEqual(HERE);
  });

  it("closes an unchanged form at once", async () => {
    await click(mustField("close"));
    expect(field("save")).toBeNull();
  });
});

it("puts focus back in the search field after Discard, so typing goes on", async () => {
  await change();
  search().focus();
  await setText(search(), "f");
  await click(mustField("discard.confirm"));
  expect(document.activeElement).toBe(search());
});

it("does not ask when the section shown is picked again", async () => {
  await change();
  await click(button("Bots"));
  expect(field("discard")).toBeNull();
  expect(mustField<HTMLInputElement>("name").value).toBe("Sec");
});

it("forgets a move that was refused", async () => {
  await change();
  await click(button("Editor"));
  await click(mustField("discard.keep"));
  const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  await act(async () => void document.body.dispatchEvent(escape));
  await click(mustField("discard.confirm"));
  expect(place()).toEqual(HERE);
  expect(mustField("new")).toBeTruthy();
});

it("carries out the last of two moves", async () => {
  await change();
  await click(button("Editor"));
  await click(button("Back to app"));
  await click(mustField("discard.confirm"));
  expect(store().settingsOpen).toBe(false);
});

it("brings a hidden form back on screen to ask", async () => {
  await change();
  await act(async () => store().openDocuments());
  expect(store().settingsOpen).toBe(false);
  await act(async () => store().openSettings());
  expect(place()).toEqual(HERE);
  expect(store().documentsOpen).toBe(false);
  expect(mustField("discard")).toBeTruthy();
});

it("drops the question when a running save succeeds", async () => {
  let finish!: () => void;
  mocks.createBot.mockImplementation(
    (bot: Bot) => new Promise((resolve) => (finish = () => resolve({ bot, warnings: [] }))),
  );
  await setText(mustField<HTMLInputElement>("handle"), "sec");
  await setText(mustField<HTMLTextAreaElement>("instructions.inline"), "x");
  await click(mustField("save"));
  await click(button("Editor"));
  expect(mustField("discard")).toBeTruthy();
  await act(async () => finish());
  await flush();
  expect(field("discard")).toBeNull();
  expect(place()).toEqual(HERE);
});
