import { describe, expect, it } from "vitest";
import type { DeliveryMode, Recipe, SetupIssue } from "../../../types/factory";
import {
  NO_PERMISSIONS,
  type DraftTask,
  askBefore,
  askBeforeKey,
  blankTask,
  buildSetupInput,
  draftFromProposed,
  firstBlockedStep,
  moveTask,
  removeTask,
  stepOfField,
  toNewTasks,
} from "./setupModel";

const RECIPE: Recipe = { roles: [], guidance: "" };
const form = (over: Partial<Parameters<typeof buildSetupInput>[0]> = {}) => ({
  repositoryId: "r1",
  name: " Ship ",
  goal: " Go ",
  tasks: [] as DraftTask[],
  workers: null,
  defaultWorkers: 3,
  budget: "",
  deliveryMode: "per_task_pr" as DeliveryMode,
  integrationBranch: "",
  permissions: NO_PERMISSIONS,
  recipe: RECIPE,
  ...over,
});

describe("buildSetupInput", () => {
  it("sends the old modal's shape: no start, proposal or chat unless they apply", () => {
    const built = buildSetupInput(form(), true);
    expect(built).toEqual({
      ok: true,
      input: {
        repository_id: "r1",
        name: "Ship",
        goal: "Go",
        recipe: RECIPE,
        max_workers: 3,
        budget_usd: null,
        permissions: NO_PERMISSIONS,
        tasks: [],
        delivery_mode: "per_task_pr",
      },
    });
  });

  it("sends integration_branch delivery options, trimming blank names to null and omitting branch in per_task_pr", () => {
    const custom = buildSetupInput(
      form({ deliveryMode: "integration_branch", integrationBranch: "  feat/release  " }),
      true,
    );
    expect(custom.ok && custom.input).toMatchObject({
      delivery_mode: "integration_branch",
      integration_branch: "feat/release",
    });

    const autoNamed = buildSetupInput(
      form({ deliveryMode: "integration_branch", integrationBranch: "   " }),
      true,
    );
    expect(autoNamed.ok && autoNamed.input).toMatchObject({
      delivery_mode: "integration_branch",
      integration_branch: null,
    });

    const perTask = buildSetupInput(
      form({ deliveryMode: "per_task_pr", integrationBranch: "feat/stale" }),
      true,
    );
    expect(perTask.ok && perTask.input.delivery_mode).toBe("per_task_pr");
    expect(perTask.ok && perTask.input).not.toHaveProperty("integration_branch");
  });

  it("a draft is start:false; ids ride along when set", () => {
    const built = buildSetupInput(form({ proposalId: "p", sourceChatSessionId: "c" }), false);
    expect(built.ok && built.input).toMatchObject({ start: false, proposal_id: "p", source_chat_session_id: "c" });
  });

  it("passes numbers through for core to judge, and refuses only what is not a number", () => {
    expect(buildSetupInput(form({ workers: "0", budget: "-4" }), true)).toMatchObject({
      ok: true,
      input: { max_workers: 0, budget_usd: -4 },
    });
    expect(buildSetupInput(form({ workers: "2.5" }), true)).toEqual({ ok: false, field: "max_workers" });
    expect(buildSetupInput(form({ workers: "" }), true)).toEqual({ ok: false, field: "max_workers" });
    expect(buildSetupInput(form({ budget: "abc" }), true)).toEqual({ ok: false, field: "budget_usd" });
  });

  it("drops rows with no title and the dependencies on them", () => {
    const a = blankTask("A");
    const blank = blankTask("  ");
    const c = { ...blankTask("C"), after: [blank.key, a.key] };
    const built = buildSetupInput(form({ tasks: [a, blank, c] }), true);
    expect(built.ok && built.input.tasks.map((t) => [t.title, t.depends_on_index])).toEqual([
      ["A", undefined],
      ["C", [0]],
    ]);
  });
});

