// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getRecipeForNewFactory: vi.fn(),
  createFactory: vi.fn(),
  loadInitialData: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  validateFactorySetup: vi.fn(),
  factorySetupEstimate: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => {} },
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts ? `${key}${JSON.stringify(opts)}` : key,
    i18n: { language: "en" },
  }),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { ProposedTask, Recipe, RecipeIssue } from "../../types/factory";
import type { Repository } from "../../types/repository";
import { makeFactory, makeWorkspace } from "../factory/testFixtures";
import { hasUnsavedWork } from "../../utils/unsavedWork";
import { SetupFactorySheet } from "./SetupFactorySheet";
import { buttonByText, byLabel, pressNext, settleSheet, toGuardrails } from "./setupSheetTestKit";

const RECIPE: Recipe = {
  guidance: "",
  roles: [
    {
      id: "lead",
      kind: "lead",
      label: "Lead",
      agents: [{ backend_id: null, model: "opus", effort: null }],
      merge: null,
      prompt: { skill: null, command: null, inline: null, builtin: "lead", append: null },
      permission: "full",
      timeout_minutes: null,
      fallback: [],
      use_when: "",
    },
    {
      id: "implement",
      kind: "implement",
      label: "Implement",
      agents: [{ backend_id: null, model: "sonnet", effort: null }],
      merge: null,
      prompt: { skill: null, command: null, inline: null, builtin: "implement", append: null },
      permission: "standard",
      timeout_minutes: 45,
      fallback: [],
      use_when: "",
    },
  ],
};

function repo(id: string, name: string): Repository {
  return { id, name, path: `/tmp/${id}`, remote_connection_id: null } as Repository;
}

let root: Root;
let container: HTMLElement;

async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}

async function mount(modalData: Record<string, unknown> = { repoId: "repo-1" }) {
  useAppStore.setState({ activeModal: "createFactory", modalData });
  await act(async () => {
    root.render(<SetupFactorySheet />);
  });
  await flush();
}

