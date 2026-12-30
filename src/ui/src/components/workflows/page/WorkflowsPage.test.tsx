// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { ListedWorkflow, WorkflowDefinition, WorkflowList } from "../../../types/workflowDefinitions";
import type { BotList } from "../../../types/bots";
import { starterWorkflow } from "../../settings/workflows/workflowModel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  listWorkflowDefinitions: vi.fn<(repositoryId: string | null) => Promise<WorkflowList>>(),
  validateWorkflowDefinition: vi.fn(async () => []),
  createWorkflowDefinition: vi.fn(async (def: unknown) => def),
  updateWorkflowDefinition: vi.fn(async (_id: string, def: unknown) => def),
  deleteWorkflowDefinition: vi.fn(async (_id: string) => undefined),
  listBots: vi.fn<() => Promise<BotList>>(),
  listFactories: vi.fn(async () => []),
  listFactoryRecipeTemplates: vi.fn(async () => []),
  exportClaudetteBundle: vi.fn(async () => '{"schema":"claudette.bundle","version":1}'),
  previewClaudetteBundleImport: vi.fn(),
  applyClaudetteBundleImport: vi.fn(),
}));

vi.mock("../../../services/tauri", () => mocks);
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn(async () => undefined) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn(async () => null), open: vi.fn(async () => null) }));

import { WorkflowsPage } from "./WorkflowsPage";

function definition(id: string, bot = "reviewer"): WorkflowDefinition {
  const def = starterWorkflow([]);
  def.id = id;
  const review = def.steps.review;
  if (review.type === "agents") review.use = [bot];
  return def;
}

const listed = (over: Partial<ListedWorkflow> & { id: string }): ListedWorkflow => ({
  source: "app",
  definition: definition(over.id),
  raw_json: null,
  issues: [],
  shadowed_by: null,
  origin_path: null,
  ...over,
});