describe("plan editing", () => {
  it("proposal dependencies become keys; out-of-range positions are dropped", () => {
    const rows = draftFromProposed([
      { title: "A", spec: "", acceptance: [], risk: null, depends_on: [], hot_files: [] },
      { title: "B", spec: "", acceptance: [], risk: "risky", depends_on: [0, 7], hot_files: [] },
    ]);
    expect(rows[1].after).toEqual([rows[0].key]);
    expect(toNewTasks(rows)[1]).toMatchObject({ risk: "risky", depends_on_index: [0] });
  });

  it("handles missing optional lists and preserves out_of_scope and role pins", () => {
    const rows = draftFromProposed([
      {
        title: "Schema",
        spec: "Migrate",
        risk: "risky",
        out_of_scope: "No UI",
        implement_role: "implement-risky",
        review_role: "review",
      },
      {
        title: "API",
        spec: "Endpoints",
        risk: null,
        depends_on: [0],
      },
    ]);
    expect(rows[0].acceptance).toEqual([]);
    expect(rows[0].hotFiles).toEqual([]);
    expect(rows[0].after).toEqual([]);
    expect(rows[1].after).toEqual([rows[0].key]);
    expect(toNewTasks(rows)).toEqual([
      expect.objectContaining({
        title: "Schema",
        out_of_scope: "No UI",
        implement_role: "implement-risky",
        review_role: "review",
      }),
      expect.objectContaining({
        title: "API",
        out_of_scope: "",
        depends_on_index: [0],
      }),
    ]);
  });

  it("reordering moves positions but keeps who waits for whom; removing drops the dependency", () => {
    const a = blankTask("A");
    const b = { ...blankTask("B"), after: [a.key] };
    const moved = moveTask([a, b], 0, 1);
    expect(toNewTasks(moved)[0]).toMatchObject({ title: "B", depends_on_index: [1] });
    expect(moveTask([a, b], 0, -1).map((t) => t.title)).toEqual(["A", "B"]);
    expect(removeTask([a, b], a.key)[0].after).toEqual([]);
  });
});

describe("steps and issues", () => {
  it("maps core fields to steps", () => {
    expect(stepOfField("name")).toBe("goal");
    expect(stepOfField("source_chat_session_id")).toBe("goal");
    expect(stepOfField("proposal_id")).toBe("goal");
    expect(stepOfField("tasks[1].depends_on_index")).toBe("plan");
    expect(stepOfField("tasks")).toBe("plan");
    expect(stepOfField("max_workers")).toBe("guardrails");
    expect(stepOfField("budget_usd")).toBe("guardrails");
    expect(stepOfField("integration_branch")).toBe("guardrails");
    expect(stepOfField("delivery_mode")).toBe("guardrails");
  });

  it("holds at the first step up to the current one that has an issue", () => {
    const issues: SetupIssue[] = [
      { field: "max_workers", message: "x" },
      { field: "tasks[0]", message: "y" },
    ];
    expect(firstBlockedStep(issues, "goal")).toBeNull();
    expect(firstBlockedStep(issues, "plan")).toBe("plan");
    expect(firstBlockedStep(issues, "guardrails")).toBe("plan");
  });

  it("lists what the lead will ask before from the permissions; risky always", () => {
    expect(askBefore(NO_PERMISSIONS)).toEqual(["merging", "mark_ready", "risky"]);
    expect(askBefore({ ...NO_PERMISSIONS, merge_after_approval: true, mark_ready: true })).toEqual(["risky"]);
    expect(askBeforeKey("merging", "per_task_pr")).toBe("plan.ask_merging");
    expect(askBeforeKey("mark_ready", "per_task_pr")).toBe("plan.ask_mark_ready");
    expect(askBeforeKey("merging", "integration_branch")).toBe("plan.ask_merging_integration");
    expect(askBeforeKey("mark_ready", "integration_branch")).toBe("plan.ask_mark_ready_integration");
    expect(askBeforeKey("risky", "integration_branch")).toBe("plan.ask_risky");
  });
});
