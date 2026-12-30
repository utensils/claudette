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
  describeFactoryReviewLoop: vi.fn(),
  writeText: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.writeText }));

import { useAppStore } from "../../../stores/useAppStore";
import type { Recipe, RecipeIssue, ReviewLoop } from "../../../types/factory";
import type { DescribedReviewLoop } from "../../../types/factoryRecipe";
import { ReviewLoopEditor } from "./ReviewLoopEditor";
import { RecipeEditor } from "./RecipeEditor";
import { answerQuestions, applyReviewSetup, defaultReviewLoop, setupFromPatch } from "./recipeModel";
import { useRecipeIssues, type RecipeIssues } from "./useRecipeIssues";
import { click, fakeValidate, field, flush, makeRecipe, mustField, roleOf, setSelect, setText, settle } from "./recipeTestKit";

const seen: { recipe: Recipe; live: RecipeIssues | null } = { recipe: makeRecipe(), live: null };
let extraIssues: RecipeIssue[] = [];

function Harness({ initial }: { initial: Recipe }) {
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
    />
  );
}

let root: Root;
let container: HTMLElement;

async function mount(initial: Recipe = makeRecipe()) {
  await act(async () => {
    root.render(<Harness initial={initial} />);
  });
  await settle();
}

const review = () => roleOf(seen.recipe, "review");
const loop = (): ReviewLoop => review().review_loop!;

/** Click the radio of a segmented control inside `data-field` whose label contains `label`. */
async function pick(fieldName: string, label: string) {
  const group = mustField(fieldName, container);
  const radio = [...group.querySelectorAll<HTMLElement>('[role="radio"]')].find((r) => r.textContent?.includes(label));
  if (!radio) throw new Error(`no option ${label} in ${fieldName}`);
  await click(radio);
}

const sentence = "Use codex and claude, loop twice.";

function described(over: Partial<DescribedReviewLoop> = {}): DescribedReviewLoop {
  return {
    review: {},
    understood: [{ topic: "reviewers", text: "Reviewers: Codex and Claude Code." }],
    open_questions: [
      { field: "rereview", text: "Later rounds review:", options: ["delta", "full"], default: "delta" },
    ],
    added: [{ topic: "stop_early", text: "Stop early and ask if the fixes grow bigger than the change." }],
    issues: [],
    patch: {
      agents: [
        { backend_id: "codex", model: null, effort: null, prompt: { skill: null, command: null, inline: null, builtin: "reviewer", append: null } },
        { backend_id: "anthropic", model: null, effort: null },
      ],
      merge_agent: { backend_id: "anthropic", model: null, effort: null },
      merge_prompt: null,
      review_loop: { ...defaultReviewLoop(), auto_rounds: 2, described_as: sentence },
    },
    ...over,
  };
}

