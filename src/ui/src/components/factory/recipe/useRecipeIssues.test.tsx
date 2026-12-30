// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  validateFactoryRecipe: vi.fn(),
  checkFactoryRecipePrompts: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import type { Recipe, RecipeIssue } from "../../../types/factory";
import { useRecipeIssues, VALIDATION_DEBOUNCE_MS, type RecipeIssues } from "./useRecipeIssues";
import { makeRecipe, settle } from "./recipeTestKit";

const seen: { latest: RecipeIssues | null } = { latest: null };
const latest = () => seen.latest!;

function Probe({ recipe, enabled = true }: { recipe: Recipe; enabled?: boolean }) {
  seen.latest = useRecipeIssues(recipe, "repo-1", null, { enabled });
  return null;
}

let root: Root;
let container: HTMLElement;

const render = (recipe: Recipe, enabled = true) =>
  act(async () => {
    root.render(<Probe recipe={recipe} enabled={enabled} />);
  });

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const withGuidance = (g: string): Recipe => ({ ...makeRecipe(), guidance: g });

describe("useRecipeIssues", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockResolvedValue([]);
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("is pending, not ok, until the backend has answered for this recipe", async () => {
    const recipe = makeRecipe();
    await render(recipe);
    expect(latest()).toMatchObject({ pending: true, ok: false, issues: [], problems: [] });
    expect(mocks.validateFactoryRecipe).not.toHaveBeenCalled();
    await settle(VALIDATION_DEBOUNCE_MS);
    expect(mocks.validateFactoryRecipe).toHaveBeenCalledWith(recipe, false);
    expect(mocks.checkFactoryRecipePrompts).toHaveBeenCalledWith(recipe, "repo-1");
    expect(latest()).toMatchObject({ pending: false, ok: true });
  });

  it("asks once for a burst of edits, about the last recipe", async () => {
    await render(withGuidance("a"));
    await settle(100);
    await render(withGuidance("ab"));
    await settle(100);
    const last = withGuidance("abc");
    await render(last);
    await settle(VALIDATION_DEBOUNCE_MS);
    expect(mocks.validateFactoryRecipe).toHaveBeenCalledTimes(1);
    expect(mocks.validateFactoryRecipe).toHaveBeenCalledWith(last, false);
  });

  it("reports issues and keeps them shown, but pending, while the next answer is awaited", async () => {
    const issues: RecipeIssue[] = [{ issue: "no_lead_role" }];
    mocks.validateFactoryRecipe.mockResolvedValueOnce(issues);
    await render(withGuidance("a"));
    await settle();
    expect(latest()).toMatchObject({ pending: false, ok: false, issues });
    await render(withGuidance("b"));
    expect(latest()).toMatchObject({ pending: true, ok: false, issues });
  });

  it("drops a late answer to an older recipe, so it never reads as current", async () => {
    const slow = deferred<RecipeIssue[]>();
    mocks.validateFactoryRecipe.mockReturnValueOnce(slow.promise);
    await render(withGuidance("old"));
    await settle(VALIDATION_DEBOUNCE_MS);
    const current = withGuidance("new");
    await render(current);
    await settle(VALIDATION_DEBOUNCE_MS);
    expect(latest()).toMatchObject({ pending: false, ok: true });
    await act(async () => {
      slow.resolve([{ issue: "no_lead_role" }]);
    });
    expect(latest()).toMatchObject({ pending: false, ok: true, issues: [] });
  });

  it("blocks when the backend cannot be asked, with its message", async () => {
    mocks.validateFactoryRecipe.mockRejectedValue({ code: "db", message: "database is locked" });
    await render(makeRecipe());
    await settle();
    expect(latest()).toMatchObject({ pending: false, ok: false, error: "database is locked" });
  });

  it("counts an unknown skill as not ok", async () => {
    mocks.checkFactoryRecipePrompts.mockResolvedValue([
      { role: "fix", field: "prompt", issue: "unknown_skill", name: "ghost" },
    ]);
    await render(makeRecipe());
    await settle();
    expect(latest().ok).toBe(false);
    expect(latest().problems).toHaveLength(1);
  });

  it("asks nothing and reports ok when disabled", async () => {
    await render(makeRecipe(), false);
    await settle();
    expect(mocks.validateFactoryRecipe).not.toHaveBeenCalled();
    expect(latest()).toMatchObject({ pending: false, ok: true });
  });
});
