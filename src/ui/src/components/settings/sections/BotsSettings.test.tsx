// @vitest-environment happy-dom

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listBots: vi.fn(),
  createBot: vi.fn(),
  updateBot: vi.fn(),
  deleteBot: vi.fn(),
  approveRepositoryBot: vi.fn(),
  revokeRepositoryBotApproval: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useKeyboardShortcuts } from "../../../hooks/useKeyboardShortcuts";
import { useAppStore } from "../../../stores/useAppStore";
import type { Bot, ListedBot } from "../../../types/bots";
import type { Repository } from "../../../types/repository";
import { click, field, flush, mustField, setSelect, setText } from "../../factory/recipe/recipeTestKit";
import { newBot } from "../bots/botModel";
import { BotsSettings } from "./BotsSettings";

let root: Root;
let container: HTMLElement;
let stored: ListedBot[];
const text = () => document.body.textContent ?? "";

const makeBot = (handle: string, over: Partial<Bot> = {}): Bot => ({
  ...newBot(),
  handle,
  name: handle.toUpperCase(),
  instructions: { inline: `Do ${handle}.`, skill: null, command: null, builtin: null, append: null },
  ...over,
});
const app = (bot: Bot, over: Partial<ListedBot> = {}): ListedBot => ({
  source: "app",
  handle: bot.handle,
  bot,
  issues: [],
  shadowed_by: null,
  unavailable: null,
  approval: "not_needed",
  access: bot.permission,
  fingerprint: null,
  ...over,
});
const builtin = (bot: Bot) => app(bot, { source: "builtin" });
const repoBot = (bot: Bot, over: Partial<ListedBot> = {}) =>
  app(bot, { source: "repository", approval: "needed", access: null, fingerprint: "f1", ...over });

const repo = (id: string, remote: string | null = null): Repository => ({
  id,
  path: `/repos/${id}`,
  name: `Repo ${id}`,
  path_slug: id,
  icon: null,
  created_at: "",
  setup_script: null,
  custom_instructions: null,
  sort_order: 0,
  branch_rename_preferences: null,
  setup_script_auto_run: false,
  archive_script: null,
  archive_script_auto_run: false,
  base_branch: null,
  default_remote: null,
  required_inputs: null,
  path_valid: true,
  remote_connection_id: remote,
});

async function mount() {
  await act(async () => root.render(<BotsSettings />));
  await flush();
}
const rowOf = (key: string) => {
  const el = document.querySelector<HTMLElement>(`[data-bot="${key}"]`);
  if (!el) throw new Error(`no row ${key}`);
  return el;
};
const buttons = (key: string) =>
  [...rowOf(key).querySelectorAll<HTMLElement>("[data-field]")].map((b) => b.dataset.field);
