// @vitest-environment happy-dom
// The header's Recipe drawer when the shown factory changes.

import "../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  validateFactoryRecipe: vi.fn(),
  checkFactoryRecipePrompts: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
  listFactoryRecipeTemplates: vi.fn(),
  getRecipeForNewFactory: vi.fn(),
  updateFactorySettings: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
  getFactoryStatus: vi.fn(),
  getFactoryUsage: vi.fn(),
}));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import type { Recipe } from "../../types/factory";
import { FactoryHeader } from "./FactoryHeader";
import { makeFactory } from "./testFixtures";
import { click, flush, makeRecipe, mustField, setText, settle } from "./recipe/recipeTestKit";

let root: Root;
let container: HTMLElement;

const recipeA = (): Recipe => ({ ...makeRecipe(), guidance: "recipe of A" });
const recipeB = (): Recipe => ({ ...makeRecipe(), guidance: "recipe of B" });
const factoryA = () => makeFactory("fa", { name: "Factory A", recipe: recipeA() });
const factoryB = () => makeFactory("fb", { name: "Factory B", recipe: recipeB() });

async function show(factory: ReturnType<typeof makeFactory>) {
  await act(async () => {
    root.render(<FactoryHeader factory={factory} tab="board" onTab={() => {}} />);
  });
}

async function openDrawer() {
  await click([...container.querySelectorAll("button")].find((b) => b.textContent === "Recipe")!);
  await act(async () => {
    await vi.dynamicImportSettled();
  });
  await flush();
  await settle();
}

const guidance = () => mustField<HTMLTextAreaElement>("guidance", document).value;

describe("FactoryHeader recipe drawer across factories", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockResolvedValue([]);
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue([]);
    mocks.listSlashCommands.mockResolvedValue([]);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: makeRecipe(), source: "default", issues: [], max_workers: null });
    mocks.updateFactorySettings.mockImplementation(async (id: string, patch: { recipe: Recipe }) =>
      makeFactory(id, { recipe: patch.recipe }),
    );
    mocks.getFactory.mockResolvedValue(null);
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    useAppStore.setState({
      factories: [factoryA(), factoryB()],
      statusByFactory: {},
      usageByFactory: {},
      recipeDrafts: {},
      repositories: [],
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

  it("closes the drawer when another factory is shown, and a save then targets that factory with its own recipe", async () => {
    await show(factoryA());
    await openDrawer();
    expect(guidance()).toBe("recipe of A");
    await setText(mustField<HTMLTextAreaElement>("guidance", document), "edited for A");

    await show(factoryB());
    expect(document.querySelector('[data-testid="recipe-drawer"]')).toBeNull();

    await openDrawer();
    expect(document.body.textContent).toContain("Recipe of Factory B");
    expect(guidance()).toBe("recipe of B");
    expect(document.body.textContent).not.toContain("Restored your unsaved changes");
    await setText(mustField<HTMLTextAreaElement>("guidance", document), "edited for B");
    await settle();
    await click(mustField("drawer.save", document));
    await flush();
    expect(mocks.updateFactorySettings).toHaveBeenCalledTimes(1);
    expect(mocks.updateFactorySettings).toHaveBeenCalledWith("fb", { recipe: { ...recipeB(), guidance: "edited for B" } });
  });

  it("keeps A's unsaved edits for when A is shown again, and drops them once saved or discarded", async () => {
    await show(factoryA());
    await openDrawer();
    await setText(mustField<HTMLTextAreaElement>("guidance", document), "edited for A");
    await show(factoryB());
    expect(useAppStore.getState().recipeDrafts.fa?.guidance).toBe("edited for A");
    expect(useAppStore.getState().recipeDrafts.fb).toBeUndefined();

    await show(factoryA());
    await openDrawer();
    expect(guidance()).toBe("edited for A");
    expect(document.querySelector('[data-field="drawer.restored"]')).not.toBeNull();
    await settle();
    await click(mustField("drawer.save", document));
    await flush();
    await show(factoryB());
    expect(useAppStore.getState().recipeDrafts.fa).toBeUndefined();

    await show(factoryA());
    await openDrawer();
    await setText(mustField<HTMLTextAreaElement>("guidance", document), "second edit");
    await click(mustField("drawer.close", document));
    await click(mustField("drawer.discard-close", document));
    expect(useAppStore.getState().recipeDrafts.fa).toBeUndefined();
  });
});
