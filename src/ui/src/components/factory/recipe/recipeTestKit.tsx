// Fixtures and DOM helpers for the recipe editor tests. Each test file declares
// its own `vi.mock` of `services/tauri` (mocks are hoisted per file).
import { act } from "react";
import { vi } from "vitest";
import type { Recipe, RecipeIssue, RecipeRole } from "../../../types/factory";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

export const emptyPromptSource = { skill: null, command: null, inline: null, builtin: null, append: null };

export function makeRole(over: Partial<RecipeRole> & Pick<RecipeRole, "id" | "kind">): RecipeRole {
  return {
    label: over.id,
    agents: [{ backend_id: null, model: null, effort: null }],
    merge: null,
    prompt: { ...emptyPromptSource },
    permission: "",
    timeout_minutes: null,
    fallback: [],
    use_when: "",
    ...over,
  };
}

/** Shaped like `default_recipe()`: lead, two implement roles, one reviewer, fix. */
export function makeRecipe(): Recipe {
  return {
    guidance: "Prefer the routine role.",
    roles: [
      makeRole({
        id: "lead",
        kind: "lead",
        label: "Lead",
        prompt: { ...emptyPromptSource, builtin: "lead" },
        permission: "full",
      }),
      makeRole({
        id: "implement-routine",
        kind: "implement",
        label: "Implement",
        use_when: "A well-specified change.",
        prompt: { ...emptyPromptSource, builtin: "worker" },
        permission: "full",
        timeout_minutes: 45,
      }),
      makeRole({
        id: "review",
        kind: "review",
        label: "Review",
        use_when: "Every change.",
        permission: "review",
        timeout_minutes: 20,
      }),
      makeRole({ id: "fix", kind: "fix", label: "Fix", permission: "full", timeout_minutes: 45 }),
    ],
  };
}

export function roleOf(recipe: Recipe, id: string): RecipeRole {
  const role = recipe.roles.find((r) => r.id === id);
  if (!role) throw new Error(`no role ${id}`);
  return role;
}

/** A policy that sets the roles `makeRecipe()` has. */
export const ROLES_LUA = "return { roles = {} }";

const sameJson = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/**
 * A stand-in for the backend's `validate_factory_recipe` that reports the
 * issues the editor's tests care about, with the same tags.
 */
export function fakeValidate(recipe: Recipe, scriptEdited = false): RecipeIssue[] {
  const issues: RecipeIssue[] = [];
  // `ROLES_LUA` stands for a policy that returns the roles of `makeRecipe()`.
  if (recipe.workflow_lua?.includes("roles =") && !sameJson(recipe.roles, makeRecipe().roles)) {
    issues.push({ issue: "workflow_lua_unused", fields: ["roles"], script_edited: scriptEdited });
  }
  if (!recipe.roles.some((r) => r.kind === "lead")) issues.push({ issue: "no_lead_role" });
  for (const r of recipe.roles) {
    if (r.agents.length === 0) issues.push({ issue: "no_agents", role: r.id });
    if (r.kind === "review" && r.agents.length > 1 && !r.merge) {
      issues.push({ issue: "missing_merge", role: r.id });
    }
    if (r.kind !== "review" && r.agents.length > 1) {
      issues.push({ issue: "multiple_agents_on_non_review_role", role: r.id, count: r.agents.length });
    }
    if (r.timeout_minutes === 0) issues.push({ issue: "zero_timeout", role: r.id });
    if (r.kind === "lead" && r.permission !== "" && r.permission !== "full") {
      issues.push({ issue: "lead_permission_not_full", role: r.id });
    }
  }
  return issues;
}

export const field = (name: string, root: ParentNode = document) =>
  root.querySelector<HTMLElement>(`[data-field="${name}"]`);

export function mustField<T extends HTMLElement = HTMLElement>(name: string, root: ParentNode = document): T {
  const el = field(name, root);
  if (!el) throw new Error(`no element with data-field ${name}`);
  return el as T;
}

export async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}

/** Let the debounced validation run and its answers land. */
export async function settle(ms = 400) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

export async function setText(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  await act(async () => {
    const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
    Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export async function setSelect(el: HTMLSelectElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

export async function click(el: HTMLElement) {
  await act(async () => {
    el.click();
  });
}

export const optionValues = (select: HTMLSelectElement) => [...select.options].map((o) => o.value);
