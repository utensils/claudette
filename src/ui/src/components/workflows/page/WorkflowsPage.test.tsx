// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { ListedWorkflow, WorkflowDefinition, WorkflowList } from "../../../types/workflowDefinitions";
import type { BotList } from "../../../types/bots";
import { starterWorkflow } from "../edit/create";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  listWorkflowDefinitions: vi.fn<(repositoryId: string | null) => Promise<WorkflowList>>(),
  validateWorkflowDefinition: vi.fn(async () => []),
  createWorkflowDefinition: vi.fn(async (def: unknown, _from: unknown) => def),
  updateWorkflowDefinition: vi.fn(async (_id: string, def: unknown, _over: unknown) => def),
  getWorkflowDefinition: vi.fn(),
  revokeWorkflowCommandsApproval: vi.fn(async () => undefined),
  deleteWorkflowDefinition: vi.fn(async (_id: string, _revision: string | null) => undefined),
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

import { newEditing } from "./workflowActions";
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

/** A built-in bot as `list_bots` reports it. */
const builtinBot = (handle: string, access: "review" | "standard"): BotList["bots"][number] => ({
  source: "builtin",
  handle,
  bot: null,
  issues: [],
  shadowed_by: null,
  unavailable: null,
  approval: "not_needed",
  access,
  fingerprint: null,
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

  it("opens the start form from a row and from the workflow, for a new workspace", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [listed({ id: "mine", shown_revision: "r1" })],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    useAppStore.setState({
      repositories: [{ id: "r1", name: "repo", path: "/r" }] as never,
      workflowStart: null,
      activeModal: null,
    });
    await render();
    const asked = {
      workflow: { source: "app", id: "mine" },
      repositoryId: "r1",
      where: "new",
    };
    for (const button of ['[data-run="app:mine"]', '[data-field="run"]']) {
      if (button === '[data-field="run"]') await open("app:mine");
      await click(button);
      expect(useAppStore.getState().activeModal).toBe("startWorkflow");
      expect(useAppStore.getState().workflowStart).toMatchObject(asked);
      await act(async () => {
        useAppStore.getState().discardWorkflowStart();
        useAppStore.getState().closeModal();
      });
    }
  });

  it("withdraws an approval only after asking", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [listed({ id: "mine", command_approval: "approved" })],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    await render();
    await open("app:mine");
    expect($('[data-testid="command-approval"]')!.textContent).toContain("Its commands are approved.");
    await click('[data-field="withdraw"]');
    expect($('[data-testid="command-approval"]')!.textContent).toContain("Runs already going continue.");
    expect(mocks.revokeWorkflowCommandsApproval).not.toHaveBeenCalled();
    await click('[data-field="withdraw-confirm"]');
    expect(mocks.revokeWorkflowCommandsApproval).toHaveBeenCalledExactlyOnceWith("app", "mine", null);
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
    expect(torn.textContent).toContain("Technical detail: EOF at line 1");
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

  const widths = (width: number) => vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(width);

  it("puts the panel beside the map where both fit, else docked below it", async () => {
    const spy = widths(1200);
    const scrolled = vi.spyOn(HTMLElement.prototype, "scrollIntoView").mockImplementation(() => {});
    await render();
    await open("app:mine");
    expect($('[data-testid="step-dock"]')).toBeNull();
    expect(scrolled).not.toHaveBeenCalled();
    spy.mockReturnValue(500);
    await click('button[data-step="done"]');
    expect(scrolled.mock.contexts.at(-1)).toBe($('button[data-step="done"]'));
    scrolled.mockRestore();
    const dock = $('[data-testid="step-dock"]')!;
    expect(dock.querySelector('[data-testid="step-panel"]')).toBeTruthy();
    // The dock is outside the area the map scrolls in, so it cannot cover it.
    expect(dock.previousElementSibling?.querySelector('button[data-step="done"]')).toBeTruthy();
    expect(dock.previousElementSibling?.contains(dock)).toBe(false);
    spy.mockRestore();
  });

  it("marks a step whose bot is missing on the map", async () => {
    await render();
    await open("app:mine");
    expect($('button[data-step="review"]')!.textContent).toContain("Needs a bot named @reviewer");
  });

  it("says why the bots are unreadable and offers to create none", async () => {
    mocks.listBots.mockResolvedValue({ bots: [], repository_problem: "bad bot file" });
    await render();
    expect($('[role="alert"]')!.textContent).toContain("bad bot file");
    expect(host.textContent).not.toContain("Needs a bot named");
    await open("app:mine");
    expect($('[data-field="bot.create"]')).toBeNull();
    expect($('[data-testid="step-panel"]')!.textContent).toContain("Could not check whether this bot exists.");
  });

  it("says so when the open workflow is gone, and keeps focus on the page", async () => {
    await render();
    await open("app:mine");
    await act(async () => useAppStore.getState().selectWorkflow("app:renamed:"));
    await flush();
    expect($('[role="status"]')!.textContent).toContain("no longer here");
    expect(useAppStore.getState().workflowsSelected).toBeNull();
    expect(document.activeElement).toBe($('[data-field="new"]'));
  });

  it("ignores a repository's list that arrives after another was picked", async () => {
    const answer = (title: string): WorkflowList => ({
      workflows: [listed({ id: "w", definition: { ...definition("w"), title } })],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    let late: (value: WorkflowList) => void = () => {};
    mocks.listWorkflowDefinitions.mockImplementation((repositoryId) =>
      repositoryId === "r1"
        ? new Promise<WorkflowList>((resolve) => {
            late = resolve;
          })
        : Promise.resolve(answer("Second")),
    );
    useAppStore.setState({
      repositories: [
        { id: "r1", name: "one", path: "/1" },
        { id: "r2", name: "two", path: "/2" },
      ] as never,
    });
    await render();
    await act(async () => useAppStore.getState().setWorkflowsRepositoryId("r2"));
    await flush();
    await act(async () => late(answer("First")));
    await flush();
    expect(host.textContent).toContain("Second");
    expect(host.textContent).not.toContain("First");
  });

  it("shows hidden characters in what a file says", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        listed({
          id: "sly",
          definition: {
            ...definition("sly"),
            title: "Tidy\u202e",
            start: "run",
            steps: {
              run: {
                type: "command",
                stage: "in_flight",
                run: ["echo", "a\u200bb"],
                needs_approval: false,
                on: { passed: "done", failed: "done" },
              },
              done: { type: "end", stage: "done" },
            },
          } as WorkflowDefinition,
          origin_path: ".claudette/workflows/sly\u202e.json",
        }),
      ],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    await render();
    await open("app:sly");
    const page = $('[data-testid="workflows-page"]')!.textContent!;
    expect(page).not.toMatch(/[\u200b\u202e]/);
    // Each argument is quoted, as in the import preview.
    expect(page).toContain('"echo" "a\u27e8U+200B\u27e9b"');
    expect(page).toContain("Tidy\u27e8U+202E\u27e9");
  });

  it("deletes only after a confirmation, then returns to the list", async () => {
    await render();
    await open("app:mine");
    await click('[data-field="delete"]');
    expect(mocks.deleteWorkflowDefinition).not.toHaveBeenCalled();
    await click('[data-field="delete-confirm"]');
    expect(mocks.deleteWorkflowDefinition).toHaveBeenCalledWith("mine", null);
    expect($("h1")?.textContent).toBe("Workflows");
    expect(document.activeElement).toBe($('[data-field="new"]'));
  });

  const stored = (step: string, revision: string): WorkflowList => ({
    workflows: [listed({ id: "mine", definition: { ...definition("mine"), title: step }, revision })],
    repository_problem: null,
    repository_lua_workflow: null,
  });
  const changed = { code: "workflow_changed", message: "x" };

  it("deletes only the version that was read, and shows the newer one instead", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValueOnce(stored("Old", "r1"));
    mocks.listWorkflowDefinitions.mockResolvedValue(stored("New", "r2"));
    mocks.deleteWorkflowDefinition.mockRejectedValueOnce(changed);
    await render();
    await open("app:mine");
    await click('[data-field="delete"]');
    await click('[data-field="delete-confirm"]');
    expect(mocks.deleteWorkflowDefinition).toHaveBeenLastCalledWith("mine", "r1");
    expect(host.textContent).toContain("Old was not deleted");
    expect($("h1")?.textContent).toBe("New");
    // Deleting the newer version is a new choice.
    expect($('[data-field="delete-confirm"]')).toBeNull();
    await click('[data-field="delete"]');
    await click('[data-field="delete-confirm"]');
    expect(mocks.deleteWorkflowDefinition).toHaveBeenLastCalledWith("mine", "r2");
  });

  it("saves over the version that was read, and keeps the edit when it has changed", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue(stored("Old", "r1"));
    mocks.updateWorkflowDefinition.mockRejectedValueOnce(changed);
    await render();
    await open("app:mine");
    await click('[data-field="edit"]');
    await new Promise((r) => setTimeout(r, 250));
    await click('[data-field="workflow.save"]');
    expect(mocks.updateWorkflowDefinition.mock.calls[0][2]).toEqual({ baseRevision: "r1" });
    expect($('[data-testid="workflow-editor"]')).toBeTruthy();
    await click('[data-field="workflow.settings"]');
    expect($<HTMLInputElement>('[data-field="workflow.title"]')!.value).toBe("Old");
    expect(host.textContent).toContain("Overwrite with mine");
  });

  it("swaps a bot over the version that was read", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue(stored("Old", "r1"));
    mocks.listBots.mockResolvedValue({ bots: [builtinBot("planner", "review")], repository_problem: null });
    await render();
    await open("app:mine");
    const pick = $<HTMLSelectElement>('[data-field="bot.pick"]')!;
    await act(async () => {
      pick.value = "planner";
      pick.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await new Promise((r) => setTimeout(r, 250));
    // The swap is not saved yet, so leaving asks.
    await click('[data-field="workflow.cancel"]');
    const keep = document.body.querySelector<HTMLElement>('[data-field="leave.keep"]');
    expect(keep).toBeTruthy();
    await act(async () => keep!.click());
    await click('[data-field="workflow.save"]');
    expect(mocks.updateWorkflowDefinition.mock.calls[0][2]).toEqual({ baseRevision: "r1" });
  });

  it("shows the version stored now after a conflict is left by loading it and cancelling", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValueOnce(stored("Old", "r1"));
    mocks.listWorkflowDefinitions.mockResolvedValue(stored("New", "r2"));
    mocks.getWorkflowDefinition.mockResolvedValue(stored("New", "r2").workflows[0]);
    mocks.updateWorkflowDefinition.mockRejectedValueOnce(changed);
    await render();
    await open("app:mine");
    await click('[data-field="edit"]');
    await new Promise((r) => setTimeout(r, 250));
    await click('[data-field="workflow.save"]');
    await click('[data-field="workflow.reload"]');
    await click('[data-field="workflow.cancel"]');
    expect($("h1")?.textContent).toBe("New");
  });

  it("numbers a second copy, so that no two rows read alike", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        listed({ id: "quick-review", source: "builtin" }),
        listed({ id: "quick-review-copy", definition: { ...definition("quick-review-copy"), title: "Quick review copy" } }),
      ],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    await render();
    await open("builtin:quick-review");
    await click('[data-field="duplicate"]');
    expect($("h1")?.textContent).toBe("Quick review copy 2");
  });

  it("exports the row that was picked, also an overridden built-in", async () => {
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        listed({ id: "quick-review" }),
        listed({ id: "quick-review", source: "builtin", shadowed_by: "app" }),
      ],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    await render();
    await open("builtin:quick-review");
    await click('[data-field="export"]');
    await act(async () => document.body.querySelector<HTMLElement>('[data-field="bundle-export.copy"]')!.click());
    await flush();
    expect(mocks.exportClaudetteBundle).toHaveBeenLastCalledWith(
      expect.objectContaining({ workflows: [{ source: "builtin", id: "quick-review", nth: 0 }] }),
    );
  });

  it.each([
    ["return {}", 2],
    ["", 0],
  ])("shows why the Lua policy %j is broken, with its source only when there is one", async (source, buttons) => {
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [],
      repository_problem: null,
      repository_lua_workflow: { origin: ".claudette/workflow.lua", path: "/r/.claudette/workflow.lua", source, summary: null, error: "no hooks" },
    });
    useAppStore.setState({ repositories: [{ id: "r1", name: "repo", path: "/r" }] as never });
    await render();
    const card = $('[data-testid="repo-lua-workflow-card"]')!;
    expect(card.querySelector('[role="alert"]')!.textContent).toContain("no hooks");
    expect(card.querySelectorAll("button")).toHaveLength(buttons);
    if (source) {
      await act(async () => card.querySelector("button")!.click());
      expect(card.querySelector("pre")!.textContent).toBe(source);
    }
  });

  it("finds every bot the built-in workflows name among the built-in ones", async () => {
    const implementing = definition("plan-to-pr", "implementer");
    const review = implementing.steps.review;
    if (review.type === "agents") review.access = "write";
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [listed({ id: "plan-to-pr", source: "builtin", definition: implementing })],
      repository_problem: null,
      repository_lua_workflow: null,
    });
    mocks.listBots.mockResolvedValue({
      bots: [builtinBot("implementer", "standard")],
      repository_problem: null,
    });
    await render();
    expect(host.textContent).not.toContain("Needs a bot");
    await open("builtin:plan-to-pr");
    expect($('[data-testid="step-panel"]')!.textContent).toContain("@implementer");
    expect($('[data-field="bot.create"]')).toBeNull();
    expect(host.textContent).not.toContain("Needs a bot");
  });

  it("asks Bots settings for the missing bot", async () => {
    await render();
    await open("app:mine");
    await click('[data-field="bot.create"]');
    const state = useAppStore.getState();
    expect(state.newBotRequest).toEqual({ handle: "reviewer", edits: false });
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
    // Told apart from the built-in in the list.
    expect(saved.title).toBe("Quick review copy");
    expect(saved.steps.review).toMatchObject({ use: ["other"] });
    // So that commands nobody approved are not approved by copying them.
    expect(mocks.createWorkflowDefinition.mock.calls[0][1]).toEqual({
      kind: "copy",
      source: "builtin",
      id: "quick-review",
      shown_revision: null,
    });
  });

  it("says that a new workflow came from nowhere else", () => {
    expect(newEditing(starterWorkflow([])).startedFrom).toEqual({ kind: "blank" });
  });
});
