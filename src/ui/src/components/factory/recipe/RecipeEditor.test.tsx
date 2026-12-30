// @vitest-environment happy-dom

import "../../../i18n";
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  validateFactoryRecipe: vi.fn(),
  checkFactoryRecipePrompts: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
  previewFactoryPrompt: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../../stores/useAppStore";
import type { AgentBackendConfig } from "../../../services/tauri/agentBackends";
import type { Recipe, RecipeIssue } from "../../../types/factory";
import type { PromptProblem } from "../../../types/factoryRecipe";
import { RecipeEditor } from "./RecipeEditor";
import { useRecipeIssues, type RecipeIssues } from "./useRecipeIssues";
import {
  click,
  fakeValidate,
  field,
  flush,
  makeRecipe,
  makeRole,
  mustField,
  optionValues,
  roleOf,
  setSelect,
  setText,
  settle,
} from "./recipeTestKit";

const seen: { recipe: Recipe; live: RecipeIssues | null } = { recipe: makeRecipe(), live: null };

function Harness({ initial, readOnly = false }: { initial: Recipe; readOnly?: boolean }) {
  const [recipe, setRecipe] = useState(initial);
  const live = useRecipeIssues(recipe, "repo-1", initial.workflow_lua);
  seen.recipe = recipe;
  seen.live = live;
  return (
    <RecipeEditor
      recipe={recipe}
      onChange={setRecipe}
      issues={live.issues}
      problems={live.problems}
      repositoryId="repo-1"
      factoryId="f1"
      readOnly={readOnly}
    />
  );
}

const codex = (over: Partial<AgentBackendConfig> = {}): AgentBackendConfig =>
  ({
    id: "codex",
    label: "Codex",
    kind: "codex_native",
    base_url: null,
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [{ id: "gpt-x", label: "GPT X", context_window_tokens: 400_000 }],
    auth_ref: null,
    capabilities: { thinking: true, effort: true, fast_mode: false },
    context_window_default: 400_000,
    model_discovery: true,
    has_secret: false,
    ...over,
  }) as AgentBackendConfig;

let root: Root;
let container: HTMLElement;

async function mount(initial: Recipe = makeRecipe(), readOnly = false) {
  await act(async () => {
    root.render(<Harness initial={initial} readOnly={readOnly} />);
  });
  await settle();
}

const text = () => container.textContent ?? "";