describe("review loop editor", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    extraIssues = [];
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe) => [...fakeValidate(r), ...extraIssues]);
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue(["lead", "worker", "reviewer"]);
    mocks.listSlashCommands.mockResolvedValue([{ name: "security-review", description: "", source: "user" }]);
    mocks.writeText.mockResolvedValue(undefined);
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

  describe("reviewers", () => {
    it("adds and removes a reviewer", async () => {
      await mount();
      await click(mustField("review.agents.add", container));
      expect(review().agents).toHaveLength(2);
      await click(mustField("review.agents.1.remove", container));
      expect(review().agents).toHaveLength(1);
    });

    it("switches a reviewer's prompt source and back to 'same as role' without leaving a prompt", async () => {
      await mount();
      const mode = () => mustField<HTMLSelectElement>("review.agents.0.prompt.mode", container);
      expect(mode().selectedOptions[0].textContent).toBe("Same as role");
      expect("prompt" in review().agents[0]).toBe(false);
      await setSelect(mode(), "command");
      await setText(mustField<HTMLInputElement>("review.agents.0.prompt.command", container), "security-review");
      expect(review().agents[0].prompt).toMatchObject({ command: "security-review", builtin: null });
      await setSelect(mode(), "builtin");
      await setSelect(mustField<HTMLSelectElement>("review.agents.0.prompt.builtin", container), "reviewer");
      expect(review().agents[0].prompt).toMatchObject({ builtin: "reviewer", command: null });
      await setSelect(mode(), "default");
      expect("prompt" in review().agents[0]).toBe(false);
    });

    it("keeps a reviewer's own prompt when its model changes", async () => {
      await mount();
      await setSelect(mustField<HTMLSelectElement>("review.agents.0.prompt.mode", container), "skill");
      await setText(mustField<HTMLInputElement>("review.agents.0.prompt.skill", container), "pr-review");
      await setSelect(mustField<HTMLSelectElement>("review.agents.0.model", container), "anthropic::opus");
      expect(review().agents[0]).toMatchObject({ model: "opus", prompt: { skill: "pr-review" } });
    });

    it("shows a reviewer's unknown-command issue under that reviewer", async () => {
      extraIssues = [{ issue: "unknown_reviewer_command", role: "review", reviewer: 0, name: "nope" }];
      await mount();
      const row = container.querySelector('[data-reviewer="0"]')!;
      expect(row.textContent).toContain("reviewer 1");
      expect(row.textContent).toContain("nope");
    });
  });

  describe("the loop", () => {
    it("starts off, saying what off means, and the controls are disabled", async () => {
      await mount();
      expect(review().review_loop).toBeUndefined();
      const sw = container.querySelector<HTMLElement>('[role="switch"]')!;
      expect(sw.getAttribute("aria-checked")).toBe("false");
      expect(container.textContent).toContain("one review round and one fix round");
      expect(mustField<HTMLFieldSetElement>("review.loop", container).disabled).toBe(true);
    });

    it("the switch turns the whole object on with core's defaults and off again", async () => {
      await mount();
      const before = JSON.stringify(seen.recipe);
      await click(container.querySelector<HTMLElement>('[role="switch"]')!);
      expect(loop()).toEqual(defaultReviewLoop());
      await click(container.querySelector<HTMLElement>('[role="switch"]')!);
      expect("review_loop" in review()).toBe(false);
      expect(JSON.stringify(seen.recipe)).toBe(before);
    });

    it("every control edits the object", async () => {
      await mount();
      await click(container.querySelector<HTMLElement>('[role="switch"]')!);
      await click(mustField("review.loop.rounds.inc", container));
      await click(mustField("review.loop.rounds.inc", container));
      expect(loop().auto_rounds).toBe(3);
      await click(mustField("review.loop.rounds.dec", container));
      expect(loop().auto_rounds).toBe(2);
      await pick("review.loop.then", "Stop and ask once");
      expect(loop().then).toBe("stop");
      await pick("review.loop.blocking", "Any finding");
      expect(loop().blocking).toEqual(["P0", "P1", "P2", "P3"]);
      await pick("review.loop.rereview", "Whole branch");
      expect(loop().rereview).toBe("full");
      await pick("review.loop.applies_to", "Risky tasks only");
      expect(loop().applies_to).toBe("risky_only");
      await pick("review.loop.fix", "A fresh Address-findings run");
      expect(loop().fix).toBe("fresh");
      await click(mustField("review.loop.stop.preexisting_p0", container));
      expect(loop().stop_early).toEqual(["fix_outgrows_change", "findings_on_fix_code"]);
    });

    it("keeps a value a newer app wrote, as written", async () => {
      const odd = { ...defaultReviewLoop(), then: "later" as ReviewLoop["then"], stop_early: ["fix_outgrows_change", "grows"] as ReviewLoop["stop_early"] };
      let recipe = makeRecipe();
      recipe = { ...recipe, roles: recipe.roles.map((r) => (r.id === "review" ? { ...r, review_loop: odd } : r)) };
      await mount(recipe);
      expect(mustField("review.loop.unknown", container).textContent).toContain("later");
      await click(mustField("review.loop.rounds.inc", container));
      expect(loop()).toMatchObject({ auto_rounds: 2, then: "later", stop_early: ["fix_outgrows_change", "grows"] });
    });

    it("is reusable on its own, with a value and onChange", async () => {
      const onChange = vi.fn();
      await act(async () => {
        root.render(<ReviewLoopEditor value={defaultReviewLoop()} onChange={onChange} field="task.loop" />);
      });
      await click(mustField("task.loop.rounds.inc", container));
      expect(onChange).toHaveBeenCalledWith({ ...defaultReviewLoop(), auto_rounds: 2 });
    });
  });

  describe("describe it", () => {
    const readIt = async () => {
      await setText(mustField<HTMLTextAreaElement>("review.describe.text", container), sentence);
      await click(mustField("review.describe.read", container));
      await flush();
    };

    it("reads the sentence, shows what it understood, and changes nothing until Apply", async () => {
      mocks.describeFactoryReviewLoop.mockResolvedValue(described());
      await mount();
      const before = JSON.stringify(seen.recipe);
      await readIt();
      expect(mocks.describeFactoryReviewLoop).toHaveBeenCalledWith(
        sentence,
        expect.objectContaining({ backends: expect.any(Array) }),
        "repo-1",
      );
      const result = mustField("review.describe.result", container);
      expect(result.textContent).toContain("Reviewers: Codex and Claude Code.");
      expect(mustField("review.describe.added", container).textContent).toContain("Added from your project's review rules");
      expect(JSON.stringify(seen.recipe)).toBe(before);
    });

    it("applies the result to the draft, keeping the words, and answers update the pending loop", async () => {
      mocks.describeFactoryReviewLoop.mockResolvedValue(described());
      await mount();
      await readIt();
      // The default is preselected; choose the other option.
      const question = mustField("review.describe.question.rereview", container);
      const selected = () => question.querySelector('[aria-checked="true"]')!.textContent;
      expect(selected()).toBe("Only the fixes");
      await pick("review.describe.question.rereview", "Whole branch");
      expect(selected()).toBe("Whole branch");
      await click(mustField("review.describe.apply", container));
      expect(review().agents.map((a) => a.backend_id)).toEqual(["codex", "anthropic"]);
      expect(review().merge?.agent.backend_id).toBe("anthropic");
      expect(loop()).toMatchObject({ auto_rounds: 2, rereview: "full", described_as: sentence });
      expect(mustField("review.loop.described", container).textContent).toBe(`Described as: ${sentence}`);
      expect(field("review.describe.result", container)).toBeNull();
    });

    it("applies through the same function the controls use: the draft is what applyReviewSetup makes of the patch", async () => {
      const result = described();
      mocks.describeFactoryReviewLoop.mockResolvedValue(result);
      await mount();
      await readIt();
      await click(mustField("review.describe.apply", container));
      expect(seen.recipe).toEqual(applyReviewSetup(makeRecipe(), setupFromPatch(answerQuestions(result.patch!, { rereview: "delta" }))));
    });

    it("shows the reader's issues inline and offers no Apply when there is no patch", async () => {
      mocks.describeFactoryReviewLoop.mockResolvedValue(
        described({
          understood: [],
          open_questions: [],
          added: [],
          patch: null,
          issues: [
            { issue: "unknown_agent_name", name: "gemini" },
            { issue: "unknown_key", path: "review", key: "colour" },
          ],
        }),
      );
      await mount();
      const before = JSON.stringify(seen.recipe);
      await readIt();
      expect(mustField("review.describe.issue", container).textContent).toContain("gemini");
      expect(mustField("review.describe.warning", container).textContent).toContain("colour");
      expect(mustField<HTMLButtonElement>("review.describe.apply", container).disabled).toBe(true);
      expect(JSON.stringify(seen.recipe)).toBe(before);
    });

    it("says nothing was understood", async () => {
      mocks.describeFactoryReviewLoop.mockResolvedValue(
        described({ understood: [], open_questions: [], added: [], patch: null, issues: [{ issue: "nothing_understood" }] }),
      );
      await mount();
      await readIt();
      expect(mustField("review.describe.issue", container).textContent).toContain("Nothing in that describes a review");
    });

    it("reports a reader that fails", async () => {
      mocks.describeFactoryReviewLoop.mockRejectedValue({ code: "invalid", message: "boom" });
      await mount();
      await readIt();
      expect(mustField("review.describe.error", container).textContent).toContain("boom");
    });
  });

  describe("validation", () => {
    it("shows a loop error as a blocker", async () => {
      extraIssues = [{ issue: "auto_rounds_out_of_range", role: "review", value: 99 }];
      await mount();
      expect(container.textContent).toContain("between 1 and 10");
      expect(seen.live?.ok).toBe(false);
    });

    it("shows a loop warning without blocking Save", async () => {
      extraIssues = [{ issue: "fix_without_loop", role: "review" }];
      await mount();
      expect(mustField("review.loop.warning", container).textContent).toContain("Turn the loop on");
      expect(seen.live?.ok).toBe(true);
    });

    it("an unknown key is a warning at the top, not a blocker", async () => {
      extraIssues = [{ issue: "unknown_key", path: "review", key: "colour" }];
      await mount();
      expect(mustField("recipe.warning", container).textContent).toContain("colour");
      expect(seen.live?.ok).toBe(true);
    });
  });

  describe("copy as .claudette.json", () => {
    it("copies the review block in the shorthand shape", async () => {
      await mount();
      await click(container.querySelector<HTMLElement>('[role="switch"]')!);
      await click(mustField("review.copy", container));
      const written = JSON.parse(mocks.writeText.mock.calls[0][0] as string);
      expect(written.factory.review.loop).toMatchObject({ auto_rounds: 1, then: "ask_each_round" });
      expect(written.factory.review.fix).toBe("same_session");
    });
  });
});

