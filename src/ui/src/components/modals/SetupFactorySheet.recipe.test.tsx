// @vitest-environment happy-dom
// The recipe step of the create-factory modal: the read-only summary stays, and
// the shared recipe editor opens behind "Customize recipe".

import "../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getRecipeForNewFactory: vi.fn(),
  createFactory: vi.fn(),
  validateFactoryRecipe: vi.fn(),
  validateFactorySetup: vi.fn(),
  factorySetupEstimate: vi.fn(),
  checkFactoryRecipePrompts: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
  listFactoryRecipeTemplates: vi.fn(),
  loadInitialData: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { Recipe } from "../../types/factory";
import type { Repository } from "../../types/repository";
import { makeFactory } from "../factory/testFixtures";
import {
  click,
  fakeValidate,
  field,
  flush,
  makeRecipe,
  mustField,
  ROLES_LUA,
  roleOf,
  setSelect,
  setText,
  settle,
} from "../factory/recipe/recipeTestKit";
import { hasUnsavedWork } from "../../utils/unsavedWork";
import { SetupFactorySheet } from "./SetupFactorySheet";
import { settleSheet, toGuardrails } from "./setupSheetTestKit";

let root: Root;
let container: HTMLElement;
const text = () => document.body.textContent ?? "";
const submitButton = () => document.querySelector<HTMLButtonElement>("button[type=submit]")!;
const button = (label: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label)!;

async function mount(name?: string) {
  useAppStore.setState({ activeModal: "createFactory", modalData: { repoId: "repo-1", name } });
  await act(async () => {
    root.render(<SetupFactorySheet />);
  });
  await flush();
  await settle();
  if (!name) await setText(document.getElementById("factory-name") as HTMLInputElement, "Ship");
  await toGuardrails();
}

async function openEditor() {
  await click(button("Customize recipe"));
  await act(async () => {
    await vi.dynamicImportSettled();
  });
  await flush();
  await settle();
}