async function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  await act(async () => {
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
    Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const byId = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const submitButton = () =>
  [...document.querySelectorAll<HTMLButtonElement>("button[type=submit]")][0]!;
async function submit() {
  await act(async () => {
    document.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  await flush();
  await settleSheet();
  await settleSheet();
}

function ready(issues: RecipeIssue[] = [], extra: Record<string, unknown> = {}) {
  mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: RECIPE, source: "repo", issues, max_workers: 3, ...extra });
}

describe("SetupFactorySheet", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [] });
    mocks.validateFactorySetup.mockResolvedValue([]);
    mocks.factorySetupEstimate.mockResolvedValue(null);
    useAppStore.setState({
      activeModal: null,
      modalData: {},
      repositories: [repo("repo-1", "Claudette"), repo("repo-2", "Other")],
      workspaces: [],
      factories: [],
      tasksByFactory: {},
      runsByFactory: {},
      factoryErrors: {},
      factoryViewTab: {},
      factoryExpanded: {},
      selectedWorkspaceId: null,
      agentBackends: [],
      sessionsByWorkspace: {},
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("starts from the recipe the backend resolves: project, source, limit 3, no permissions", async () => {
    ready();
    await mount({ repoId: "repo-2" });

    expect(mocks.getRecipeForNewFactory).toHaveBeenCalledWith("repo-2");
    expect(byId<HTMLSelectElement>("factory-project").value).toBe("repo-2");
    await toGuardrails();
    const text = document.body.textContent ?? "";
    expect(text).toContain("create.recipe_source_repo");
    expect(byId<HTMLInputElement>("factory-workers").value).toBe("3");
    const boxes = [...document.querySelectorAll<HTMLInputElement>("input[type=checkbox]")];
    expect(boxes).toHaveLength(5);
    expect(boxes.every((b) => !b.checked)).toBe(true);
    expect(submitButton().disabled).toBe(false);
  });

  it("walks Goal, Plan, Guardrails with a step header and Back", async () => {
    ready();
    await mount();
    const state = () =>
      [...document.querySelectorAll("ol li[data-state]")].map((li) => li.getAttribute("data-state"));
    expect(state()).toEqual(["current", "upcoming", "upcoming"]);
    await type(byId("factory-name"), "Ship it");
    await pressNext();
    expect(state()).toEqual(["done", "current", "upcoming"]);
    expect(byLabel("plan.add_label")).not.toBeNull();
    await pressNext();
    expect(state()).toEqual(["done", "done", "current"]);
    expect(byId("factory-workers")).not.toBeNull();
    await act(async () => {
      buttonByText("back")!.click();
    });
    expect(state()).toEqual(["done", "current", "upcoming"]);
  });

  it("takes the worker limit from the backend when it reports one", async () => {
    ready([], { max_workers: 5 });
    await mount();
    await toGuardrails();
    expect(byId<HTMLInputElement>("factory-workers").value).toBe("5");
  });

  it("disables creation and lists the problems while the recipe has errors", async () => {
    ready([{ issue: "no_lead_role" }, { issue: "no_agents", role: "implement" }]);
    await mount();
    await toGuardrails();

    expect(submitButton().disabled).toBe(true);
    expect(buttonByText("save_draft")!.disabled).toBe(true);
    const text = document.body.textContent ?? "";
    expect(text).toContain("create.issue_no_lead_role");
    expect(text).toContain('create.issue_no_agents{"role":"implement"}');
    await submit();
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("disables creation when the recipe cannot be loaded", async () => {
    mocks.getRecipeForNewFactory.mockRejectedValue({ code: "not_found", message: "no such repository" });
    await mount();
    await toGuardrails();

    expect(document.querySelector('[role="alert"]')?.textContent).toContain("no such repository");
    expect(submitButton().disabled).toBe(true);
  });

  it("creates the factory with the entered values and opens its Overview", async () => {
    ready();
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new", name: "Ship it" });
    mocks.createFactory.mockResolvedValue(factory);
    mocks.getFactory.mockResolvedValue(factory);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [makeWorkspace("lead-new")] });
    await mount();

    await type(byId("factory-name"), "  Ship it  ");
    await type(byId("factory-goal"), "Deliver the board");
    await pressNext();
    for (const title of ["First", "  Second  "]) {
      await type(byLabel<HTMLInputElement>("plan.add_label")!, title);
      await act(async () => {
        buttonByText("plan.add")!.click();
      });
    }
    await pressNext();
    await type(byId("factory-workers"), "4");
    await type(byId("factory-budget"), "25.5");
    await act(async () => {
      document.querySelectorAll<HTMLInputElement>("input[type=checkbox]")[1].click();
    });
    await submit();

    expect(mocks.createFactory).toHaveBeenCalledTimes(1);
    // Exactly the shape the old modal sent: no `start`, `proposal_id` or chat unless they apply.
    expect(mocks.createFactory).toHaveBeenCalledWith({
      repository_id: "repo-1",
      name: "Ship it",
      goal: "Deliver the board",
      recipe: RECIPE,
      max_workers: 4,
      budget_usd: 25.5,
      permissions: {
        push_branches: false,
        open_prs: true,
        mark_ready: false,
        merge_after_approval: false,
        auto_approve_tasks: false,
      },
      tasks: [
        expect.objectContaining({ title: "First", acceptance: [], risk: null }),
        expect.objectContaining({ title: "Second" }),
      ],
      delivery_mode: "per_task_pr",
    });

    const s = useAppStore.getState();
    expect(s.activeModal).toBeNull();
    expect(s.factories.map((f) => f.id)).toEqual(["f9"]);
    expect(mocks.loadInitialData).toHaveBeenCalled();
    expect(s.workspaces.map((w) => w.id)).toEqual(["lead-new"]);
    expect(s.selectedWorkspaceId).toBe("lead-new");
    expect(s.factoryViewTab.f9).toBe("overview");
  });

  it("does not read the workspace list again when the lead workspace is already in the store", async () => {
    ready();
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new" });
    mocks.createFactory.mockResolvedValue(factory);
    mocks.getFactory.mockResolvedValue(factory);
    useAppStore.setState({ workspaces: [makeWorkspace("lead-new")] });
    await mount();

    await type(byId("factory-name"), "Ship it");
    await toGuardrails();
    await submit();

    expect(mocks.loadInitialData).not.toHaveBeenCalled();
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-new");
  });

  it("shows the command's error in the sheet and stays open for another try", async () => {
    ready();
    mocks.createFactory.mockRejectedValue({ code: "invalid", message: "repository has required inputs" });
    await mount();

    await type(byId("factory-name"), "Ship it");
    await toGuardrails();
    await submit();

    expect(document.querySelector('[role="alert"]')?.textContent).toBe("repository has required inputs");
    expect(useAppStore.getState().activeModal).toBe("createFactory");
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(submitButton().disabled).toBe(false);
  });

  it("asks core per step and holds on the step a problem belongs to", async () => {
    ready();
    mocks.validateFactorySetup.mockResolvedValue([
      { field: "name", message: "factory name is empty" },
    ]);
    await mount();

    await pressNext();
    expect(document.body.textContent).toContain("factory name is empty");
    expect(byId("factory-name")).not.toBeNull();
    expect(mocks.validateFactorySetup).toHaveBeenCalledWith(
      expect.objectContaining({ repository_id: "repo-1", name: "" }),
    );
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("sends the worker limit to core as typed: 0 is core's to refuse, not a client rule", async () => {
    ready();
    mocks.validateFactorySetup.mockImplementation(async (input: { max_workers: number | null }) =>
      input.max_workers === 0 ? [{ field: "max_workers", message: "max_workers must be at least 1, got 0" }] : [],
    );
    await mount();
    await type(byId("factory-name"), "Ship it");
    await toGuardrails();
    await type(byId("factory-workers"), "0");
    await submit();

    expect(document.body.textContent).toContain("max_workers must be at least 1, got 0");
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("only refuses a limit or budget it cannot parse into a number", async () => {
    ready();
    await mount();
    await type(byId("factory-name"), "Ship it");
    await toGuardrails();
    await type(byId("factory-workers"), "2.5");
    await submit();
    expect(document.body.textContent).toContain("create.error_workers");
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("Save as draft sends start:false and opens the factory", async () => {
    ready();
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new" });
    mocks.createFactory.mockResolvedValue(factory);
    mocks.getFactory.mockResolvedValue(factory);
    useAppStore.setState({ workspaces: [makeWorkspace("lead-new")] });
    await mount();
    await type(byId("factory-name"), "Ship it");
    await toGuardrails();
    await act(async () => {
      buttonByText("save_draft")!.click();
    });
    await settleSheet();
    await settleSheet();

    expect(mocks.createFactory).toHaveBeenCalledTimes(1);
    expect(mocks.createFactory.mock.calls[0][0]).toMatchObject({ start: false });
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-new");
  });

  it("Start sends neither start nor an ignored false", async () => {
    ready();
    mocks.createFactory.mockResolvedValue(makeFactory("f9"));
    mocks.getFactory.mockResolvedValue(makeFactory("f9"));
    await mount();
    await type(byId("factory-name"), "Ship it");
    await toGuardrails();
    await submit();
    expect(mocks.createFactory.mock.calls[0][0]).not.toHaveProperty("start");
    expect(mocks.createFactory.mock.calls[0][0]).not.toHaveProperty("proposal_id");
    expect(mocks.createFactory.mock.calls[0][0]).not.toHaveProperty("source_chat_session_id");
  });

  describe("entry points", () => {
    it("menu or palette: project only, everything else empty", async () => {
      ready();
      await mount({ repoId: "repo-2" });
      expect(byId<HTMLInputElement>("factory-name").value).toBe("");
      expect(byId<HTMLTextAreaElement>("factory-goal").value).toBe("");
      await pressNext();
      expect(document.body.textContent).toContain("plan.helper");
      expect(document.querySelectorAll("ol[aria-label='plan.list_aria'] li")).toHaveLength(0);
    });

    it("/factory: goal and source chat prefilled, the chat id sent, nothing started", async () => {
      ready();
      mocks.createFactory.mockResolvedValue(makeFactory("f9"));
      mocks.getFactory.mockResolvedValue(makeFactory("f9"));
      await mount({ repoId: "repo-1", goal: "work through the audit", sourceChatSessionId: "chat-1" });
      expect(byId<HTMLTextAreaElement>("factory-goal").value).toBe("work through the audit");
      await type(byId("factory-name"), "Audit");
      await toGuardrails();
      expect(mocks.createFactory).not.toHaveBeenCalled();
      await submit();
      expect(mocks.createFactory.mock.calls[0][0]).toMatchObject({
        goal: "work through the audit",
        source_chat_session_id: "chat-1",
      });
    });

    it("shows which chat it came from", async () => {
      ready();
      useAppStore.setState({
        sessionsByWorkspace: {
          w1: [{ id: "chat-1", name: "Checkout audit" } as never],
        },
      });
      await mount({ repoId: "repo-1", sourceChatSessionId: "chat-1" });
      expect(document.body.textContent).toContain('from_chat{"title":"Checkout audit"}');
    });

    const PROPOSED: ProposedTask[] = [
      { title: "Currency", spec: "s", acceptance: ["a"], risk: null, depends_on: [], hot_files: ["x.ts"] },
      { title: "Saved payments", spec: "", acceptance: [], risk: "risky", depends_on: [0], hot_files: [] },
      { title: "Retries", spec: "", acceptance: [], risk: null, depends_on: [0, 1], hot_files: [] },
    ];

    it("counts what was typed as unsaved, and not what a proposal brought", async () => {
      ready();
      await mount({ repoId: "repo-1", goal: "Revamp checkout", name: "Checkout", tasks: PROPOSED, recipe: RECIPE });
      const unsaved = () => hasUnsavedWork(useAppStore.getState());
      expect(unsaved()).toBe(false);
      await type(byId<HTMLInputElement>("factory-name"), "Till");
      expect(unsaved()).toBe(true);
      await type(byId<HTMLInputElement>("factory-name"), "Checkout");
      expect(unsaved()).toBe(false);
    });

    it("proposal: tasks, goal and name prefilled; opening it starts nothing; dependencies become positions", async () => {
      ready();
      mocks.createFactory.mockResolvedValue(makeFactory("f9"));
      mocks.getFactory.mockResolvedValue(makeFactory("f9"));
      await mount({
        repoId: "repo-1",
        goal: "Revamp checkout",
        name: "Checkout",
        proposalId: "p1",
        sourceChatSessionId: "chat-1",
        tasks: PROPOSED,
        maxWorkers: 4,
      });
      expect(mocks.createFactory).not.toHaveBeenCalled();
      expect(byId<HTMLInputElement>("factory-name").value).toBe("Checkout");
      await pressNext();
      const titles = [...document.querySelectorAll<HTMLInputElement>("ol[aria-label='plan.list_aria'] input")].map(
        (i) => i.value,
      );
      expect(titles).toEqual(["Currency", "Saved payments", "Retries"]);
      await pressNext();
      expect(byId<HTMLInputElement>("factory-workers").value).toBe("4");
      await submit();
      const sent = mocks.createFactory.mock.calls[0][0];
      expect(sent.proposal_id).toBe("p1");
      expect(sent.source_chat_session_id).toBe("chat-1");
      expect(sent.tasks.map((t: { title: string }) => t.title)).toEqual(["Currency", "Saved payments", "Retries"]);
      expect(sent.tasks[0]).toMatchObject({ spec: "s", acceptance: ["a"], hot_files: ["x.ts"] });
      expect(sent.tasks.map((t: { risk: string | null }) => t.risk)).toEqual([null, "risky", null]);
      expect(sent.tasks[1].depends_on_index).toEqual([0]);
      expect(sent.tasks[2].depends_on_index).toEqual([0, 1]);
      expect(sent.tasks[0]).not.toHaveProperty("depends_on_index");
    });
  });

  describe("keyboard and field issues", () => {
    it("Enter in a plan row's title neither submits nor leaves the step", async () => {
      ready();
      await mount({
        repoId: "repo-1",
        tasks: [{ title: "A", spec: "", acceptance: [], risk: null, depends_on: [], hot_files: [] }],
      });
      await pressNext();
      const input = document.querySelector<HTMLInputElement>("ol[aria-label='plan.list_aria'] input")!;
      const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
      await act(async () => {
        input.dispatchEvent(enter);
      });
      expect(enter.defaultPrevented).toBe(true);
      expect(byLabel("plan.add_label")).not.toBeNull();
      expect(mocks.createFactory).not.toHaveBeenCalled();
    });

    it("ties a field's issue to its input with aria-describedby", async () => {
      ready();
      mocks.validateFactorySetup.mockResolvedValue([{ field: "name", message: "factory name is empty" }]);
      await mount();
      await pressNext();
      const ids = byId("factory-name").getAttribute("aria-describedby")!;
      expect(ids).toBeTruthy();
      expect(document.getElementById(ids)?.textContent).toBe("factory name is empty");
      expect(byId("factory-goal").getAttribute("aria-describedby")).toBeNull();
    });

    it("ties a task's issue to that task's title input, by its position among the sent tasks", async () => {
      ready();
      mocks.validateFactorySetup.mockResolvedValue([
        { field: "tasks[1]", message: "task title is too long" },
      ]);
      await mount({
        repoId: "repo-1",
        name: "X",
        tasks: ["A", "B"].map((title) => ({
          title, spec: "", acceptance: [], risk: null, depends_on: [], hot_files: [],
        })),
      });
      await pressNext();
      await pressNext();
      const inputs = [...document.querySelectorAll<HTMLInputElement>("ol[aria-label='plan.list_aria'] li input")];
      expect(inputs[0].getAttribute("aria-describedby")).toBeNull();
      const id = inputs[1].getAttribute("aria-describedby")!;
      expect(document.getElementById(id)?.textContent).toBe("task title is too long");
    });
  });

  describe("plan step", () => {
    async function onPlan(modalData: Record<string, unknown> = { repoId: "repo-1" }) {
      ready();
      await mount(modalData);
      await pressNext();
    }
    const addTask = async (title: string) => {
      await type(byLabel<HTMLInputElement>("plan.add_label")!, title);
      await act(async () => {
        buttonByText("plan.add")!.click();
      });
    };
    const titles = () =>
      [...document.querySelectorAll<HTMLInputElement>("ol[aria-label='plan.list_aria'] li input")].map((i) => i.value);
    const pick = async (label: string, value: string) => {
      const el = byLabel<HTMLSelectElement>(label)!;
      await act(async () => {
        el.value = value;
        el.dispatchEvent(new Event("change", { bubbles: true }));
      });
    };

    it("adds, renames, reorders and removes tasks", async () => {
      await onPlan();
      await addTask("One");
      await addTask("Two");
      await addTask("Three");
      expect(titles()).toEqual(["One", "Two", "Three"]);
      await type(byLabel<HTMLInputElement>('plan.task_title{"n":1}')!, "Uno");
      await act(async () => {
        byLabel<HTMLButtonElement>('plan.move_down{"n":1}')!.click();
      });
      expect(titles()).toEqual(["Two", "Uno", "Three"]);
      expect(byLabel<HTMLButtonElement>('plan.move_up{"n":1}')!.disabled).toBe(true);
      await act(async () => {
        byLabel<HTMLButtonElement>('plan.remove{"n":2}')!.click();
      });
      expect(titles()).toEqual(["Two", "Three"]);
    });

    it("the after picker becomes depends_on_index, and survives a reorder and a removal", async () => {
      ready();
      mocks.createFactory.mockResolvedValue(makeFactory("f9"));
      mocks.getFactory.mockResolvedValue(makeFactory("f9"));
      await mount();
      await type(byId("factory-name"), "X");
      await pressNext();
      await addTask("Setup");
      await addTask("Gift cards");
      await addTask("Retries");
      const setupKey = byLabel<HTMLSelectElement>('plan.after_label{"n":3}')!.querySelectorAll("option")[1].value;
      await pick('plan.after_label{"n":3}', setupKey);
      // Move Setup to the end: Retries now waits for the task at position 2.
      await act(async () => {
        byLabel<HTMLButtonElement>('plan.move_down{"n":1}')!.click();
      });
      await act(async () => {
        byLabel<HTMLButtonElement>('plan.move_down{"n":2}')!.click();
      });
      expect(titles()).toEqual(["Gift cards", "Retries", "Setup"]);
      await pressNext();
      await submit();
      const tasks = mocks.createFactory.mock.calls[0][0].tasks;
      expect(tasks.map((t: { title: string }) => t.title)).toEqual(["Gift cards", "Retries", "Setup"]);
      expect(tasks[1].depends_on_index).toEqual([2]);
    });

    it("removing a task drops the dependencies on it", async () => {
      await onPlan();
      await addTask("A");
      await addTask("B");
      const a = byLabel<HTMLSelectElement>('plan.after_label{"n":2}')!.querySelectorAll("option")[1].value;
      await pick('plan.after_label{"n":2}', a);
      await act(async () => {
        byLabel<HTMLButtonElement>('plan.remove{"n":1}')!.click();
      });
      expect(byLabel<HTMLSelectElement>('plan.after_label{"n":1}')!.value).toBe("");
    });

    it("marks a task risky", async () => {
      ready();
      mocks.createFactory.mockResolvedValue(makeFactory("f9"));
      mocks.getFactory.mockResolvedValue(makeFactory("f9"));
      await mount();
      await type(byId("factory-name"), "X");
      await pressNext();
      await addTask("Payments");
      await act(async () => {
        byLabel<HTMLButtonElement>('plan.risky_label{"n":1}')!.click();
      });
      expect(byLabel<HTMLButtonElement>('plan.risky_label{"n":1}')!.getAttribute("aria-pressed")).toBe("true");
      await pressNext();
      await submit();
      expect(mocks.createFactory.mock.calls[0][0].tasks[0].risk).toBe("risky");
    });

    it("shows core's estimate for the tasks entered, or says there is none", async () => {
      mocks.factorySetupEstimate.mockResolvedValue({
        low_usd: 45,
        high_usd: 70,
        low_hours: 6,
        high_hours: 9,
        sample_runs: 312,
      });
      await onPlan();
      expect(mocks.factorySetupEstimate).toHaveBeenCalledWith("repo-1", 0, 0, 3);
      expect(document.body.textContent).toContain('"low":"$45","high":"$70"');
      expect(document.body.textContent).toContain('"count":312');
    });

    it("says there is no estimate when core has none", async () => {
      await onPlan();
      expect(document.body.textContent).toContain("plan.estimate_none");
    });

    it("lists what the lead will ask before, from the permissions", async () => {
      await onPlan();
      expect(document.body.textContent).toContain("plan.ask_merging");
      expect(document.body.textContent).toContain("plan.ask_mark_ready");
      expect(document.body.textContent).toContain("plan.ask_risky");
      await act(async () => {
        buttonByText("plan.change_in_guardrails")!.click();
      });
      expect(byId("factory-workers")).not.toBeNull();
      await act(async () => {
        document.querySelectorAll<HTMLInputElement>("input[type=checkbox]")[2].click();
        document.querySelectorAll<HTMLInputElement>("input[type=checkbox]")[3].click();
      });
      await act(async () => {
        buttonByText("back")!.click();
      });
      expect(document.body.textContent).not.toContain("plan.ask_merging");
      expect(document.body.textContent).toContain("plan.ask_risky");
    });
  });

  describe("delivery mode", () => {
    const integrationRadio = () =>
      [...document.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find(
        (b) => b.textContent === "create.delivery_integration_branch",
      )!;
    const perTaskRadio = () =>
      [...document.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find(
        (b) => b.textContent === "create.delivery_per_task_pr",
      )!;

    it("defaults from repo delivery_mode when set and shows integration branch input when selected", async () => {
      ready([], { delivery_mode: "integration_branch" });
      mocks.createFactory.mockResolvedValue(makeFactory("f9"));
      mocks.getFactory.mockResolvedValue(makeFactory("f9"));
      await mount();
      await type(byId("factory-name"), "Release");
      await pressNext();
      expect(document.body.textContent).toContain("plan.ask_merging_integration");
      expect(document.body.textContent).toContain("plan.ask_mark_ready_integration");

      await pressNext();
      expect(integrationRadio().getAttribute("aria-checked")).toBe("true");
      expect(byId("factory-integration-branch")).not.toBeNull();
      expect(document.body.textContent).toContain("create.perm_open_prs_integration_hint");

      await type(byId("factory-integration-branch"), "  feat/release-train  ");
      await submit();
      expect(mocks.createFactory).toHaveBeenCalledWith(
        expect.objectContaining({
          delivery_mode: "integration_branch",
          integration_branch: "feat/release-train",
        }),
      );
    });

    it("toggles between per-task and integration branch, omits integration_branch for per-task, and binds validation issues", async () => {
      ready([], { delivery_mode: null });
      mocks.validateFactorySetup.mockResolvedValueOnce([]);
      mocks.validateFactorySetup.mockResolvedValueOnce([]);
      mocks.validateFactorySetup.mockResolvedValueOnce([
        { field: "integration_branch", message: "integration_branch is invalid" },
      ]);
      await mount();
      await type(byId("factory-name"), "Ship");
      await toGuardrails();

      expect(perTaskRadio().getAttribute("aria-checked")).toBe("true");
      expect(byId("factory-integration-branch")).toBeNull();
      expect(document.body.textContent).toContain("create.perm_open_prs_hint");

      await act(async () => {
        integrationRadio().click();
      });
      expect(byId("factory-integration-branch")).not.toBeNull();
      await type(byId("factory-integration-branch"), "bad branch");
      await submit();

      expect(mocks.createFactory).not.toHaveBeenCalled();
      const input = byId("factory-integration-branch");
      const errId = input.getAttribute("aria-describedby")!;
      expect(errId).toBeTruthy();
      expect(document.getElementById(errId)?.textContent).toBe("integration_branch is invalid");

      // Switching back to per-task hides the input and drops integration_branch from the payload.
      await act(async () => {
        perTaskRadio().click();
      });
      expect(byId("factory-integration-branch")).toBeNull();
      mocks.validateFactorySetup.mockResolvedValue([]);
      mocks.createFactory.mockResolvedValue(makeFactory("f9"));
      mocks.getFactory.mockResolvedValue(makeFactory("f9"));
      await submit();
      const sent = mocks.createFactory.mock.calls[0][0];
      expect(sent.delivery_mode).toBe("per_task_pr");
      expect(sent).not.toHaveProperty("integration_branch");
    });
  });
});