describe("WorkflowsPage", () => {
  let host: HTMLDivElement;
  let root: Root;

  const $ = <T extends HTMLElement = HTMLElement>(selector: string) => host.querySelector<T>(selector);
  const flush = () =>
    act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
  const click = async (selector: string) => {
    const target = $(selector);
    expect(target, selector).toBeTruthy();
    await act(async () => target!.click());
    await flush();
  };
  const render = async () => {
    await act(async () => root.render(<WorkflowsPage />));
    await flush();
  };
  const open = (row: string) => click(`[data-workflow="${row}"] [data-open]`);

  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    useAppStore.setState({
      repositories: [],
      workspaces: [],
      selectedWorkspaceId: null,
      selectedRepositoryId: null,
      claudetteChatDrawerOpen: false,
      settingsOpen: false,
      workflowsOpen: true,
      workflowsSelected: null,
      workflowsRepositoryId: null,
      newBotRequest: null,
    });
    mocks.listBots.mockResolvedValue({ bots: [], repository_problem: null });
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        listed({ id: "mine" }),
        listed({
          id: "torn",
          definition: null,
          raw_json: "{",
          issues: [{ code: "malformed", message: "EOF at line 1" }],
        }),
        listed({ id: "quick-review", source: "builtin" }),
        listed({ id: "Mine", source: "repository", shadowed_by: "app", origin_path: ".claudette/workflows/Mine.json" }),
      ],
      repository_problem: null,
      repository_lua_workflow: null,
    });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
  });

  it("groups the workflows and says why one cannot be read", async () => {
    useAppStore.setState({ repositories: [{ id: "r1", name: "repo", path: "/r" }] as never });
    await render();
    expect([...host.querySelectorAll("h2")].map((h) => h.textContent)).toEqual([
      "Yours",
      "From this repository",
      "Built in",
    ]);
    const torn = $('[data-workflow="app:torn"]')!;
    expect(torn.textContent).toContain("This workflow cannot be used as it is.");
    expect(torn.textContent).toContain("EOF at line 1");
    expect($('[data-workflow="repository:Mine"]')!.textContent).toContain("Overridden by one of yours");
    expect($('[data-workflow="app:mine"]')!.textContent).toContain("Needs a bot named @reviewer");
    expect(mocks.listWorkflowDefinitions).toHaveBeenCalledWith("r1");
    // Nothing here runs a workflow yet.
    expect([...host.querySelectorAll("button")].some((b) => /^run\b/i.test(b.textContent ?? ""))).toBe(false);
  });

  it("opens the editor for a new workflow and the chat drawer", async () => {
    await render();
    await click('[data-field="workflows.chat"]');
    expect(useAppStore.getState().claudetteChatDrawerOpen).toBe(true);
    await click('[data-field="new"]');
    expect($('[data-testid="workflow-editor"]')).toBeTruthy();
    expect(useAppStore.getState().workflowsEditing).toBe(true);
  });

  it("opens the Export and Import dialogs", async () => {
    await render();
    await click('[data-field="workflows.export"]');
    expect(document.body.querySelector('[data-testid="bundle-export-modal"]')).toBeTruthy();
    await click('[data-field="workflows.import"]');
    expect(document.body.querySelector('[data-testid="bundle-import-modal"]')).toBeTruthy();
  });

  it("explains the step that is selected, one at a time", async () => {
    await render();
    await open("app:mine");
    const panel = () => $('[data-testid="step-panel"]')!.textContent;
    expect(panel()).toContain("Retry once, then: Asks you");
    await click('button[data-step="done"]');
    expect(panel()).toContain("The work is done.");
    expect(host.querySelectorAll('[aria-pressed="true"][data-step]')).toHaveLength(1);
  });

  it("offers only what a row allows", async () => {
    await render();
    await open("builtin:quick-review");
    expect($('[data-field="edit"]')).toBeNull();
    expect($('[data-field="delete"]')).toBeNull();
    expect($('[data-field="duplicate"]')).toBeTruthy();
    await click('[data-field="back"]');
    await open("app:torn");
    // Unreadable: it can still be read as text and deleted.
    expect($("pre")?.textContent).toBe("{");
    expect($('[data-field="duplicate"]')).toBeNull();
    expect($('[data-field="delete"]')).toBeTruthy();
  });

  it("moves a chosen step out from under the panel", async () => {
    const scrolled = vi.spyOn(HTMLElement.prototype, "scrollIntoView").mockImplementation(() => {});
    await render();
    await open("app:mine");
    const step = [...document.querySelectorAll<HTMLElement>("[data-step]")].at(-1)!;
    expect(scrolled).not.toHaveBeenCalled();
    await act(async () => step.click());
    expect(scrolled.mock.contexts[0]).toBe(step);
    scrolled.mockRestore();
  });

  it("deletes only after a confirmation, then returns to the list", async () => {
    await render();
    await open("app:mine");
    await click('[data-field="delete"]');
    expect(mocks.deleteWorkflowDefinition).not.toHaveBeenCalled();
    await click('[data-field="delete-confirm"]');
    expect(mocks.deleteWorkflowDefinition).toHaveBeenCalledWith("mine");
    expect($("h1")?.textContent).toBe("Workflows");
    expect(document.activeElement).toBe($('[data-field="new"]'));
  });

  it("asks Bots settings for the missing bot", async () => {
    await render();
    await open("app:mine");
    await click('[data-field="bot.create"]');
    const state = useAppStore.getState();
    expect(state.newBotRequest).toBe("reviewer");
    expect([state.settingsOpen, state.settingsSection, state.workflowsOpen]).toEqual([true, "bots", false]);
  });

  it("puts another bot into a copy of a built-in, keeping the built-in", async () => {
    mocks.listBots.mockResolvedValue({
      bots: [
        {
          source: "app",
          handle: "other",
          bot: null,
          issues: [],
          shadowed_by: null,
          unavailable: null,
          approval: "not_needed",
          access: "review",
          fingerprint: null,
        },
      ],
      repository_problem: null,
    });
    await render();
    await open("builtin:quick-review");
    const pick = $<HTMLSelectElement>('[data-field="bot.pick"]')!;
    await act(async () => {
      pick.value = "other";
      pick.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await new Promise((r) => setTimeout(r, 250));
    await click('[data-field="workflow.save"]');
    const saved = mocks.createWorkflowDefinition.mock.calls[0][0] as WorkflowDefinition;
    expect(saved.id).toBe("quick-review-copy");
    expect(saved.title).toBeUndefined();
    expect(saved.steps.review).toMatchObject({ use: ["other"] });
  });
});
