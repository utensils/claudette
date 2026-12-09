// @vitest-environment happy-dom

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listFactoryRecipeTemplates: vi.fn(),
  listFactoryBuiltinRecipeTemplates: vi.fn(),
  deleteFactoryRecipeTemplate: vi.fn(),
  getDefaultFactoryRecipe: vi.fn(),
  saveFactoryRecipeTemplate: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));

import type { Recipe } from "../../../types/factory";
import { RecipeTemplatesBar } from "./RecipeTemplatesBar";
import { applyReviewSetup, defaultReviewLoop } from "./recipeModel";
import { click, flush, makeRecipe, mustField } from "./recipeTestKit";

let root: Root;
let container: HTMLElement;
let onApply: (r: Recipe) => void;

const threeReviewer: Recipe = applyReviewSetup(makeRecipe(), { review_loop: { ...defaultReviewLoop(), auto_rounds: 3 } });

async function mount() {
  await act(async () => {
    root.render(<RecipeTemplatesBar recipe={makeRecipe()} onApply={onApply} canSaveTemplate />);
  });
  await flush();
}

describe("RecipeTemplatesBar built-in templates", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.listFactoryRecipeTemplates.mockResolvedValue([{ name: "Mine", recipe: makeRecipe() }]);
    mocks.listFactoryBuiltinRecipeTemplates.mockResolvedValue([{ name: "Three-reviewer loop", recipe: threeReviewer }]);
    onApply = vi.fn<(r: Recipe) => void>();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("lists the built-in template as built-in, applies it, and offers no delete for it", async () => {
    await mount();
    const item = container.querySelector<HTMLElement>('[data-builtin="true"]')!;
    expect(item.dataset.template).toBe("Three-reviewer loop");
    expect(item.textContent).toContain("Built-in");
    expect(item.querySelector('[data-field="templates.delete"]')).toBeNull();
    await click(mustField("templates.apply-builtin", item));
    expect(onApply).toHaveBeenCalledWith(threeReviewer);
  });

  it("never makes the built-in template the default: the saved list keeps its own first-is-default badge", async () => {
    await mount();
    const saved = container.querySelector<HTMLElement>('[data-template="Mine"]')!;
    expect(saved.textContent).toContain("default");
    expect(container.querySelector('[data-builtin="true"]')!.textContent).not.toContain("default");
    expect(mustField("templates.delete", saved)).toBeTruthy();
  });

  it("still shows the saved templates, and no error, when the built-ins cannot be listed", async () => {
    mocks.listFactoryBuiltinRecipeTemplates.mockRejectedValue(new Error("old backend"));
    await mount();
    expect(container.querySelector('[data-builtin="true"]')).toBeNull();
    expect(container.querySelector('[data-template="Mine"]')).not.toBeNull();
    expect(container.textContent).not.toContain("old backend");
  });
});
