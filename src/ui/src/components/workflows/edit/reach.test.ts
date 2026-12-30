import { describe, expect, it } from "vitest";
import type { WorkflowDefinition, WorkflowStep } from "../../../types/workflowDefinitions";
import { evidenceBefore, stepsBefore } from "./reach";

const check = (on: Record<string, string> = {}): WorkflowStep => ({
  type: "command",
  stage: "in_flight",
  run: ["x"],
  needs_approval: false,
  on,
});
const gate: WorkflowStep = { type: "gate", stage: "awaiting_approval", on: { approve: "after" } };
const flow = (steps: Record<string, WorkflowStep>, then = "ask_owner"): WorkflowDefinition => ({
  version: 1,
  id: "w",
  start: "first",
  defaults: { failed: { retry: 1, then } },
  steps,
});

describe("what can run before a gate", () => {
  it("leaves out what can only follow it", () => {
    const def = flow({ first: check({ passed: "gate" }), gate, after: check({ passed: "gate" }) });
    expect(stepsBefore(def, "gate")).toEqual(["first"]);
  });

  it("takes in what only a failure leads to", () => {
    const def = flow({ first: check({ passed: "gate" }), rescue: check({ passed: "gate" }), gate }, "rescue");
    expect(evidenceBefore(def, "gate")).toEqual(["first", "rescue"]);
  });

  it("takes in what only a used-up limit leads to", () => {
    const bot = (max_rounds?: number): WorkflowStep => ({
      type: "agents",
      stage: "in_flight",
      use: ["a"],
      report: "findings",
      max_rounds,
      exhausted: "late",
      on: { clean: "gate" },
    });
    const steps = { first: bot(2), late: check({ passed: "gate" }), gate };
    expect(evidenceBefore(flow(steps), "gate")).toEqual(["first", "late"]);
    // With no limit, `exhausted` leads nowhere.
    expect(evidenceBefore(flow({ ...steps, first: bot() }), "gate")).toEqual(["first"]);
  });
});
