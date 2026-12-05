// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PinnedPrompt } from "../../../services/tauri";

const appStore = vi.hoisted(() => ({
  globalPinnedPrompts: [] as PinnedPrompt[],
  repoPinnedPrompts: {} as Record<string, PinnedPrompt[]>,
  setGlobalPinnedPrompts: vi.fn((prompts: PinnedPrompt[]) => {
    appStore.globalPinnedPrompts = prompts;
  }),
  setRepoPinnedPrompts: vi.fn(),
  upsertPinnedPrompt: vi.fn(),
  removePromptById: vi.fn(),
  removePinnedPromptById: vi.fn(),
  repositories: [] as { id: string; name: string }[],
  loadGlobalPinnedPrompts: vi.fn(() => Promise.resolve()),
  loadRepoPinnedPrompts: vi.fn(() => Promise.resolve()),
  pushSettingsOverlay: vi.fn(),
  popSettingsOverlay: vi.fn(),
  // Read by `useModelRegistry`, which the launch-options model picker
  // mounts. Empty backends means the picker shows only the curated
  // Claude Code models — enough for these tests, which assert on the
  // prompt CRUD flow rather than on registry contents.
  alternativeBackendsEnabled: false,
  codexEnabled: false,
  agentBackends: [],
}));

const serviceMocks = vi.hoisted(() => ({
  createPinnedPrompt: vi.fn(),
  deletePinnedPrompt: vi.fn(() => Promise.resolve()),
  listSlashCommands: vi.fn(() => Promise.resolve([])),
  reorderPinnedPrompts: vi.fn(() => Promise.resolve()),
  updatePinnedPrompt: vi.fn(),
}));

vi.mock("../../../stores/useAppStore", () => ({
  useAppStore: <T,>(selector: (state: typeof appStore) => T): T =>
    selector(appStore),
}));

vi.mock("../../../services/tauri", () => ({
  createPinnedPrompt: serviceMocks.createPinnedPrompt,
  deletePinnedPrompt: serviceMocks.deletePinnedPrompt,
  listSlashCommands: serviceMocks.listSlashCommands,
  reorderPinnedPrompts: serviceMocks.reorderPinnedPrompts,
  updatePinnedPrompt: serviceMocks.updatePinnedPrompt,
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string>) =>
      values?.name ? `${key}:${values.name}` : key,
  }),
}));

import { PinnedPromptsManager } from "./PinnedPromptsManager";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

function prompt(overrides: Partial<PinnedPrompt> = {}): PinnedPrompt {
  return {
    id: 1,
    repo_id: null,
    display_name: "Ship it",
    prompt: "Run the thing",
    auto_send: false,
    plan_mode: null,
    fast_mode: null,
    thinking_enabled: null,
    chrome_enabled: null,
    new_session: false,
    model: null,
    model_provider: null,
    sort_order: 0,
    created_at: "2026-05-14T00:00:00Z",
    ...overrides,
  };
}

async function renderManager(
  props: { scope?: Parameters<typeof PinnedPromptsManager>[0]["scope"]; includeGlobals?: boolean } = {},
): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<PinnedPromptsManager scope={props.scope ?? { kind: "global" }} includeGlobals={props.includeGlobals} />);
  });
  return container;
}


const MODEL_SELECT = 'select[aria-label="pinned_prompts_launch_model"]';

function click(el: Element | null | undefined) {
  if (!el) throw new Error("Expected an element to click");
  return act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
}

function buttonByText(container: HTMLElement, text: string): HTMLButtonElement | undefined {
  return Array.from(container.querySelectorAll("button")).find((b) => b.textContent === text);
}

