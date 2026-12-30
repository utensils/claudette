import { describe, expect, it } from "vitest";
import {
  defaultStepForType,
  formatWorkflowError,
  orderedStepNames,
  starterWorkflow,
  stepSummary,
  uniqueWorkflowId,
} from "./workflowModel";

describe("workflowModel", () => {
  it("orders steps in BFS traversal order from start", () => {
    const def = starterWorkflow([]);
    def.steps = {
      z_end: { type: "end", stage: "done" },
      b_gate: { type: "gate", stage: "awaiting_approval", on: { approve: "z_end" } },
      a_start: {
        type: "agents",
        stage: "in_review",
        use: ["reviewer"],
        access: "read",
        report: "findings",
        on: { clean: "b_gate" },
      },
      orphan: { type: "end", stage: "backlog" },
    };
    def.start = "a_start";

    expect(orderedStepNames(def)).toEqual(["a_start", "b_gate", "z_end", "orphan"]);
  });

  it("generates unique workflow ids case-insensitively", () => {
    expect(uniqueWorkflowId("plan-to-pr", ["plan-to-pr"])).toBe("plan-to-pr-copy");
    expect(uniqueWorkflowId("plan-to-pr", ["PLAN-TO-PR", "plan-to-pr-copy"])).toBe(
      "plan-to-pr-copy-2",
    );
  });

  it("summarizes each step type and formats errors clearly", () => {
    expect(stepSummary(defaultStepForType("agents"))).toContain("@reviewer");
    expect(stepSummary(defaultStepForType("command"))).toBe("make check");
    expect(stepSummary(defaultStepForType("scm"))).toBe("create_pull_request");
    expect(stepSummary(defaultStepForType("end"))).toContain("done");

    expect(
      formatWorkflowError({
        code: "unknown_target",
        step: "review",
        outcome: "clean",
        target: "missing",
      }),
    ).toContain('unknown step "missing"');
    expect(
      formatWorkflowError({ code: "bad_text", field: "title", problem: "too_long", max: 80 }),
    ).toBe("title is longer than 80 characters");
    expect(
      formatWorkflowError({ code: "bad_text", step: "plan", field: "title", problem: "blank" }),
    ).toBe('Step "plan": title is empty; leave it out instead');
  });
});
