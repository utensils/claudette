import "../../../i18n";
import { describe, expect, it } from "vitest";
import type { Recipe, RecipeAgent, RecipeIssue, RecipeMerge } from "../../../types/factory";
import { MODELS, buildModelRegistry, type BackendRegistrySource } from "../../chat/modelRegistry";
import {
  addReviewerPerHarness,
  agentDisplay,
  agentHarness,
  agentKey,
  applyModelOption,
  claudetteJson,
  cloneRecipe,
  harnessChoices,
  issueTargets,
  issuesForField,
  leadPermissionOk,
  modelOptions,
  newRole,
  parseTimeout,
  promptMode,
  reviewPanelState,
  sameRecipe,
  setPromptMode,
  setPromptValue,
  uniqueRoleId,
} from "./recipeModel";
import fixtureText from "./claudetteJson.fixture.json?raw";
import { fixtureRecipe } from "./recipeFixture";
import { emptyPromptSource, makeRecipe, makeRole, roleOf } from "./recipeTestKit";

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

describe("review panel: one reviewer per agent harness", () => {
  const backend = (id: string, kind: string, models: string[]): BackendRegistrySource => ({
    id,
    label: id,
    kind,
    enabled: true,
    capabilities: { thinking: true, effort: true, fast_mode: false },
    manual_models: [],
    discovered_models: models.map((m) => ({ id: m, label: m.toUpperCase(), context_window_tokens: 200_000 })),
  });
  // Claude Code (curated + an Ollama backend that runs through it), Codex and Antigravity.
  const three = buildModelRegistry(
    true,
    [
      backend("ollama", "ollama", ["llama-4"]),
      backend("codex", "codex_native", ["gpt-6", "gpt-5"]),
      backend("agy", "antigravity", ["gem-3"]),
    ],
    true,
    true,
  );
  const app: RecipeAgent = { backend_id: null, model: null, effort: null };
  const review = (agents: RecipeAgent[] = [app], merge: RecipeMerge | null = null) =>
    makeRole({ id: "review", kind: "review", agents, merge });

  it("knows an agent's harness from its backend, and an app-default agent's from the default backend", () => {
    expect(agentHarness({ backend_id: "codex", model: "gpt-6", effort: null }, three, "anthropic")).toBe("codex_app_server");
    expect(agentHarness({ backend_id: "codex", model: null, effort: null }, three, "anthropic")).toBe("codex_app_server");
    expect(agentHarness({ backend_id: "ollama", model: "llama-4", effort: null }, three, "anthropic")).toBe("claude_code");
    expect(agentHarness({ backend_id: null, model: "opus", effort: null }, three, "codex")).toBe("claude_code");
    expect(agentHarness(app, three, "anthropic")).toBe("claude_code");
    expect(agentHarness(app, three, "codex")).toBe("codex_app_server");
    expect(agentHarness({ backend_id: "gone", model: "m", effort: null }, three, "anthropic")).toBeNull();
  });

  it("offers one reviewer per distinct harness, not per backend, on the picker's leading model", () => {
    expect(harnessChoices(three)).toEqual([
      { harness: "claude_code", agent: { backend_id: "anthropic", model: MODELS[0].id, effort: null } },
      { harness: "codex_app_server", agent: { backend_id: "codex", model: "gpt-6", effort: null } },
      { harness: "antigravity_acp", agent: { backend_id: "agy", model: "gem-3", effort: null } },
    ]);
    expect(harnessChoices(MODELS).map((c) => c.harness)).toEqual(["claude_code"]);
  });

  it("adds a reviewer for each harness without one, keeps the reviewers already there, and ensures the merge step", () => {
    // The one app-default reviewer already covers Claude Code.
    const plan = addReviewerPerHarness(review(), three, "anthropic");
    expect(plan.blocked).toBeNull();
    expect(plan.added).toBe(2);
    expect(plan.role.agents).toEqual([
      app,
      { backend_id: "codex", model: "gpt-6", effort: null },
      { backend_id: "agy", model: "gem-3", effort: null },
    ]);
    expect(plan.role.merge).toEqual({ agent: app, prompt: emptyPromptSource });

    // A reviewer with its own model and effort is kept as is; its harness is not added twice.
    const mine = { backend_id: "codex", model: "gpt-5", effort: "high" };
    const merge = { agent: { backend_id: "anthropic", model: "opus", effort: null }, prompt: emptyPromptSource };
    const kept = addReviewerPerHarness(review([mine], merge), three, "anthropic");
    expect(kept.role.agents[0]).toBe(mine);
    expect(kept.role.agents.map((a) => a.backend_id)).toEqual(["codex", "anthropic", "agy"]);
    expect(kept.role.merge).toBe(merge);
  });

  it("the default backend decides which harness an app-default reviewer covers", () => {
    const plan = addReviewerPerHarness(review(), three, "codex");
    expect(plan.role.agents.map((a) => a.backend_id)).toEqual([null, "anthropic", "agy"]);
  });

  it("has nothing to do with one harness, or once every harness has a reviewer and the merge step exists", () => {
    const one = addReviewerPerHarness(review(), MODELS, "anthropic");
    expect([one.blocked, one.added, one.harnesses]).toEqual(["one_harness", 0, ["claude_code"]]);
    expect(one.role.merge).toBeNull();

    const full = addReviewerPerHarness(review(), three, "anthropic").role;
    expect(addReviewerPerHarness(full, three, "anthropic").blocked).toBe("all_covered");
    // Every harness covered but no merge step: the action still adds it.
    const noMerge = addReviewerPerHarness({ ...full, merge: null }, three, "anthropic");
    expect([noMerge.blocked, noMerge.added]).toEqual([null, 0]);
    expect(noMerge.role.merge).not.toBeNull();
  });

  it("counts reviewers and distinct harnesses, and names reviewers on the same backend and model", () => {
    const codex = { backend_id: "codex", model: "gpt-6", effort: null };
    const state = reviewPanelState(
      review([app, codex, { ...codex, effort: "high" }, { backend_id: "ollama", model: "llama-4", effort: null }]),
      three,
      "anthropic",
    );
    expect(state.reviewers).toBe(4);
    expect(state.harnesses).toBe(2);
    expect(state.harnessOf).toEqual(["claude_code", "codex_app_server", "codex_app_server", "claude_code"]);
    // Effort alone does not make two reviewers independent; a different backend on the same harness does.
    expect(state.sameRead).toEqual([[2, 3]]);

    expect(reviewPanelState(review([app, app]), three, "anthropic").sameRead).toEqual([[1, 2]]);
    const unknown = reviewPanelState(review([app, { backend_id: "gone", model: "m", effort: null }]), three, "anthropic");
    expect([unknown.harnesses, unknown.harnessOf]).toEqual([2, ["claude_code", null]]);
  });

  it("names an agent as the model picker does", () => {
    const options = modelOptions(three, "Default model");
    expect(agentDisplay(app, options, "App default")).toBe("App default");
    expect(agentDisplay({ backend_id: "codex", model: "gpt-6", effort: null }, options, "x")).toBe("Codex · GPT-6");
    expect(agentDisplay({ backend_id: "codex", model: null, effort: null }, options, "x")).toBe("Codex · Default model");
    expect(agentDisplay({ backend_id: "gone", model: "m", effort: null }, options, "x")).toBe("gone / m");
  });
});

describe("lead permission (D40)", () => {
  it("accepts unset or full, nothing else", () => {
    expect(leadPermissionOk("")).toBe(true);
    expect(leadPermissionOk("full")).toBe(true);
    for (const p of ["standard", "readonly", "review", "root"]) expect(leadPermissionOk(p), p).toBe(false);
  });

  it("puts core's refusal of another level at the lead's permission field", () => {
    expect(issueTargets({ issue: "lead_permission_not_full", role: "lead" }, makeRecipe())).toEqual({
      role: "lead",
      fields: ["permission"],
    });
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
