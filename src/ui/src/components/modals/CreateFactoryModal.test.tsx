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
}));

vi.mock("react-i18next", () => ({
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
import type { Recipe, RecipeIssue } from "../../types/factory";
import type { Repository } from "../../types/repository";
import { makeFactory, makeWorkspace } from "../factory/testFixtures";
import { CreateFactoryModal } from "./CreateFactoryModal";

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
    root.render(<CreateFactoryModal />);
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
}

function ready(issues: RecipeIssue[] = [], extra: Record<string, unknown> = {}) {
  mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: RECIPE, source: "repo", issues, max_workers: 3, ...extra });
}

describe("CreateFactoryModal", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [] });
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
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("starts from the recipe the backend resolves: project, source, roles, limit 3, no permissions", async () => {
    ready();
    await mount({ repoId: "repo-2" });

    expect(mocks.getRecipeForNewFactory).toHaveBeenCalledWith("repo-2");
    expect(byId<HTMLSelectElement>("factory-project").value).toBe("repo-2");
    const text = document.body.textContent ?? "";
    expect(text).toContain("create.recipe_source_repo");
    expect(text).toContain("create.recipe_role");
    expect(text).toContain('"permission":"full"');
    expect(text).toContain('"agents":"opus"');
    expect(byId<HTMLInputElement>("factory-workers").value).toBe("3");
    const boxes = [...document.querySelectorAll<HTMLInputElement>("input[type=checkbox]")];
    expect(boxes).toHaveLength(4);
    expect(boxes.every((b) => !b.checked)).toBe(true);
    expect(submitButton().disabled).toBe(false);
  });

  it("takes the worker limit from the backend when it reports one", async () => {
    ready([], { max_workers: 5 });
    await mount();
    expect(byId<HTMLInputElement>("factory-workers").value).toBe("5");
  });

  it("disables creation and lists the problems while the recipe has issues", async () => {
    ready([{ issue: "no_lead_role" }, { issue: "no_agents", role: "implement" }]);
    await mount();

    expect(submitButton().disabled).toBe(true);
    const text = document.body.textContent ?? "";
    expect(text).toContain("create.issue_no_lead_role");
    expect(text).toContain('create.issue_no_agents{"role":"implement"}');
    await submit();
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });

  it("disables creation when the recipe cannot be loaded", async () => {
    mocks.getRecipeForNewFactory.mockRejectedValue({ code: "not_found", message: "no such repository" });
    await mount();

    expect(document.querySelector('[role="alert"]')?.textContent).toContain("no such repository");
    expect(submitButton().disabled).toBe(true);
  });

  it("creates the factory with the entered values, then selects the lead workspace on its board", async () => {
    ready();
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new", name: "Ship it" });
    mocks.createFactory.mockResolvedValue(factory);
    mocks.getFactory.mockResolvedValue(factory);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [makeWorkspace("lead-new")] });
    await mount();

    await type(byId("factory-name"), "  Ship it  ");
    await type(byId("factory-goal"), "Deliver the board");
    await type(byId("factory-tasks"), "First\n\n  Second  \n");
    await type(byId("factory-workers"), "4");
    await type(byId("factory-budget"), "25.5");
    await act(async () => {
      document.querySelectorAll<HTMLInputElement>("input[type=checkbox]")[1].click();
    });
    await submit();

    expect(mocks.createFactory).toHaveBeenCalledTimes(1);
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
      },
      tasks: [
        expect.objectContaining({ title: "First", acceptance: [], risk: null }),
        expect.objectContaining({ title: "Second" }),
      ],
    });

    const s = useAppStore.getState();
    expect(s.activeModal).toBeNull();
    expect(s.factories.map((f) => f.id)).toEqual(["f9"]);
    // The lead row was not in the store yet, so it was read from the backend.
    expect(mocks.loadInitialData).toHaveBeenCalled();
    expect(s.workspaces.map((w) => w.id)).toEqual(["lead-new"]);
    expect(s.selectedWorkspaceId).toBe("lead-new");
    expect(s.factoryViewTab.f9).toBe("board");
  });

  it("does not read the workspace list again when the lead workspace is already in the store", async () => {
    ready();
    const factory = makeFactory("f9", { lead_workspace_id: "lead-new" });
    mocks.createFactory.mockResolvedValue(factory);
    mocks.getFactory.mockResolvedValue(factory);
    useAppStore.setState({ workspaces: [makeWorkspace("lead-new")] });
    await mount();

    await type(byId("factory-name"), "Ship it");
    await submit();

    expect(mocks.loadInitialData).not.toHaveBeenCalled();
    expect(useAppStore.getState().selectedWorkspaceId).toBe("lead-new");
  });

  it("shows the command's error in the modal and stays open for another try", async () => {
    ready();
    mocks.createFactory.mockRejectedValue({ code: "invalid", message: "repository has required inputs" });
    await mount();

    await type(byId("factory-name"), "Ship it");
    await submit();

    expect(document.querySelector('[role="alert"]')?.textContent).toBe("repository has required inputs");
    expect(useAppStore.getState().activeModal).toBe("createFactory");
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(submitButton().disabled).toBe(false);
  });

  it("asks for a name and a sane limit before calling the command", async () => {
    ready();
    await mount();

    await submit();
    expect(document.body.textContent).toContain("create.error_name");

    await type(byId("factory-name"), "Ship it");
    await type(byId("factory-workers"), "0");
    await submit();
    expect(document.body.textContent).toContain("create.error_workers");
    expect(mocks.createFactory).not.toHaveBeenCalled();
  });
});
