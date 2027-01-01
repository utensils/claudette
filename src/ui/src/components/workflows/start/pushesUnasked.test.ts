import { describe, expect, it } from "vitest";
import type { WorkflowDefinition, WorkflowStep } from "../../../types/workflowDefinitions";
import { DEFINITION } from "../run/fixtures";
import { pushesUnasked } from "./startModel";

const steps = DEFINITION.steps as Record<string, WorkflowStep>;
const unasked = { ...steps.open_pr, needs_approval: false } as WorkflowStep;

/** `DEFINITION` with other steps in place of some. */
const changed = (over: Record<string, WorkflowStep>): WorkflowDefinition => ({
  ...DEFINITION,
  steps: { ...steps, ...over },
});

describe("pushesUnasked", () => {
  it("is not so for a step that needs an approval", () => {
    expect(pushesUnasked(DEFINITION)).toBe(false);
  });

  it("is not so for such a step even with no gate before it", () => {
    const checks = { ...steps.checks, on: { passed: "open_pr", failed: "fix" } } as WorkflowStep;
    expect(pushesUnasked(changed({ checks }))).toBe(false);
  });

  it("is not so where a gate that approves the change stands before the step", () => {
    expect(pushesUnasked(changed({ open_pr: unasked }))).toBe(false);
  });

  it("is so where a way leads to the step past no such gate", () => {
    const checks = { ...steps.checks, on: { passed: "open_pr", failed: "fix" } } as WorkflowStep;
    expect(pushesUnasked(changed({ open_pr: unasked, checks }))).toBe(true);
  });

  it("is so when only a plan was approved", () => {
    const build = { ...steps.build, on: { completed: "open_pr" } } as WorkflowStep;
    expect(pushesUnasked(changed({ open_pr: unasked, build }))).toBe(true);
  });
});
