import "../../../i18n";
import { describe, expect, it } from "vitest";
import type { Recipe, RecipeIssue } from "../../../types/factory";
import { MODELS } from "../../chat/modelRegistry";
import {
  agentKey,
  applyModelOption,
  claudetteJson,
  cloneRecipe,
  issueTargets,
  issuesForField,
  modelOptions,
  newRole,
  parseTimeout,
  promptMode,
  sameRecipe,
  setPromptMode,
  setPromptValue,
  uniqueRoleId,
} from "./recipeModel";
import fixtureText from "./claudetteJson.fixture.json?raw";
import { fixtureRecipe } from "./recipeFixture";
import { emptyPromptSource, makeRecipe, roleOf } from "./recipeTestKit";

describe("promptMode", () => {
  it("follows core's precedence: inline, skill, command, builtin", () => {
    const all = { skill: "s", command: "c", inline: "i", builtin: "b", append: null };
    expect(promptMode(all)).toBe("inline");
    expect(promptMode({ ...all, inline: null })).toBe("skill");
    expect(promptMode({ ...all, inline: null, skill: " " })).toBe("command");
    expect(promptMode({ ...all, inline: null, skill: null, command: "" })).toBe("builtin");
    expect(promptMode(emptyPromptSource)).toBe("default");
  });

  it("keeps a just-picked source on screen while its text is still empty", () => {
    expect(promptMode({ ...emptyPromptSource, skill: "" })).toBe("skill");
    expect(promptMode(setPromptMode(emptyPromptSource, "inline"))).toBe("inline");
  });

  it("clears the other sources on a switch and keeps append", () => {
    const next = setPromptValue({ ...emptyPromptSource, inline: "x", append: "tail" }, "skill", "ship-it");
    expect(next).toEqual({ skill: "ship-it", command: null, inline: null, builtin: null, append: "tail" });
  });
});

describe("agents and models", () => {
  it("builds one option per registry entry, keyed backend and model", () => {
    const options = modelOptions(MODELS, "Default model");
    expect(options).toHaveLength(MODELS.length + 1); // plus the backend's default-model option
    expect(options[0]).toMatchObject({ key: "anthropic::", label: "Default model", model: "" });
    expect(options[1].key).toBe(`anthropic::${MODELS[0].id}`);
    expect(agentKey({ backend_id: "anthropic", model: "opus", effort: null })).toBe("anthropic::opus");
    expect(agentKey({ backend_id: null, model: null, effort: "high" })).toBe("");
  });

  it("a backend's default-model option names the backend and no model", () => {
    const options = modelOptions(MODELS, "d");
    expect(applyModelOption({ backend_id: null, model: "opus", effort: "high" }, "anthropic::", options)).toEqual({
      backend_id: "anthropic",
      model: null,
      effort: null,
    });
  });

  it("keeps an unknown key as it is", () => {
    const agent = { backend_id: "x", model: "y", effort: "low" };
    expect(applyModelOption(agent, "no::such", modelOptions(MODELS, "d"))).toBe(agent);
  });
});

describe("roles", () => {
  it("makes ids unique", () => {
    expect(uniqueRoleId("review", ["lead"])).toBe("review");
    expect(uniqueRoleId("review", ["review", "review-2"])).toBe("review-3");
    expect(uniqueRoleId("???", [])).toBe("role");
  });

  it("builds a role with one default agent and no prompt source", () => {
    const role = newRole("review", "New review role", makeRecipe().roles);
    expect(role).toMatchObject({ id: "review-2", kind: "review", merge: null, permission: "", fallback: [] });
    expect(role.agents).toEqual([{ backend_id: null, model: null, effort: null }]);
    expect(promptMode(role.prompt)).toBe("default");
  });

  it("reads a timeout field", () => {
    expect(parseTimeout("")).toBeNull();
    expect(parseTimeout(" ")).toBeNull();
    expect(parseTimeout("30")).toBe(30);
    expect(parseTimeout("0")).toBe(0);
    expect(parseTimeout("2.9")).toBe(2);
    expect(parseTimeout("abc")).toBeNull();
  });
});