function setValue(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value);
  return act(async () => {
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function blur(el: Element) {
  return act(async () => {
    el.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  });
}

describe("PinnedPromptsManager", () => {
  beforeEach(() => {
    appStore.globalPinnedPrompts = [prompt()];
    appStore.repoPinnedPrompts = {};
    appStore.setGlobalPinnedPrompts.mockClear();
    appStore.setRepoPinnedPrompts.mockClear();
    appStore.upsertPinnedPrompt.mockClear();
    appStore.removePromptById.mockClear();
    appStore.removePinnedPromptById.mockClear();
    appStore.loadGlobalPinnedPrompts.mockClear();
    appStore.loadRepoPinnedPrompts.mockClear();
    appStore.pushSettingsOverlay.mockClear();
    appStore.popSettingsOverlay.mockClear();
    serviceMocks.createPinnedPrompt.mockClear();
    serviceMocks.deletePinnedPrompt.mockClear();
    serviceMocks.listSlashCommands.mockClear();
    serviceMocks.reorderPinnedPrompts.mockClear();
    serviceMocks.updatePinnedPrompt.mockClear();
    document.body.innerHTML = "";
  });

  afterEach(async () => {
    for (const root of mountedRoots.splice(0).reverse()) {
      await act(async () => {
        root.unmount();
      });
    }
    for (const container of mountedContainers.splice(0)) {
      container.remove();
    }
  });

  it("Escape backs out of delete confirmation to the editor", async () => {
    const container = await renderManager();
    await click(container.querySelector('button[aria-label="pinned_prompts_edit_action:Ship it"]'));
    await click(buttonByText(container, "pinned_prompts_delete_prompt"));

    const keepButton = buttonByText(container, "pinned_prompts_keep");
    expect(keepButton).toBeTruthy();

    await act(async () => {
      keepButton?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });

    expect(container.textContent).not.toContain("pinned_prompts_keep");
    expect(container.textContent).not.toContain("pinned_prompts_confirm_delete_title");
    expect(container.textContent).toContain("pinned_prompts_delete_prompt");
    expect(serviceMocks.deletePinnedPrompt).not.toHaveBeenCalled();
  });

  it("deletes only after the confirmation is accepted", async () => {
    const container = await renderManager();
    await click(buttonByText(container, "pinned_prompts_delete_prompt"));
    expect(serviceMocks.deletePinnedPrompt).not.toHaveBeenCalled();
    // The confirm panel's destructive button carries the same label.
    await click(buttonByText(container, "pinned_prompts_delete_prompt"));
    expect(serviceMocks.deletePinnedPrompt).toHaveBeenCalledWith(1);
  });

  it("shows the toolbar overrides in the editor", async () => {
    const container = await renderManager();
    await click(container.querySelector('button[aria-label="pinned_prompts_edit_action:Ship it"]'));

    for (const key of [
      "pinned_prompts_override_plan_mode",
      "pinned_prompts_override_fast_mode",
      "pinned_prompts_override_thinking",
      "pinned_prompts_override_chrome",
    ]) {
      expect(container.querySelector(`[role="radiogroup"][aria-label="${key}"]`)).not.toBeNull();
    }
  });

  it("summarises behaviour, chat and model on the list row", async () => {
    appStore.globalPinnedPrompts = [prompt({ new_session: true, model: "opus", model_provider: "anthropic" })];
    const container = await renderManager();
    const row = container.querySelector('button[aria-label="pinned_prompts_edit_action:Ship it"]');

    expect(row?.textContent).toContain("pinned_prompts_summary_inserts");
    expect(row?.textContent).toContain("pinned_prompts_summary_new_chat");
    expect(row?.textContent).toContain("opus");
    expect(row?.textContent).toContain("pinned_prompts_slot_pill");
  });

  it("round-trips launch options through the editor", async () => {
    appStore.globalPinnedPrompts = [prompt({ new_session: true, model: "sonnet", model_provider: "anthropic" })];
    serviceMocks.updatePinnedPrompt.mockImplementation((..._args: unknown[]) =>
      Promise.resolve(appStore.globalPinnedPrompts[0]),
    );
    const container = await renderManager();

    // The picker reflects the stored model...
    const select = container.querySelector<HTMLSelectElement>(MODEL_SELECT);
    if (!select) throw new Error("Expected a model picker");
    expect(select.value).toBe("sonnet");

    // ...and moving "Runs in" back to this chat saves at once while carrying
    // the model through untouched, rather than resetting it to "inherit".
    await click(buttonByText(container, "pinned_prompts_runs_this_chat"));

    expect(serviceMocks.updatePinnedPrompt).toHaveBeenCalledWith(
      1,
      "Ship it",
      expect.any(String),
      expect.any(Boolean),
      expect.anything(),
      { new_session: false, model: "sonnet", model_provider: "anthropic" },
    );
  });

  it("keeps a model whose backend is no longer exposed, flagged as unavailable", async () => {
    // `qwen3-coder` only exists behind an Ollama backend, and the store stub
    // has none, so the registry can't resolve it. The pin must not lose the
    // user's choice just because the backend is off right now.
    appStore.globalPinnedPrompts = [prompt({ model: "qwen3-coder", model_provider: "ollama" })];
    const container = await renderManager();

    expect(container.querySelector<HTMLSelectElement>(MODEL_SELECT)?.value).toBe("ollama/qwen3-coder");
    expect(container.textContent).toContain("pinned_prompts_launch_model_unavailable_hint");
  });

  it("decodes the stale option back to itself rather than to inherit", async () => {
    // The stale option's value isn't in the registry, so decoding used to
    // fall through to "inherit" and drop the pin's model. Re-selecting the
    // already-selected option doesn't fire `change` in a real browser, so
    // this guards the decode path rather than a reachable click.
    appStore.globalPinnedPrompts = [prompt({ model: "qwen3-coder", model_provider: "ollama" })];
    serviceMocks.updatePinnedPrompt.mockImplementation(() => Promise.resolve(appStore.globalPinnedPrompts[0]));
    const container = await renderManager();

    const select = container.querySelector<HTMLSelectElement>(MODEL_SELECT);
    if (!select) throw new Error("Expected a model picker");
    await act(async () => {
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });

    expect(container.querySelector<HTMLSelectElement>(MODEL_SELECT)?.value).toBe("ollama/qwen3-coder");
    expect(container.textContent).toContain("pinned_prompts_launch_model_unavailable_hint");
  });

  it("treats moving off a stale model as a deliberate change", async () => {
    // The counterpart to the guard above: picking a live model really does
    // replace the stale one, and the phantom option disappears with it.
    appStore.globalPinnedPrompts = [prompt({ model: "qwen3-coder", model_provider: "ollama" })];
    serviceMocks.updatePinnedPrompt.mockImplementation(() => Promise.resolve(appStore.globalPinnedPrompts[0]));
    const container = await renderManager();

    const select = container.querySelector<HTMLSelectElement>(MODEL_SELECT);
    if (!select) throw new Error("Expected a model picker");
    await act(async () => {
      select.value = "opus";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });

    expect(container.querySelector<HTMLSelectElement>(MODEL_SELECT)?.value).toBe("opus");
    expect(container.textContent).not.toContain("pinned_prompts_launch_model_unavailable_hint");
    expect(serviceMocks.updatePinnedPrompt).toHaveBeenCalledWith(
      1,
      "Ship it",
      expect.any(String),
      expect.any(Boolean),
      expect.anything(),
      { new_session: false, model: "opus", model_provider: "anthropic" },
    );
  });

  it("Escape drops unsaved text without saving or deleting the prompt", async () => {
    const container = await renderManager();
    const textarea = container.querySelector("textarea");
    if (!textarea) throw new Error("Expected the prompt body");
    expect(textarea.value).toBe("Run the thing");

    await setValue(textarea, "Something else");
    expect(container.querySelector("textarea")?.value).toBe("Something else");

    await act(async () => {
      textarea.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });

    expect(container.querySelector("textarea")?.value).toBe("Run the thing");
    expect(serviceMocks.deletePinnedPrompt).not.toHaveBeenCalled();
    expect(serviceMocks.updatePinnedPrompt).not.toHaveBeenCalled();
  });

  it("saves a changed name on blur and never saves an empty one", async () => {
    serviceMocks.updatePinnedPrompt.mockImplementation(() => Promise.resolve(appStore.globalPinnedPrompts[0]));
    const container = await renderManager();
    const name = container.querySelector<HTMLInputElement>('input[aria-label="pinned_prompts_display_name_label"]');
    if (!name) throw new Error("Expected the name field");

    await setValue(name, "   ");
    await blur(name);
    expect(serviceMocks.updatePinnedPrompt).not.toHaveBeenCalled();
    expect(container.textContent).toContain("pinned_prompts_error_name_required");

    await setValue(name, "Ship it now");
    await blur(name);
    expect(serviceMocks.updatePinnedPrompt).toHaveBeenCalledWith(
      1,
      "Ship it now",
      "Run the thing",
      false,
      expect.anything(),
      expect.anything(),
    );
  });

  it("creates a new prompt once it has a name and a body", async () => {
    serviceMocks.createPinnedPrompt.mockImplementation(() => Promise.resolve(prompt({ id: 2, display_name: "Review" })));
    const container = await renderManager();
    await click(buttonByText(container, "pinned_prompts_new"));

    const name = container.querySelector<HTMLInputElement>('input[aria-label="pinned_prompts_display_name_label"]');
    const body = container.querySelector("textarea");
    if (!name || !body) throw new Error("Expected the draft editor");
    expect(name.value).toBe("");
    await setValue(name, "Review");
    await blur(name);
    expect(serviceMocks.createPinnedPrompt).not.toHaveBeenCalled();

    await setValue(body, "/review");
    await blur(body);
    expect(serviceMocks.createPinnedPrompt).toHaveBeenCalledWith(
      null,
      "Review",
      "/review",
      false,
      expect.anything(),
      { new_session: false, model: null, model_provider: null },
    );
    expect(appStore.upsertPinnedPrompt).toHaveBeenCalled();
  });

  it("duplicates a prompt under a name that does not collide", async () => {
    serviceMocks.createPinnedPrompt.mockImplementation(() => Promise.resolve(prompt({ id: 2 })));
    const container = await renderManager();
    await click(buttonByText(container, "pinned_prompts_duplicate"));

    expect(serviceMocks.createPinnedPrompt).toHaveBeenCalledWith(
      null,
      "pinned_prompts_copy_suffix:Ship it",
      "Run the thing",
      false,
      expect.anything(),
      expect.anything(),
    );
  });

  it("reorders within the scope from the move buttons", async () => {
    appStore.globalPinnedPrompts = [prompt({ id: 1 }), prompt({ id: 2, display_name: "Review" })];
    const container = await renderManager();

    const down = container.querySelector<HTMLButtonElement>('button[aria-label="pinned_prompts_move_down"]');
    await click(down);

    expect(serviceMocks.reorderPinnedPrompts).toHaveBeenCalledWith(null, [2, 1]);
  });

  it("applies a click made while the first create is still in flight, without remounting", async () => {
    let resolveCreate: (p: PinnedPrompt) => void = () => undefined;
    serviceMocks.createPinnedPrompt.mockImplementation(
      () => new Promise<PinnedPrompt>((resolve) => {
        resolveCreate = resolve;
      }),
    );
    serviceMocks.updatePinnedPrompt.mockImplementation(() =>
      Promise.resolve(prompt({ id: 2, display_name: "Review", prompt: "/review", auto_send: true })),
    );
    const container = await renderManager();
    await click(buttonByText(container, "pinned_prompts_new"));

    const name = container.querySelector<HTMLInputElement>('input[aria-label="pinned_prompts_display_name_label"]');
    const body = container.querySelector("textarea");
    if (!name || !body) throw new Error("Expected the draft editor");
    await setValue(name, "Review");
    await blur(name);
    await setValue(body, "/review");
    await blur(body);
    expect(serviceMocks.createPinnedPrompt).toHaveBeenCalledTimes(1);

    // The create has not resolved yet; the user picks "Send right away".
    await click(buttonByText(container, "pinned_prompts_when_send"));
    expect(serviceMocks.createPinnedPrompt).toHaveBeenCalledTimes(1);
    expect(serviceMocks.updatePinnedPrompt).not.toHaveBeenCalled();

    await act(async () => {
      resolveCreate(prompt({ id: 2, display_name: "Review", prompt: "/review" }));
    });

    // Created as typed, then updated with the click: one create, one update.
    expect(serviceMocks.createPinnedPrompt).toHaveBeenCalledTimes(1);
    expect(serviceMocks.createPinnedPrompt).toHaveBeenCalledWith(
      null, "Review", "/review", false, expect.anything(), expect.anything(),
    );
    expect(serviceMocks.updatePinnedPrompt).toHaveBeenCalledTimes(1);
    expect(serviceMocks.updatePinnedPrompt).toHaveBeenCalledWith(
      2, "Review", "/review", true, expect.anything(), expect.anything(),
    );
    // Same editor, same field: nothing was remounted.
    expect(container.querySelector("textarea")).toBe(body);
    expect(container.querySelector('input[aria-label="pinned_prompts_display_name_label"]')).toBe(name);
  });

  it("surfaces a failed create instead of swallowing it", async () => {
    serviceMocks.createPinnedPrompt.mockImplementation(() => Promise.reject(new Error("UNIQUE constraint failed")));
    const container = await renderManager();
    await click(buttonByText(container, "pinned_prompts_new"));
    const name = container.querySelector<HTMLInputElement>('input[aria-label="pinned_prompts_display_name_label"]');
    const body = container.querySelector("textarea");
    if (!name || !body) throw new Error("Expected the draft editor");
    await setValue(name, "Review");
    await setValue(body, "/review");
    await blur(body);

    expect(container.querySelector('[role="alert"]')?.textContent).toContain("UNIQUE constraint failed");
  });

  it("moves past visible prompts only, not a global hidden by a repository prompt", async () => {
    appStore.repoPinnedPrompts = { r: [prompt({ id: 10, repo_id: "r", display_name: "Run tests" })] };
    appStore.globalPinnedPrompts = [
      prompt({ id: 1, display_name: "Review" }),
      prompt({ id: 2, display_name: "Run tests" }),
    ];
    const container = await renderManager({ scope: { kind: "repo", repoId: "r" }, includeGlobals: true });

    // "Review" is the last visible global; the hidden "Run tests" does not count.
    const rows = Array.from(container.querySelectorAll("[draggable]"));
    const reviewRow = rows.find((r) => r.textContent?.includes("Review"));
    const down = reviewRow?.querySelector<HTMLButtonElement>('button[aria-label="pinned_prompts_move_down"]');
    expect(down?.disabled).toBe(true);
    await click(down);
    expect(serviceMocks.reorderPinnedPrompts).not.toHaveBeenCalled();
  });
});
