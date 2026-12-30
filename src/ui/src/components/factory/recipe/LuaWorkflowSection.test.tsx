// @vitest-environment happy-dom
import "../../../i18n";
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { LuaWorkflowSummary } from "../../../services/tauri/appChat";
import type { Recipe } from "../../../types/factory";

const mocks = vi.hoisted(() => ({
  validateLuaWorkflow: vi.fn<(source: string, base: Recipe) => Promise<LuaWorkflowSummary>>(),
  simulateLuaWorkflow: vi.fn(),
}));
vi.mock("../../../services/tauri/appChat", () => mocks);

import { LuaWorkflowSection } from "./LuaWorkflowSection";
import { click, field, makeRecipe, makeRole, mustField, settle } from "./recipeTestKit";

const seen: { recipe: Recipe } = { recipe: makeRecipe() };
let host: HTMLDivElement;
let root: Root;

function Harness({ initial }: { initial: Recipe }) {
  const [recipe, setRecipe] = useState(initial);
  seen.recipe = recipe;
  return <LuaWorkflowSection recipe={recipe} onChange={setRecipe} />;
}

beforeEach(() => {
  vi.useFakeTimers();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

it("does not call a policy valid while its guidance and roles do nothing, and applies them", async () => {
  const roles = [makeRole({ id: "lead", kind: "lead" })];
  mocks.validateLuaWorkflow.mockImplementation(async (_source, base) => ({
    hooks: [],
    has_static_roles: true,
    recipe: { roles, guidance: "From Lua" },
    guidance: "From Lua",
    unused: base.guidance === "From Lua" ? [] : ["guidance", "roles"],
  }));
  await act(async () =>
    root.render(<Harness initial={{ ...makeRecipe(), workflow_lua: "return {}" }} />),
  );
  await settle();
  expect(host.textContent).not.toContain("Valid Luau policy");
  expect(mustField("lua-workflow.apply").textContent).toBe("Apply guidance, roles to the recipe");
  await click(mustField("lua-workflow.apply"));
  await settle();
  expect(seen.recipe).toEqual({ roles, guidance: "From Lua", workflow_lua: "return {}" });
  expect(field("lua-workflow.apply")).toBeNull();
  expect(host.textContent).toContain("Valid Luau policy");
});

it("offers a starter policy that sets nothing the recipe already has", async () => {
  await act(async () => root.render(<Harness initial={makeRecipe()} />));
  await click(mustField("lua-workflow.toggle"));
  await click(mustField("lua-workflow.insert-starter"));
  expect(seen.recipe.workflow_lua).toContain("select_worker");
  expect(seen.recipe.workflow_lua).not.toMatch(/\b(guidance|roles) =/);
});