describe("describe it, stale answers", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    extraIssues = [];
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe) => fakeValidate(r));
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue(["reviewer"]);
    mocks.listSlashCommands.mockResolvedValue([]);
    useAppStore.setState({ repositories: [{ id: "repo-1", name: "Repo", path: "/tmp/repo-1" }] as never, agentBackends: [] });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("drops A's result when the text changed to B while A was being read", async () => {
    let resolveA!: (d: DescribedReviewLoop) => void;
    mocks.describeFactoryReviewLoop.mockReturnValueOnce(new Promise((r) => (resolveA = r)));
    await mount();
    const before = JSON.stringify(seen.recipe);
    await setText(mustField<HTMLTextAreaElement>("review.describe.text", container), "A");
    await click(mustField("review.describe.read", container));
    await setText(mustField<HTMLTextAreaElement>("review.describe.text", container), "B");
    await act(async () => resolveA(described()));
    expect(field("review.describe.result", container)).toBeNull();
    expect(field("review.describe.apply", container)).toBeNull();
    expect(JSON.stringify(seen.recipe)).toBe(before);
  });

  it("drops A's error when the text changed to B while A was being read", async () => {
    let rejectA!: (e: unknown) => void;
    mocks.describeFactoryReviewLoop.mockReturnValueOnce(new Promise((_, r) => (rejectA = r)));
    await mount();
    await setText(mustField<HTMLTextAreaElement>("review.describe.text", container), "A");
    await click(mustField("review.describe.read", container));
    await setText(mustField<HTMLTextAreaElement>("review.describe.text", container), "B");
    await act(async () => rejectA({ message: "boom from A" }));
    expect(field("review.describe.error", container)).toBeNull();
    expect(container.textContent).not.toContain("boom from A");
  });
});