const radio = (value: string) => {
  const el = document.querySelector<HTMLInputElement>(`input[type="radio"][value="${value}"]`);
  if (!el) throw new Error(`no level ${value}`);
  return el;
};
/** The text an element's `aria-describedby` points at. */
const describedBy = (el: HTMLElement) =>
  (el.getAttribute("aria-describedby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent ?? "")
    .join(" ");

beforeEach(() => {
  for (const fn of Object.values(mocks)) fn.mockReset();
  stored = [
    app(makeBot("mine")),
    builtin(makeBot("reviewer")),
    repoBot(makeBot("repo-bot", { permission: "full" })),
  ];
  mocks.listBots.mockImplementation(async () => ({ bots: stored, repository_problem: null }));
  mocks.createBot.mockImplementation(async (bot: Bot) => ({ bot, warnings: [] }));
  mocks.updateBot.mockImplementation(async (_h: string, bot: Bot) => ({ bot, warnings: [] }));
  mocks.deleteBot.mockResolvedValue(undefined);
  mocks.approveRepositoryBot.mockResolvedValue(undefined);
  mocks.revokeRepositoryBotApproval.mockResolvedValue(undefined);
  mocks.listFactoryBuiltinBriefs.mockResolvedValue(["reviewer"]);
  mocks.listSlashCommands.mockResolvedValue([]);
  useAppStore.setState({
    repositories: [repo("r1"), repo("r2"), repo("far", "conn")],
    workspaces: [],
    selectedWorkspaceId: null,
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("the list", () => {
  it("lets only the owner's bots be changed, and every bot be duplicated and exported", async () => {
    await mount();
    expect(buttons("app:mine")).toEqual(["edit", "duplicate", "export", "delete"]);
    expect(buttons("builtin:reviewer")).toEqual(["details", "duplicate", "export"]);
    expect(buttons("repository:repo-bot")).toEqual(["details", "duplicate", "export"]);
  });

  it("offers this machine's repositories and reads the picked one", async () => {
    await mount();
    expect(mocks.listBots).toHaveBeenLastCalledWith("r1");
    const pick = mustField<HTMLSelectElement>("repository");
    expect([...pick.options].map((o) => o.value)).toEqual(["r1", "r2"]);
    await setSelect(pick, "r2");
    await flush();
    expect(mocks.listBots).toHaveBeenLastCalledWith("r2");
  });

  it("shows no rows of the last repository while another one loads", async () => {
    await mount();
    mocks.listBots.mockReturnValue(new Promise(() => {}));
    await setSelect(mustField<HTMLSelectElement>("repository"), "r2");
    expect(document.querySelector("[data-bot]")).toBeNull();
  });

  it("shows what is wrong with an unreadable bot, which can still be deleted", async () => {
    stored = [app(makeBot("x"), { bot: null, issues: [{ issue: "unsupported_format_version", version: 9 }] })];
    await mount();
    expect(rowOf("app:x").textContent).toContain("format version 9");
    expect(buttons("app:x")).toEqual(["delete"]);
  });

  it("says why a repository's bots are missing and still lists the others", async () => {
    mocks.listBots.mockResolvedValue({ bots: stored.slice(0, 2), repository_problem: "bad json" });
    await mount();
    expect(text()).toContain("bad json");
    expect(rowOf("app:mine")).toBeTruthy();
  });

  it("deletes after a second click, with focus kept on a live button", async () => {
    await mount();
    await click(mustField("delete", rowOf("app:mine")));
    expect(mocks.deleteBot).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(mustField("delete.keep"));
    await click(mustField("delete.keep"));
    expect(document.activeElement).toBe(mustField("delete", rowOf("app:mine")));
    await click(mustField("delete", rowOf("app:mine")));
    stored = stored.slice(1);
    await click(mustField("delete.confirm"));
    await flush();
    expect(mocks.deleteBot).toHaveBeenCalledWith("mine");
    expect(document.activeElement).toBe(mustField("new"));
    expect(text()).toContain("Deleted MINE.");
  });
});

it("opens the row that was clicked when two bots share a handle", async () => {
  stored = [
    repoBot(makeBot("twin", { purpose: "First." })),
    repoBot(makeBot("twin", { purpose: "Second." }), {
      fingerprint: null,
      issues: [{ issue: "duplicate_handle", handle: "twin" }],
    }),
  ];
  await mount();
  await click(mustField("details", document.querySelectorAll<HTMLElement>('[data-bot="repository:twin"]')[1]));
  expect(document.querySelector('[data-testid="bot-details"]')!.textContent).toContain("Second.");
  expect(field("approve")).toBeNull();
});

describe("a built-in the repository's own bot stands before", () => {
  const implementer = (unavailable: ListedBot["unavailable"]): ListedBot => ({
    ...builtin(makeBot("implementer")),
    access: null,
    unavailable,
  });

  it("offers to withdraw the approval that is left of a bot that is gone", async () => {
    stored = [implementer("approval_left")];
    await mount();
    expect(rowOf("builtin:implementer").textContent).toContain("can't be found now");
    stored = [builtin(makeBot("implementer"))];
    await click(mustField("revoke", rowOf("builtin:implementer")));
    await flush();
    expect(mocks.revokeRepositoryBotApproval).toHaveBeenCalledWith("r1", "implementer");
    expect(text()).toContain("Withdrew the approval of IMPLEMENTER.");
    expect(field("revoke")).toBeNull();
  });

  it("says it is not available while the repository's bots cannot be read", async () => {
    stored = [implementer("repository_unreadable")];
    mocks.listBots.mockResolvedValue({ bots: stored, repository_problem: "bad json" });
    await mount();
    expect(rowOf("builtin:implementer").textContent).toContain("its bots can't be read");
    expect(field("revoke")).toBeNull();
  });
});

describe("when the bots cannot be read after an action", () => {
  it.each<[string, () => Promise<void>, string]>([
    [
      "a delete",
      async () => {
        await click(mustField("delete", rowOf("app:mine")));
        await click(mustField("delete.confirm"));
      },
      "Deleted",
    ],
    ["a withdrawn approval", () => click(mustField("revoke")), "Withdrew"],
    [
      "an approval",
      async () => {
        await click(mustField("details", rowOf("repository:repo-bot")));
        await click(mustField("approve"));
      },
      "Approved REPO-BOT",
    ],
  ])("shows only the error after %s", async (_action, run, done) => {
    stored = [app(makeBot("mine")), repoBot(makeBot("repo-bot"), { approval: "approved", access: "review" })];
    await mount();
    mocks.listBots.mockRejectedValue({ code: "x", message: "disk gone" });
    await run();
    await flush();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("disk gone");
    expect(text()).not.toContain(done);
  });
});

describe("the form", () => {
  it("shows the icons only while one is being picked", async () => {
    await mount();
    await click(mustField("new"));
    await click([...mustField("picture").querySelectorAll<HTMLElement>('[role="radio"]')][1]);
    const choose = mustField("picture.choose");
    expect(choose.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector('[aria-label="shield"]')).toBeNull();
    await click(choose);
    await click(document.querySelector<HTMLElement>('[aria-label="shield"]')!);
    expect(document.querySelector('[aria-label="shield"]')).toBeNull();
    expect(document.activeElement).toBe(choose);
    expect(choose.textContent).toContain("shield");
  });

  it("opens a new bot with the handle the Workflows page asked for", async () => {
    useAppStore.setState({ newBotRequest: { handle: "security-reviewer", edits: false } });
    await mount();
    await flush();
    expect(mustField<HTMLInputElement>("handle").value).toBe("security-reviewer");
    expect(mustField<HTMLInputElement>("name").value).toBe("Security reviewer");
    expect(useAppStore.getState().newBotRequest).toBeNull();
    expect(radio("review").checked).toBe(true);
  });

  it("starts a bot for a step that edits with that access", async () => {
    useAppStore.setState({ newBotRequest: { handle: "implementer", edits: true } });
    await mount();
    await flush();
    expect(radio("standard").checked).toBe(true);
  });

  it("says why a second bot did not open over a draft", async () => {
    useAppStore.setState({ newBotRequest: null });
    await mount();
    await click(mustField("new"));
    await flush();
    await act(async () => useAppStore.setState({ newBotRequest: { handle: "implementer", edits: true } }));
    await flush();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("then create @implementer");
    expect(mustField<HTMLInputElement>("handle").value).toBe("");
    expect(useAppStore.getState().newBotRequest).toBeNull();
  });

  it("creates a bot from every field", async () => {
    await mount();
    await click(mustField("new"));
    await flush();
    await setText(mustField<HTMLInputElement>("name"), "Sec");
    await setText(mustField<HTMLInputElement>("handle"), "sec");
    await setText(mustField<HTMLInputElement>("purpose"), "Looks for holes.");
    await click([...mustField("picture").querySelectorAll<HTMLElement>('[role="radio"]')][2]);
    await setText(mustField<HTMLInputElement>("picture.emoji"), "🔒");
    await setText(mustField<HTMLTextAreaElement>("instructions.inline"), "Look.");
    await setText(mustField<HTMLTextAreaElement>("instructions.append"), "Twice.");
    await setSelect(mustField<HTMLSelectElement>("agent.model"), "anthropic::opus");
    await click(mustField("fallback.add"));
    await setSelect(mustField<HTMLSelectElement>("fallback.0.model"), "anthropic::");
    await click(radio("readonly"));
    await setSelect(mustField<HTMLSelectElement>("answer_format"), "findings");
    await setText(mustField<HTMLInputElement>("timeout"), "5");
    stored = [...stored, app(makeBot("sec"))];
    await click(mustField("save"));
    await flush();
    expect(mocks.createBot).toHaveBeenCalledWith({
      format_version: 1,
      handle: "sec",
      name: "Sec",
      picture: { emoji: "🔒" },
      purpose: "Looks for holes.",
      instructions: { inline: "Look.", skill: null, command: null, builtin: null, append: "Twice." },
      agent: { backend_id: "anthropic", model: "opus", effort: null },
      fallback: [{ backend_id: "anthropic", model: null, effort: null }],
      permission: "readonly",
      answer_format: "findings",
      timeout_minutes: 5,
    });
    expect(document.activeElement).toBe(mustField("edit", rowOf("app:sec")));
  });

  it("shows no problem until a save, then each by its field with focus on the first", async () => {
    await mount();
    await click(mustField("new"));
    await flush();
    expect(document.querySelector('[role="alert"]')).toBeNull();
    await setText(mustField<HTMLInputElement>("timeout"), "0");
    await click(mustField("save"));
    expect(mocks.createBot).not.toHaveBeenCalled();
    const handle = mustField("handle");
    expect(document.activeElement).toBe(handle);
    expect(handle.getAttribute("aria-invalid")).toBe("true");
    expect(describedBy(handle)).toContain("A handle is 1 to 64");
    expect(describedBy(mustField("instructions"))).toContain("A bot needs instructions");
    expect(describedBy(mustField("timeout"))).toContain("at least 1 minute");
  });

  it("puts a handle the backend refuses as taken by the handle", async () => {
    mocks.createBot.mockRejectedValue({ code: "bot_handle_taken", message: "raw" });
    await mount();
    await click(mustField("new"));
    await setText(mustField<HTMLInputElement>("handle"), "late");
    await setText(mustField<HTMLTextAreaElement>("instructions.inline"), "x");
    await click(mustField("save"));
    await flush();
    expect(describedBy(mustField("handle"))).toContain("already has this handle");
    expect(text()).not.toContain("raw");
  });

  it("stays open to show a slash-command warning by its agent, then updates instead of creating again", async () => {
    mocks.createBot.mockImplementation(async (bot: Bot) => ({
      bot,
      warnings: [{ issue: "command_prompt_not_native", fallback: 0, name: "audit" }],
    }));
    await mount();
    await click(mustField("new"));
    await setText(mustField<HTMLInputElement>("handle"), "sec");
    await setSelect(mustField<HTMLSelectElement>("instructions.mode"), "command");
    await setText(mustField<HTMLInputElement>("instructions.command"), "audit");
    await click(mustField("fallback.add"));
    await click(mustField("save"));
    await flush();
    expect(mustField("agent").textContent).not.toContain("/audit");
    expect(mustField("fallback").textContent).toContain("/audit");

    await click(mustField("fallback.0.remove"));
    expect(text()).not.toContain("/audit");
    await click(mustField("save"));
    await flush();
    expect(mocks.createBot).toHaveBeenCalledTimes(1);
    expect(mocks.updateBot).toHaveBeenCalledWith("sec", expect.objectContaining({ fallback: [] }));
  });

  it("saves raised access only once it is confirmed, and asks again after another change", async () => {
    await mount();
    await click(mustField("edit", rowOf("app:mine")));
    expect(field("access.confirm")).toBeNull();
    await click(radio("standard"));
    expect(text()).toContain("change files in your workspace without asking you");
    await click(mustField("save"));
    expect(mocks.updateBot).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(mustField("access.confirm"));
    expect(describedBy(mustField("access.confirm"))).toContain("Tick the box");

    await click(mustField("access.confirm"));
    await click(radio("full"));
    expect(mustField<HTMLInputElement>("access.confirm").checked).toBe(false);
    await click(mustField("access.confirm"));
    await click(mustField("save"));
    await flush();
    expect(mocks.updateBot).toHaveBeenCalledWith("mine", expect.objectContaining({ permission: "full" }));
  });

  it("duplicates a repository bot as a read-only app bot under a free handle", async () => {
    await mount();
    await click(mustField("duplicate", rowOf("repository:repo-bot")));
    expect(mustField<HTMLInputElement>("handle").value).toBe("repo-bot-copy");
    expect(radio("review").checked).toBe(true);
    expect(text()).toContain("The original asks for more access");
    await click(mustField("save"));
    await flush();
    expect(mocks.createBot).toHaveBeenCalledWith(expect.objectContaining({ permission: "review" }));
  });
});

/** A promise the test settles by hand. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("a save that takes a while", () => {
  const fields = () => mustField<HTMLFieldSetElement>("fields");
  const openMine = async () => {
    await click(mustField("edit", rowOf("app:mine")));
    await setText(mustField<HTMLInputElement>("name"), "Renamed");
  };

  it("locks the fields until the list is read again, but not Cancel", async () => {
    const saving = deferred<{ bot: Bot; warnings: [] }>();
    mocks.updateBot.mockReturnValue(saving.promise);
    await mount();
    await openMine();
    expect(fields().disabled).toBe(false);
    const reading = deferred<{ bots: ListedBot[]; repository_problem: null }>();
    mocks.listBots.mockReturnValue(reading.promise);
    await click(mustField("save"));
    expect(fields().disabled).toBe(true);
    for (const el of document.querySelectorAll('[data-testid="bot-editor"] :is(input, select, textarea)')) {
      expect(fields().contains(el)).toBe(true);
    }
    expect(fields().contains(mustField("close"))).toBe(false);

    saving.resolve({ bot: makeBot("mine"), warnings: [] });
    await flush();
    expect(fields().disabled).toBe(true);
    reading.resolve({ bots: stored, repository_problem: null });
    await flush();
    expect(field("save")).toBeNull();
  });

  it("gives the fields back when the save fails, with focus on a taken handle", async () => {
    const saving = deferred<never>();
    mocks.updateBot.mockReturnValue(saving.promise);
    await mount();
    await openMine();
    const handle = mustField("handle");
    let lockedAtFocus: boolean | null = null;
    handle.addEventListener("focus", () => {
      lockedAtFocus = fields().disabled;
    });
    await click(mustField("save"));
    saving.reject({ code: "bot_handle_taken", message: "raw" });
    await flush();
    expect(fields().disabled).toBe(false);
    expect(document.activeElement).toBe(handle);
    expect(lockedAtFocus).toBe(false);
  });

  it.each(["app:mine", "app:other"])("closes only the form that was saved, not a later one of %s", async (later) => {
    stored = [app(makeBot("mine")), app(makeBot("other"))];
    const saving = deferred<{ bot: Bot; warnings: [] }>();
    mocks.updateBot.mockReturnValue(saving.promise);
    await mount();
    await openMine();
    await click(mustField("save"));
    await click(mustField("close"));
    await click(mustField("edit", rowOf(later)));
    await setText(mustField<HTMLInputElement>("purpose"), "Typed since.");
    saving.resolve({ bot: makeBot("mine"), warnings: [] });
    await flush();
    await flush();
    expect(mustField<HTMLInputElement>("purpose").value).toBe("Typed since.");
  });
});

describe("Escape in the form", () => {
  /** With the app's own Escape handler, which closes Settings when nothing inside claims the key. */
  function WithShortcuts() {
    useKeyboardShortcuts();
    return <BotsSettings />;
  }
  const escape = async () => {
    await act(async () => {
      (document.activeElement ?? document.body).dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true }),
      );
    });
    await flush();
  };
  const settingsOpen = () => useAppStore.getState().settingsOpen;

  beforeEach(async () => {
    useAppStore.setState({ settingsOpen: true, settingsOverlayCount: 0 });
    await act(async () => root.render(<WithShortcuts />));
    await flush();
  });

  it("closes Settings from the list, as before", async () => {
    await escape();
    expect(settingsOpen()).toBe(false);
  });

  it.each<[string, () => HTMLElement]>([
    ["a radio", () => radio("readonly")],
    ["a button", () => mustField("fallback.add")],
    ["a text field", () => mustField("name")],
    ["the page, where WebKit leaves focus after a click", () => document.body],
  ])("from %s keeps Settings open and a changed draft intact", async (_from, target) => {
    await click(mustField("new"));
    await setText(mustField<HTMLInputElement>("name"), "Sec");
    await setText(mustField<HTMLTextAreaElement>("instructions.inline"), "Long text.");
    (document.activeElement as HTMLElement | null)?.blur();
    target().focus();
    const before = document.activeElement;
    await escape();
    expect(settingsOpen()).toBe(true);
    expect(document.activeElement).toBe(mustField("discard.keep"));

    // A second Escape takes the safe answer.
    await escape();
    expect(settingsOpen()).toBe(true);
    expect(field("discard")).toBeNull();
    expect(document.activeElement).toBe(before === document.body ? document.querySelector("h2") : before);
    expect(mustField<HTMLInputElement>("name").value).toBe("Sec");
    expect(mustField<HTMLTextAreaElement>("instructions.inline").value).toBe("Long text.");
  });

  it("drops the draft only when told to", async () => {
    await click(mustField("edit", rowOf("app:mine")));
    await click(radio("readonly"));
    await escape();
    await click(mustField("discard.confirm"));
    await flush();
    expect(field("save")).toBeNull();
    expect(settingsOpen()).toBe(true);
    expect(mocks.updateBot).not.toHaveBeenCalled();
  });

  it("goes back to the list, not out of Settings, when nothing changed", async () => {
    await click(mustField("edit", rowOf("app:mine")));
    await escape();
    expect(field("save")).toBeNull();
    expect(settingsOpen()).toBe(true);
    await escape();
    expect(settingsOpen()).toBe(false);
  });

  it("does nothing while Settings is not on screen", async () => {
    await click(mustField("new"));
    await setText(mustField<HTMLInputElement>("name"), "Sec");
    (document.activeElement as HTMLElement | null)?.blur();
    await act(async () => useAppStore.setState({ settingsOpen: false }));
    const seen = vi.fn();
    window.addEventListener("keydown", seen);
    await escape();
    window.removeEventListener("keydown", seen);
    expect(seen).toHaveBeenCalledTimes(1);
    expect(field("discard")).toBeNull();
    expect(mustField<HTMLInputElement>("name").value).toBe("Sec");
  });

  it("closes the icons first", async () => {
    await click(mustField("new"));
    await click([...mustField("picture").querySelectorAll<HTMLElement>('[role="radio"]')][1]);
    await click(mustField("picture.choose"));
    await escape();
    expect(mustField("picture.choose").getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(mustField("picture.choose"));
    expect(field("discard")).toBeNull();
    expect(settingsOpen()).toBe(true);
  });

  it("counts a saved draft as unchanged", async () => {
    mocks.createBot.mockImplementation(async (bot: Bot) => ({
      bot,
      warnings: [{ issue: "command_prompt_not_native", name: "audit" }],
    }));
    await click(mustField("new"));
    await setText(mustField<HTMLInputElement>("handle"), "sec");
    await setText(mustField<HTMLTextAreaElement>("instructions.inline"), "x");
    await click(mustField("save"));
    await flush();
    await escape();
    expect(field("save")).toBeNull();
    expect(settingsOpen()).toBe(true);
  });
});

describe("approving a repository bot", () => {
  it("shows its instructions and access first, and grants read-only review by default", async () => {
    await mount();
    expect(rowOf("repository:repo-bot").textContent).toContain("Needs approval");
    await click(mustField("details", rowOf("repository:repo-bot")));
    expect(mustField("details.instructions").textContent).toContain("Do repo-bot.");
    expect(mustField("details.access").textContent).toContain("Full access");
    expect(mocks.approveRepositoryBot).not.toHaveBeenCalled();
    await click(mustField("approve"));
    await flush();
    expect(mocks.approveRepositoryBot).toHaveBeenCalledWith("r1", "repo-bot", "f1", "review");
    expect(document.activeElement).toBe(mustField("details", rowOf("repository:repo-bot")));
  });

  it("keeps Tab inside the dialog and gives focus back on Escape", async () => {
    await mount();
    await click(mustField("details", rowOf("repository:repo-bot")));
    const dialog = document.querySelector<HTMLElement>('[data-testid="bot-details"]')!;
    expect(document.activeElement).toBe(dialog);
    const press = (key: string, shiftKey = false) =>
      act(async () => {
        document.activeElement!.dispatchEvent(
          new KeyboardEvent("keydown", { key, shiftKey, bubbles: true, cancelable: true }),
        );
      });
    await press("Tab", true);
    expect(document.activeElement).toBe(mustField("details.close"));
    await press("Tab");
    expect(document.activeElement).toBe(dialog.querySelector("pre"));
    await press("Escape");
    expect(field("approve")).toBeNull();
    expect(document.activeElement).toBe(mustField("details", rowOf("repository:repo-bot")));
  });

  it("drops the last result when the bots are read again", async () => {
    await mount();
    await click(mustField("details", rowOf("repository:repo-bot")));
    await click(mustField("approve"));
    await flush();
    expect(text()).toContain("Approved REPO-BOT.");
    await click(mustField("reload"));
    await flush();
    expect(text()).not.toContain("Approved REPO-BOT.");
  });

  it("needs a confirmation to grant more, and offers nothing the bot did not ask for", async () => {
    stored = [repoBot(makeBot("repo-bot", { permission: "standard" }))];
    await mount();
    await click(mustField("details"));
    expect(document.querySelector('input[value="full"]')).toBeNull();
    await click(radio("standard"));
    await click(mustField("approve"));
    expect(mocks.approveRepositoryBot).not.toHaveBeenCalled();
    await click(mustField("access.confirm"));
    await click(mustField("approve"));
    await flush();
    expect(mocks.approveRepositoryBot).toHaveBeenCalledWith("r1", "repo-bot", "f1", "standard");
  });

  it("shows that an edited bot needs approval again", async () => {
    stored = [repoBot(makeBot("repo-bot"), { approval: "outdated" })];
    await mount();
    expect(rowOf("repository:repo-bot").textContent).toContain("Changed, needs approval again");
    await click(mustField("details"));
    expect(text()).toContain("This bot changed after you approved it");
  });

  it("shows the new content and forgets the choices when the bot changed while open", async () => {
    await mount();
    await click(mustField("details", rowOf("repository:repo-bot")));
    await click(radio("full"));
    await click(mustField("access.confirm"));
    mocks.approveRepositoryBot.mockRejectedValueOnce({ code: "bot_changed", message: "raw" });
    const edited = makeBot("repo-bot", {
      permission: "full",
      instructions: { inline: "New text.", skill: null, command: null, builtin: null, append: null },
    });
    stored = [repoBot(edited, { fingerprint: "f2" })];
    await click(mustField("approve"));
    await flush();
    expect(mustField("details.instructions").textContent).toContain("New text.");
    expect(text()).toContain("nothing was approved");
    expect(radio("review").checked).toBe(true);
    await click(mustField("approve"));
    await flush();
    expect(mocks.approveRepositoryBot).toHaveBeenLastCalledWith("r1", "repo-bot", "f2", "review");
  });

  it("says so in the dialog when the new content cannot be read, and claims nothing new", async () => {
    await mount();
    await click(mustField("details", rowOf("repository:repo-bot")));
    mocks.approveRepositoryBot.mockRejectedValue({ code: "bot_changed", message: "raw" });
    mocks.listBots.mockRejectedValueOnce({ code: "x", message: "disk gone" });
    await click(mustField("approve"));
    await flush();
    const dialog = document.querySelector<HTMLElement>('[data-testid="bot-details"]')!;
    expect(dialog.querySelector('[role="alert"]')?.textContent).toContain("disk gone");
    expect(dialog.textContent).not.toContain("This is the new version");

    await click(mustField("approve"));
    await flush();
    expect(dialog.textContent).toContain("This is the new version");
    expect(dialog.textContent).not.toContain("disk gone");
  });

  it("withdraws an approval", async () => {
    stored = [repoBot(makeBot("repo-bot"), { approval: "approved", access: "review" })];
    await mount();
    await click(mustField("revoke"));
    await flush();
    expect(mocks.revokeRepositoryBotApproval).toHaveBeenCalledWith("r1", "repo-bot");
  });

  it("offers no approval for a bot another one stands in for", async () => {
    stored = [repoBot(makeBot("reviewer"), { shadowed_by: "builtin" })];
    await mount();
    expect(rowOf("repository:reviewer").textContent).toContain("a built-in bot has the same handle");
    await click(mustField("details"));
    expect(field("approve")).toBeNull();
  });
});