describe("RecipeEditor", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe) => fakeValidate(r));
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue(["lead", "worker", "reviewer"]);
    mocks.listSlashCommands.mockResolvedValue([
      { name: "ship-it", description: "", source: "project" },
      { name: "review-pr", description: "", source: "user" },
      { name: "plan", description: "", source: "builtin" },
    ]);
    useAppStore.setState({
      repositories: [{ id: "repo-1", name: "Repo", path: "/tmp/repo-1" }] as never,
      agentBackends: [],
      alternativeBackendsEnabled: false,
      codexEnabled: false,
      antigravityEnabled: false,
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

  describe("agents", () => {
    it("offers app default first, then the composer's own model list, never a list of its own", async () => {
      useAppStore.setState({ agentBackends: [codex()], alternativeBackendsEnabled: true, codexEnabled: true });
      await mount();
      const select = mustField<HTMLSelectElement>("implement-routine.agents.0.model", container);
      const values = optionValues(select);
      expect(values[0]).toBe("");
      expect(values).toContain("anthropic::opus");
      expect(values).toContain("anthropic::claude-fable-5-2");
      expect(values).toContain("codex::gpt-x");
      expect(select.options[0].textContent).toBe("App default");
    });

    it("hides a backend the composer hides", async () => {
      useAppStore.setState({ agentBackends: [codex()], alternativeBackendsEnabled: true, codexEnabled: false });
      await mount();
      const select = mustField<HTMLSelectElement>("implement-routine.agents.0.model", container);
      expect(optionValues(select).some((v) => v.startsWith("codex::"))).toBe(false);
    });

    it("picking a model sets backend and model; effort comes from that model's own levels and resets when unsupported", async () => {
      useAppStore.setState({ agentBackends: [codex()], alternativeBackendsEnabled: true, codexEnabled: true });
      await mount();
      const model = () => mustField<HTMLSelectElement>("implement-routine.agents.0.model", container);
      const effort = () => mustField<HTMLSelectElement>("implement-routine.agents.0.effort", container);
      expect(effort().disabled).toBe(true);

      await setSelect(model(), "anthropic::opus");
      expect(roleOf(seen.recipe, "implement-routine").agents[0]).toEqual({
        backend_id: "anthropic",
        model: "opus",
        effort: null,
      });
      expect(effort().disabled).toBe(false);
      expect(optionValues(effort())).toContain("auto");

      await setSelect(effort(), "max");
      expect(roleOf(seen.recipe, "implement-routine").agents[0].effort).toBe("max");

      await setSelect(model(), "codex::gpt-x");
      expect(roleOf(seen.recipe, "implement-routine").agents[0]).toEqual({
        backend_id: "codex",
        model: "gpt-x",
        effort: null,
      });
      expect(optionValues(effort())).toEqual(["", "low", "medium", "high", "xhigh"]);

      await setSelect(model(), "");
      expect(roleOf(seen.recipe, "implement-routine").agents[0]).toEqual({
        backend_id: null,
        model: null,
        effort: null,
      });
    });

    it("a backend with no model chosen is its default model, not an unavailable agent", async () => {
      useAppStore.setState({ agentBackends: [codex()], alternativeBackendsEnabled: true, codexEnabled: true });
      const recipe = makeRecipe();
      roleOf(recipe, "fix").agents = [{ backend_id: "codex", model: null, effort: null }];
      await mount(recipe);
      const select = mustField<HTMLSelectElement>("fix.agents.0.model", container);
      expect(select.value).toBe("codex::");
      expect(select.selectedOptions[0].textContent).toBe("Default model");
      expect([...select.options].some((o) => o.textContent!.includes("not available"))).toBe(false);
      await setSelect(select, "codex::gpt-x");
      await setSelect(select, "codex::");
      expect(roleOf(seen.recipe, "fix").agents[0]).toEqual({ backend_id: "codex", model: null, effort: null });
    });

    it("keeps an agent the registry no longer lists, marked as not available", async () => {
      const recipe = makeRecipe();
      roleOf(recipe, "fix").agents = [{ backend_id: "gone", model: "old-model", effort: "high" }];
      await mount(recipe);
      const select = mustField<HTMLSelectElement>("fix.agents.0.model", container);
      expect(select.value).toBe("gone::old-model");
      expect(select.selectedOptions[0].textContent).toBe("gone / old-model (not available)");
      expect(mustField<HTMLSelectElement>("fix.agents.0.effort", container).value).toBe("high");
      expect(roleOf(seen.recipe, "fix").agents[0]).toEqual({ backend_id: "gone", model: "old-model", effort: "high" });
    });

    it("adds and removes reviewers; other roles keep exactly one agent", async () => {
      await mount();
      expect(field("implement-routine.agents.add", container)).toBeNull();
      expect(field("implement-routine.agents.0.remove", container)).toBeNull();

      await click(mustField("review.agents.add", container));
      await click(mustField("review.agents.add", container));
      expect(roleOf(seen.recipe, "review").agents).toHaveLength(3);

      await setSelect(mustField<HTMLSelectElement>("review.agents.1.model", container), "anthropic::sonnet");
      await click(mustField("review.agents.0.remove", container));
      expect(roleOf(seen.recipe, "review").agents.map((a) => a.model)).toEqual(["sonnet", null]);
    });

    describe("review panel in one step", () => {
      const antigravity = () => codex({ id: "agy", label: "Antigravity", kind: "antigravity", discovered_models: [{ id: "gem", label: "Gem", context_window_tokens: 1_000_000, discovered: true }] });
      const threeHarnesses = () =>
        useAppStore.setState({
          agentBackends: [codex(), antigravity()],
          alternativeBackendsEnabled: true,
          codexEnabled: true,
          antigravityEnabled: true,
          defaultAgentBackendId: "anthropic",
        });

      it("adds a reviewer for each agent harness and the merge step, and says what the panel is", async () => {
        threeHarnesses();
        await mount();
        expect(mustField("review.agents.state", container).textContent).toBe("1 reviewer on 1 harness");
        expect(mustField("review.agents.0.harness", container).textContent).toBe("Runs on Claude Code");

        await click(mustField("review.agents.add_each", container));
        await settle();

        const review = roleOf(seen.recipe, "review");
        // The app-default reviewer already there is kept and covers Claude Code.
        expect(review.agents).toEqual([
          { backend_id: null, model: null, effort: null },
          { backend_id: "codex", model: "gpt-x", effort: null },
          { backend_id: "agy", model: "gem", effort: null },
        ]);
        expect(review.merge).not.toBeNull();
        expect([0, 1, 2].map((i) => mustField(`review.agents.${i}.harness`, container).textContent)).toEqual([
          "Runs on Claude Code",
          "Runs on Codex",
          "Runs on Antigravity",
        ]);
        expect(mustField("review.agents.state", container).textContent).toBe(
          "3 reviewers on 3 harnesses; their reports are consolidated by App default",
        );
        expect(field("review.agents.same_read", container)).toBeNull();
        // The result is a recipe the backend accepts as is.
        expect(seen.live?.issues).toEqual([]);
        // Nothing left to add: the action says so instead of adding duplicates.
        const again = mustField<HTMLButtonElement>("review.agents.add_each", container);
        expect(again.disabled).toBe(true);
        expect(mustField("review.agents.add_each_hint", container).textContent).toContain("already has a reviewer");
        expect(again.getAttribute("aria-describedby")).toBe(mustField("review.agents.add_each_hint", container).id);
      });

      it("names the merge agent in the state line once one is picked", async () => {
        threeHarnesses();
        await mount();
        await click(mustField("review.agents.add_each", container));
        await setSelect(mustField<HTMLSelectElement>("review.merge.agent.model", container), "anthropic::opus");
        expect(mustField("review.agents.state", container).textContent).toContain("consolidated by Claude Code · Opus 5.6");
      });

      it("is disabled, with the reason, when only one harness is available", async () => {
        await mount();
        const button = mustField<HTMLButtonElement>("review.agents.add_each", container);
        expect(button.disabled).toBe(true);
        expect(mustField("review.agents.add_each_hint", container).textContent).toContain(
          "Only one agent harness is available (Claude Code)",
        );
        await click(button);
        expect(roleOf(seen.recipe, "review").agents).toHaveLength(1);
      });

      it("hints, without blocking, that two reviewers on the same backend and model are not independent", async () => {
        const recipe = makeRecipe();
        const same = { backend_id: "anthropic", model: "opus", effort: null };
        Object.assign(roleOf(recipe, "review"), {
          agents: [same, { ...same, effort: "high" }, { backend_id: "anthropic", model: "sonnet", effort: null }],
          merge: { agent: { backend_id: null, model: null, effort: null }, prompt: { skill: null, command: null, inline: null, builtin: null, append: null } },
        });
        await mount(recipe);
        const hint = mustField("review.agents.same_read", container);
        expect(hint.textContent).toBe(
          "Reviewers 1, 2 use the same backend and model, so they are not independent reads of the change.",
        );
        expect(hint.getAttribute("role")).toBeNull();
        expect(seen.live?.ok).toBe(true);
        expect(mustField("review.agents.state", container).textContent).toContain("3 reviewers on 1 harness;");
      });

      it("says when several reviewers have no merge step yet", async () => {
        await mount();
        await click(mustField("review.agents.add", container));
        expect(mustField("review.agents.state", container).textContent).toBe(
          "2 reviewers on 1 harness; no merge step yet to consolidate their reports",
        );
      });

      it("shows no harness line on roles that are not a review panel", async () => {
        await mount();
        expect(field("implement-routine.agents.0.harness", container)).toBeNull();
        expect(field("implement-routine.agents.add_each", container)).toBeNull();
      });
    });

    it("adds and removes fallback agents", async () => {
      await mount();
      await click(mustField("implement-routine.fallback.add", container));
      await setSelect(mustField<HTMLSelectElement>("implement-routine.fallback.0.model", container), "anthropic::haiku");
      expect(roleOf(seen.recipe, "implement-routine").fallback).toEqual([
        { backend_id: "anthropic", model: "haiku", effort: null },
      ]);
      await click(mustField("implement-routine.fallback.0.remove", container));
      expect(roleOf(seen.recipe, "implement-routine").fallback).toEqual([]);
    });
  });

  describe("several reviewers need a merge step", () => {
    it("blocks until a merge agent and prompt exist, and shows the backend's issue by the merge step", async () => {
      await mount();
      await click(mustField("review.agents.add", container));
      await settle();
      expect(seen.live?.ok).toBe(false);
      const merge = mustField("review.merge.add", container);
      const block = merge.closest("div")!;
      expect(block.textContent).toContain("Review role review has several agents but no merge step.");

      await click(merge);
      await settle();
      expect(roleOf(seen.recipe, "review").merge).toEqual({
        agent: { backend_id: null, model: null, effort: null },
        prompt: { skill: null, command: null, inline: null, builtin: null, append: null },
      });
      expect(seen.live?.ok).toBe(true);
      expect(field("review.merge.agent.model", container)).not.toBeNull();
      expect(field("review.merge.prompt.mode", container)).not.toBeNull();
      expect(field("review.merge.remove", container)).toBeNull();
    });

    it("lets the merge step be removed again once one reviewer is left", async () => {
      const recipe = makeRecipe();
      const review = roleOf(recipe, "review");
      review.agents = [review.agents[0], review.agents[0]];
      review.merge = { agent: { backend_id: null, model: "opus", effort: null }, prompt: { skill: null, command: null, inline: null, builtin: "merge-reviews", append: null } };
      await mount(recipe);
      expect(field("review.merge.remove", container)).toBeNull();
      await click(mustField("review.agents.1.remove", container));
      await click(mustField("review.merge.remove", container));
      expect(roleOf(seen.recipe, "review").merge).toBeNull();
      expect(roleOf(seen.recipe, "review").agents).toHaveLength(1);
    });
  });

  describe("fields", () => {
    it("edits name, use-when, timeout and guidance", async () => {
      await mount();
      await setText(mustField<HTMLInputElement>("fix.label", container), "Address findings");
      await setText(mustField<HTMLTextAreaElement>("fix.use_when", container), "After a review asks for changes.");
      await setText(mustField<HTMLInputElement>("fix.timeout", container), "30");
      await setText(mustField<HTMLTextAreaElement>("guidance", container), "Be brief.");
      const fix = roleOf(seen.recipe, "fix");
      expect(fix.label).toBe("Address findings");
      expect(fix.use_when).toBe("After a review asks for changes.");
      expect(fix.timeout_minutes).toBe(30);
      expect(seen.recipe.guidance).toBe("Be brief.");
      await setText(mustField<HTMLInputElement>("fix.timeout", container), "");
      expect(roleOf(seen.recipe, "fix").timeout_minutes).toBeNull();
    });

    it("a merge-review role gets no extra reviewers and no merge step, only the fixed review level", async () => {
      const recipe = makeRecipe();
      recipe.roles.push(makeRole({ id: "merger", kind: "merge_review" }));
      await mount(recipe);
      expect(field("merger.agents.add", container)).toBeNull();
      expect(field("merger.merge.add", container)).toBeNull();
      expect(mustField("merger.permission", container).textContent).toBe("Review");
    });

    it("has a merge step only on review roles", async () => {
      await mount();
      expect(field("review.merge.add", container)).not.toBeNull();
      for (const id of ["lead", "implement-routine", "fix"]) {
        expect(field(`${id}.merge.add`, container), id).toBeNull();
      }
    });

    it("has no use-when for the lead, which the lead never picks", async () => {
      await mount();
      expect(field("lead.use_when", container)).toBeNull();
      expect(field("implement-routine.use_when", container)).not.toBeNull();
    });

    it("picks a permission level for an ordinary role, and offers the kind's default", async () => {
      await mount();
      const select = mustField<HTMLSelectElement>("implement-routine.permission", container);
      expect(optionValues(select)).toEqual(["", "readonly", "standard", "full"]);
      expect(select.options[0].textContent).toBe("Default (Full)");
      await setSelect(select, "readonly");
      expect(roleOf(seen.recipe, "implement-routine").permission).toBe("readonly");
      await setSelect(select, "");
      expect(roleOf(seen.recipe, "implement-routine").permission).toBe("");
    });

    it("shows a review role's level as fixed, says why, and never rewrites it", async () => {
      const recipe = makeRecipe();
      roleOf(recipe, "review").permission = "";
      await mount(recipe);
      const fixed = mustField("review.permission", container);
      expect(fixed.tagName).not.toBe("SELECT");
      expect(fixed.textContent).toBe("Review");
      expect(container.textContent).toContain("Reviewers always run at the review level");
      await setText(mustField<HTMLInputElement>("review.timeout", container), "15");
      expect(roleOf(seen.recipe, "review").permission).toBe("");
    });

    it("shows the lead's level as fixed at full access, with the reason and no select (D40)", async () => {
      await mount();
      const fixed = mustField("lead.permission", container);
      expect(fixed.tagName).not.toBe("SELECT");
      expect(fixed.textContent).toBe("Full access");
      expect(fixed.parentElement?.textContent).toContain("The lead always runs with full access");
      expect(field("lead.permission.fix", container)).toBeNull();
      expect(roleOf(seen.recipe, "lead").permission).toBe("full");
    });

    it("a lead stored at another level shows the backend's refusal and one click sets it to full", async () => {
      const recipe = makeRecipe();
      roleOf(recipe, "lead").permission = "standard";
      await mount(recipe);
      const block = () => mustField("lead.permission", container).parentElement!;
      expect(block().textContent).toContain("Role lead is the lead, which always runs with full access.");
      expect(seen.live?.ok).toBe(false);

      await click(mustField("lead.permission.fix", container));
      await settle();
      expect(roleOf(seen.recipe, "lead").permission).toBe("full");
      expect(block().querySelector('[role="alert"]')).toBeNull();
      expect(field("lead.permission.fix", container)).toBeNull();
      expect(seen.live?.ok).toBe(true);
    });

    it("leaves a lead with no level set as it is: unset already means full", async () => {
      const recipe = makeRecipe();
      roleOf(recipe, "lead").permission = "";
      await mount(recipe);
      expect(mustField("lead.permission", container).textContent).toBe("Full access");
      expect(field("lead.permission.fix", container)).toBeNull();
      expect(roleOf(seen.recipe, "lead").permission).toBe("");
    });

    it("adds roles with unique ids, removes them, and keeps the lead", async () => {
      await mount();
      expect(field("lead.remove", container)).toBeNull();
      await click(mustField("add-role", container));
      await click(mustField("add-role", container));
      const ids = seen.recipe.roles.map((r) => r.id);
      expect(ids.slice(-2)).toEqual(["implement", "implement-2"]);
      expect(new Set(ids).size).toBe(ids.length);
      await setSelect(mustField<HTMLSelectElement>("add-role.kind", container), "review");
      await click(mustField("add-role", container));
      expect(seen.recipe.roles.at(-1)).toMatchObject({ id: "review-2", kind: "review", label: "New review role" });
      await click(mustField("implement-2.remove", container));
      expect(seen.recipe.roles.map((r) => r.id)).not.toContain("implement-2");
    });
  });

  describe("prompt source", () => {
    it("switches between the default, a brief, a skill, a command and inline text, clearing the others and keeping append", async () => {
      await mount();
      const mode = () => mustField<HTMLSelectElement>("implement-routine.prompt.mode", container);
      const prompt = () => roleOf(seen.recipe, "implement-routine").prompt;
      expect(mode().value).toBe("builtin");
      expect(mustField<HTMLSelectElement>("implement-routine.prompt.builtin", container).value).toBe("worker");
      await setText(mustField<HTMLTextAreaElement>("implement-routine.prompt.append", container), "Run the tests.");

      await setSelect(mode(), "skill");
      expect(prompt()).toEqual({ skill: "", command: null, inline: null, builtin: null, append: "Run the tests." });
      expect(mode().value).toBe("skill");
      await setText(mustField<HTMLInputElement>("implement-routine.prompt.skill", container), "ship-it");
      expect(prompt().skill).toBe("ship-it");

      await setSelect(mode(), "command");
      expect(prompt()).toEqual({ skill: null, command: "", inline: null, builtin: null, append: "Run the tests." });
      await setText(mustField<HTMLInputElement>("implement-routine.prompt.command", container), "/review-pr");
      expect(prompt().command).toBe("/review-pr");

      await setSelect(mode(), "inline");
      await setText(mustField<HTMLTextAreaElement>("implement-routine.prompt.inline", container), "Do {{task_title}}.");
      expect(prompt()).toEqual({ skill: null, command: null, inline: "Do {{task_title}}.", builtin: null, append: "Run the tests." });

      await setSelect(mode(), "builtin");
      await setSelect(mustField<HTMLSelectElement>("implement-routine.prompt.builtin", container), "reviewer");
      expect(prompt().builtin).toBe("reviewer");
      expect(prompt().inline).toBeNull();

      await setSelect(mode(), "default");
      expect(prompt()).toEqual({ skill: null, command: null, inline: null, builtin: null, append: "Run the tests." });
      await setText(mustField<HTMLTextAreaElement>("implement-routine.prompt.append", container), "");
      expect(prompt().append).toBeNull();
    });

    it("suggests the repository's skills and commands from discovery, not Claudette's native ones, and the briefs core lists", async () => {
      await mount();
      expect(mocks.listSlashCommands).toHaveBeenCalledWith("/tmp/repo-1");
      expect(mocks.listFactoryBuiltinBriefs).toHaveBeenCalled();
      await setSelect(mustField<HTMLSelectElement>("fix.prompt.mode", container), "skill");
      const input = mustField<HTMLInputElement>("fix.prompt.skill", container);
      const list = container.querySelector(`datalist#${CSS.escape(input.getAttribute("list")!)}`)!;
      expect([...list.querySelectorAll("option")].map((o) => o.value)).toEqual(["review-pr", "ship-it"]);
      await setSelect(mustField<HTMLSelectElement>("fix.prompt.mode", container), "builtin");
      expect(optionValues(mustField<HTMLSelectElement>("fix.prompt.builtin", container))).toEqual(["", "lead", "worker", "reviewer"]);
    });

    it("keeps a built-in brief the list does not know instead of dropping it", async () => {
      const recipe = makeRecipe();
      roleOf(recipe, "fix").prompt.builtin = "retired-brief";
      await mount(recipe);
      expect(mustField<HTMLSelectElement>("fix.prompt.builtin", container).value).toBe("retired-brief");
    });
  });

  describe("issues sit beside the field they concern", () => {
    const issueFor = (el: HTMLElement) => el.closest("div")?.textContent ?? "";

    it("shows each backend issue by its field", async () => {
      const issues: RecipeIssue[] = [
        { issue: "zero_timeout", role: "fix" },
        { issue: "unknown_permission", role: "implement-routine", permission: "root" },
        { issue: "unknown_builtin", role: "fix", name: "nope" },
        { issue: "no_agents", role: "review" },
        { issue: "duplicate_role_id", role: "lead" },
        { issue: "no_lead_role" },
      ];
      mocks.validateFactoryRecipe.mockResolvedValue(issues);
      const recipe = makeRecipe();
      roleOf(recipe, "fix").prompt.builtin = "nope";
      await mount(recipe);
      expect(issueFor(mustField("fix.timeout", container))).toContain("has a timeout of 0 minutes");
      expect(issueFor(mustField("implement-routine.permission", container))).toContain("unknown permission: root");
      expect(container.querySelector('[data-prompt="fix.prompt"]')!.textContent).toContain("unknown built-in brief: nope");
      expect(container.querySelector('[data-role="lead"]')!.textContent).toContain("More than one role is named lead.");
      expect(container.querySelector('[data-role="review"]')!.textContent).toContain("Role review has no agents.");
      expect(container.querySelector('[data-testid="recipe-editor"] > [role="alert"]')!.textContent).toBe("The recipe has no lead role.");
      // Other roles' fields do not carry them.
      expect(container.querySelector('[data-role="implement-routine"]')!.textContent).not.toContain("timeout of 0");
    });

    it("says why a recipe whose Lua policy sets something it does not use can't be saved", async () => {
      mocks.validateFactoryRecipe.mockResolvedValue([
        { issue: "workflow_lua_unused", fields: ["guidance"], script_edited: true },
      ]);
      await mount(makeRecipe());
      expect(seen.live?.ok).toBe(false);
      const alert = container.querySelector('[data-testid="recipe-editor"] > [role="alert"]');
      expect(alert?.textContent).toContain("The Lua policy sets guidance, but this recipe's own are different");
    });

    it("shows an unknown skill or command the backend names at the prompt, or at the merge prompt", async () => {
      const problems: PromptProblem[] = [
        { role: "fix", field: "prompt", issue: "unknown_skill", name: "ghost" },
        { role: "review", field: "merge", issue: "unknown_command", name: "phantom" },
      ];
      mocks.checkFactoryRecipePrompts.mockResolvedValue(problems);
      const recipe = makeRecipe();
      const review = roleOf(recipe, "review");
      review.agents = [review.agents[0], review.agents[0]];
      review.merge = { agent: { backend_id: null, model: null, effort: null }, prompt: { skill: null, command: "phantom", inline: null, builtin: null, append: null } };
      await mount(recipe);
      expect(container.querySelector('[data-role="fix"]')!.textContent).toContain("Role fix uses the skill ghost, which this project does not have.");
      expect(container.querySelector('[data-prompt="review.merge.prompt"]')!.textContent).toContain("Role review uses the command phantom");
      expect(container.querySelector('[data-prompt="review.prompt"]')!.textContent).not.toContain("phantom");
      expect(seen.live?.ok).toBe(false);
      expect(mocks.checkFactoryRecipePrompts).toHaveBeenLastCalledWith(seen.recipe, "repo-1");
    });
  });

  describe("preview", () => {
    it("renders what the backend returns for this role, with warnings for unknown variables", async () => {
      mocks.previewFactoryPrompt.mockResolvedValue({ text: "You are the fix agent.\n\nTask: Add a retry", unknown_vars: ["nope", "also"] });
      await mount();
      await click(mustField("fix.prompt.preview", container));
      await flush();
      expect(mocks.previewFactoryPrompt).toHaveBeenCalledWith(seen.recipe, "fix", false, "repo-1", "f1");
      expect(mustField("preview.text", container).textContent).toBe("You are the fix agent.\n\nTask: Add a retry");
      expect(text()).toContain("Not variables, left as written: nope, also");
    });

    it("previews the merge prompt of a review role separately", async () => {
      mocks.previewFactoryPrompt.mockResolvedValue({ text: "merge text", unknown_vars: [] });
      const recipe = makeRecipe();
      roleOf(recipe, "review").merge = { agent: { backend_id: null, model: null, effort: null }, prompt: { skill: null, command: null, inline: null, builtin: null, append: null } };
      await mount(recipe);
      await click(mustField("review.merge.prompt.preview", container));
      await flush();
      expect(mocks.previewFactoryPrompt).toHaveBeenCalledWith(seen.recipe, "review", true, "repo-1", "f1");
      expect(mustField("preview.text", container).textContent).toBe("merge text");
      expect(text()).not.toContain("Not variables");
    });

    it("shows the command's error, and drops a preview once the recipe is edited", async () => {
      mocks.previewFactoryPrompt.mockRejectedValueOnce({ code: "prompt_invalid", message: 'unknown skill "ghost"' });
      await mount();
      await click(mustField("fix.prompt.preview", container));
      await flush();
      expect(text()).toContain('The prompt could not be rendered: unknown skill "ghost"');

      mocks.previewFactoryPrompt.mockResolvedValueOnce({ text: "fine", unknown_vars: [] });
      await click(mustField("fix.prompt.preview", container));
      await flush();
      expect(field("preview.text", container)?.textContent).toBe("fine");
      await setText(mustField<HTMLTextAreaElement>("guidance", container), "changed");
      expect(field("preview.text", container)).toBeNull();
    });
  });

  it("refuses edits when read-only", async () => {
    const recipe = makeRecipe();
    roleOf(recipe, "lead").permission = "standard";
    useAppStore.setState({ agentBackends: [codex()], alternativeBackendsEnabled: true, codexEnabled: true });
    await mount(recipe, true);
    const fieldset = container.querySelector("fieldset")!;
    expect(fieldset.disabled).toBe(true);
    // The one-step actions sit inside the disabled fieldset, which is what stops a
    // read-only recipe being changed through them (the browser disables its controls).
    for (const name of ["review.agents.add_each", "lead.permission.fix"]) {
      expect(fieldset.contains(mustField(name, container)), name).toBe(true);
    }
  });
});