describe("issueTargets", () => {
  const recipe = makeRecipe();
  const target = (issue: RecipeIssue, r: Recipe = recipe) => issueTargets(issue, r);

  it("maps each backend issue to a role and field", () => {
    expect(target({ issue: "no_lead_role" })).toEqual({ role: null, fields: ["recipe"] });
    expect(target({ issue: "duplicate_role_id", role: "fix" })).toEqual({ role: "fix", fields: ["id"] });
    expect(target({ issue: "no_agents", role: "fix" })).toEqual({ role: "fix", fields: ["agents"] });
    expect(target({ issue: "multiple_agents_on_non_review_role", role: "fix", count: 2 }).fields).toEqual(["agents"]);
    expect(target({ issue: "missing_merge", role: "review" }).fields).toEqual(["merge"]);
    expect(target({ issue: "unknown_permission", role: "fix", permission: "x" }).fields).toEqual(["permission"]);
    expect(target({ issue: "zero_timeout", role: "fix" }).fields).toEqual(["timeout"]);
  });

  it("puts an unknown built-in on the prompt, the append or the merge prompt that names it", () => {
    const r = cloneRecipe(recipe);
    roleOf(r, "fix").prompt.builtin = "nope";
    roleOf(r, "review").merge = {
      agent: { backend_id: null, model: null, effort: null },
      prompt: { ...emptyPromptSource, append: "builtin:nope" },
    };
    expect(target({ issue: "unknown_builtin", role: "fix", name: "nope" }, r).fields).toEqual(["prompt"]);
    expect(target({ issue: "unknown_builtin", role: "review", name: "nope" }, r).fields).toEqual(["merge"]);
    expect(target({ issue: "unknown_builtin", role: "review", name: "" }, r).fields).toEqual(["prompt"]);
  });

  it("filters a list of issues by role and field", () => {
    const issues: RecipeIssue[] = [
      { issue: "zero_timeout", role: "fix" },
      { issue: "zero_timeout", role: "review" },
      { issue: "no_lead_role" },
    ];
    expect(issuesForField(issues, recipe, "fix", "timeout")).toEqual([issues[0]]);
    expect(issuesForField(issues, recipe, "fix", "agents")).toEqual([]);
    expect(issuesForField(issues, recipe, null, "recipe")).toEqual([issues[2]]);
  });
});

describe(".claudette.json text", () => {
  it("is the exact text the Rust config test loads (claudetteJson.fixture.json)", () => {
    expect(`${claudetteJson(fixtureRecipe)}\n`).toBe(fixtureText);
  });

  it("is the `factory.recipe` key core reads, and round-trips through the type", () => {
    const recipe = makeRecipe();
    roleOf(recipe, "review").merge = {
      agent: { backend_id: "codex", model: "gpt-x", effort: "high" },
      prompt: { ...emptyPromptSource, inline: "Merge {{branch}}" },
    };
    const parsed = JSON.parse(claudetteJson(recipe)) as { factory: { recipe: Recipe } };
    expect(Object.keys(parsed)).toEqual(["factory"]);
    expect(Object.keys(parsed.factory)).toEqual(["recipe"]);
    expect(parsed.factory.recipe).toEqual(recipe);
    // The field names are the ones `RecipeRole` / `RecipeAgent` / `PromptSource` / `RecipeMerge` serialize with.
    expect(Object.keys(parsed.factory.recipe).sort()).toEqual(["guidance", "roles"]);
    expect(Object.keys(parsed.factory.recipe.roles[0]).sort()).toEqual(
      ["agents", "fallback", "id", "kind", "label", "merge", "permission", "prompt", "timeout_minutes", "use_when"],
    );
    expect(Object.keys(parsed.factory.recipe.roles[0].agents[0]).sort()).toEqual(["backend_id", "effort", "model"]);
    expect(Object.keys(parsed.factory.recipe.roles[0].prompt).sort()).toEqual(["append", "builtin", "command", "inline", "skill"]);
    expect(Object.keys(roleOf(parsed.factory.recipe, "review").merge!).sort()).toEqual(["agent", "prompt"]);
  });
});

describe("sameRecipe", () => {
  it("ignores key order but not values or role order", () => {
    const a = makeRecipe();
    const reordered: Recipe = {
      roles: a.roles.map((r) => Object.fromEntries(Object.entries(r).reverse()) as unknown as Recipe["roles"][number]),
      guidance: a.guidance,
    };
    expect(JSON.stringify(reordered)).not.toBe(JSON.stringify(a));
    expect(sameRecipe(a, reordered)).toBe(true);
    expect(sameRecipe(a, { guidance: a.guidance, roles: [...a.roles].reverse() })).toBe(false);
    expect(sameRecipe(a, { ...a, guidance: "x" })).toBe(false);
  });

  it("clones deeply", () => {
    const a = makeRecipe();
    const b = cloneRecipe(a);
    b.roles[0].agents[0].model = "opus";
    expect(a.roles[0].agents[0].model).toBeNull();
  });
});