describe("SetupFactorySheet recipe editor", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: makeRecipe(), source: "repo", issues: [], max_workers: 3 });
    mocks.validateFactorySetup.mockResolvedValue([]);
    mocks.factorySetupEstimate.mockResolvedValue(null);
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe, scriptEdited: boolean) => fakeValidate(r, scriptEdited));
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue([]);
    mocks.listSlashCommands.mockResolvedValue([]);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [] });
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.createFactory.mockResolvedValue(makeFactory("f1"));
    useAppStore.setState({
      activeModal: null,
      modalData: {},
      repositories: [{ id: "repo-1", name: "Claudette", path: "/tmp/repo-1", remote_connection_id: null } as Repository],
      workspaces: [],
      factories: [],
      tasksByFactory: {},
      runsByFactory: {},
      agentBackends: [],
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("keeps the read-only summary and hides the editor until asked", async () => {
    await mount();
    expect(text()).toContain("Customize recipe");
    expect(document.querySelector('[data-testid="recipe-editor"]')).toBeNull();
    expect(mocks.validateFactoryRecipe).not.toHaveBeenCalled();
    expect(submitButton().disabled).toBe(false);
    await openEditor();
    expect(document.querySelector('[data-testid="recipe-editor"]')).not.toBeNull();
    await click(button("Hide recipe editor"));
    expect(document.querySelector('[data-testid="recipe-editor"]')).toBeNull();
  });

  it("opening the editor changes nothing about what is created", async () => {
    await mount();
    await openEditor();
    await act(async () => {
      document.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await flush();
    await settleSheet();
    await settleSheet();
    expect(mocks.createFactory.mock.calls[0][0].recipe).toEqual(makeRecipe());
  });

  it("counts an edited recipe as unsaved until the edit is undone or the sheet closes", async () => {
    await mount("Ship");
    const unsaved = () => hasUnsavedWork(useAppStore.getState());
    await openEditor();
    expect(unsaved()).toBe(false);
    const guidance = mustField<HTMLTextAreaElement>("guidance", document);
    const before = guidance.value;
    await setText(guidance, "Edited here.");
    expect(unsaved()).toBe(true);
    await setText(guidance, before);
    expect(unsaved()).toBe(false);
    await setText(guidance, "Edited here.");
    await act(async () => root.render(null));
    expect(unsaved()).toBe(false);
  });

  it("creates the factory with the edited recipe, once the backend has checked it", async () => {
    await mount();
    await openEditor();
    await setText(mustField<HTMLTextAreaElement>("guidance", document), "Edited here.");
    expect(submitButton().disabled).toBe(true); // checking
    expect(text()).toContain("The recipe is edited for this factory");
    await settle();
    expect(submitButton().disabled).toBe(false);

    await act(async () => {
      document.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await flush();
    await settleSheet();
    await settleSheet();
    const sent = mocks.createFactory.mock.calls[0][0].recipe as Recipe;
    expect(sent).toEqual({ ...makeRecipe(), guidance: "Edited here." });
  });

  it("blocks creation and lists the problem while the edited recipe has one", async () => {
    await mount();
    await openEditor();
    await click(mustField("review.agents.add", document));
    await settle();
    expect(submitButton().disabled).toBe(true);
    expect(text()).toContain("Review role review has several agents but no merge step.");

    await click(mustField("review.merge.add", document));
    await settle();
    expect(submitButton().disabled).toBe(false);
    expect(roleOf(mocks.validateFactoryRecipe.mock.calls.at(-1)![0] as Recipe, "review").merge).not.toBeNull();
  });

  it("blocks creation on an unknown skill even with the editor hidden", async () => {
    mocks.checkFactoryRecipePrompts.mockResolvedValue([{ role: "fix", field: "prompt", issue: "unknown_skill", name: "ghost" }]);
    await mount();
    await openEditor();
    await setText(mustField<HTMLTextAreaElement>("guidance", document), "x");
    await settle();
    await click(button("Hide recipe editor"));
    expect(submitButton().disabled).toBe(true);
    expect(text()).toContain("Role fix uses the skill ghost, which this project does not have.");
  });

  it("does not block creation on a repo review override, which is only a warning", async () => {
    mocks.getRecipeForNewFactory.mockResolvedValue({
      recipe: makeRecipe(),
      source: "repo",
      issues: [{ issue: "review_overrides_recipe", role: "review", fields: ["agents"] }],
      max_workers: 3,
    });
    await mount();
    expect(submitButton().disabled).toBe(false);
    expect(document.querySelector('[role="alert"]')).toBeNull();
  });

  describe("a Lua policy that sets roles", () => {
    const withPolicy = () => ({ ...makeRecipe(), workflow_lua: ROLES_LUA });
    const pickModel = () =>
      setSelect(mustField<HTMLSelectElement>("lead.agents.0.model", document), "anthropic::opus");
    const policy = () => mustField<HTMLTextAreaElement>("workflow_lua", document);

    it("does not block a recipe it seeded when one role's model changes", async () => {
      mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: withPolicy(), source: "repo", issues: [], max_workers: 3 });
      await mount();
      await openEditor();
      await pickModel();
      await settle();
      expect(submitButton().disabled).toBe(false);
      expect(text()).toContain("The Lua policy sets roles, but this recipe's own are different");

      await setText(policy(), `${ROLES_LUA} -- mine`);
      await settle();
      expect(submitButton().disabled).toBe(true);
      await setText(policy(), ROLES_LUA);
      await settle();
      expect(submitButton().disabled).toBe(false);
    });

    it("does not block a template applied here whose model then changes, but does block one edited here", async () => {
      mocks.listFactoryRecipeTemplates.mockResolvedValue([{ name: "Team", recipe: withPolicy() }]);
      await mount();
      await openEditor();
      await click(mustField("templates.apply", document));
      await pickModel();
      await settle();
      expect(submitButton().disabled).toBe(false);
      if (!field("workflow_lua")) await click(mustField("lua-workflow.toggle", document));
      await setText(policy(), `${ROLES_LUA} -- mine`);
      await settle();
      expect(submitButton().disabled).toBe(true);
    });
  });

  it("reads review-loop issues from the loop namespace and blocks on them", async () => {
    mocks.getRecipeForNewFactory.mockResolvedValue({
      recipe: makeRecipe(),
      source: "repo",
      issues: [{ issue: "review_loop_on_non_review_role", role: "fix" }],
      max_workers: 3,
    });
    await mount();
    expect(submitButton().disabled).toBe(true);
    expect(text()).toContain("Role fix has a review loop but is not a review role.");
  });
});
