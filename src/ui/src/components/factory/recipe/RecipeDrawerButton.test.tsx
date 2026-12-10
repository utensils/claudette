// @vitest-environment happy-dom

import "../../../i18n";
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
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../../stores/useAppStore";
import { makeFactory } from "../testFixtures";
import { RecipeDrawerButton } from "./RecipeDrawerButton";
import { click, flush, makeRecipe, mustField } from "./recipeTestKit";

let root: Root;
let container: HTMLElement;

describe("RecipeDrawerButton", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockResolvedValue([]);
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue([]);
    mocks.listSlashCommands.mockResolvedValue([]);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: makeRecipe(), source: "repo", issues: [], max_workers: null });
    useAppStore.setState({ statusByFactory: {}, repositories: [], agentBackends: [] });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("opens the recipe drawer on click and closes it again; the drawer is not loaded before", async () => {
    await act(async () => {
      root.render(<RecipeDrawerButton factory={makeFactory("f1", { recipe: makeRecipe() })} />);
    });
    const open = container.querySelector("button")!;
    expect(open.textContent).toBe("Recipe");
    expect(open.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector('[data-testid="recipe-drawer"]')).toBeNull();
    expect(mocks.listFactoryBuiltinBriefs).not.toHaveBeenCalled();

    await click(open);
    await act(async () => {
      await vi.dynamicImportSettled();
    });
    await flush();
    expect(open.getAttribute("aria-expanded")).toBe("true");
    expect(document.querySelector('[data-testid="recipe-drawer"]')).not.toBeNull();

    await click(mustField("drawer.close", document));
    expect(document.querySelector('[data-testid="recipe-drawer"]')).toBeNull();
  });

  it("shows the new factory's recipe when it is given another factory while open", async () => {
    const a = makeFactory("fa", { name: "A", recipe: { ...makeRecipe(), guidance: "of A" } });
    const b = makeFactory("fb", { name: "B", recipe: { ...makeRecipe(), guidance: "of B" } });
    await act(async () => {
      root.render(<RecipeDrawerButton factory={a} />);
    });
    await click(container.querySelector("button")!);
    await act(async () => {
      await vi.dynamicImportSettled();
    });
    await flush();
    await act(async () => {
      root.render(<RecipeDrawerButton factory={b} />);
    });
    expect(document.body.textContent).toContain("Recipe of B");
    expect(mustField<HTMLTextAreaElement>("guidance", document).value).toBe("of B");
  });
});
