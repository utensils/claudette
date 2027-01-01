import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { answerNeedsText, answerWord } from "./answerWords";

const t = i18n.getFixedT("en", "workflows");

const definition: WorkflowDefinition = {
  version: 1,
  id: "w",
  start: "build",
  defaults: { failed: { retry: 1, then: "ask_owner" } },
  steps: {
    build: { type: "agents", stage: "in_flight", use: ["b"], on: { completed: "ship" } },
    ship: {
      type: "gate",
      stage: "awaiting_approval",
      on: { approve: "pr", request_changes: "build", "hand-over": "done" },
    },
    pr: { type: "scm", stage: "awaiting_approval", action: "create_pull_request", on: { created: "done" } },
    done: { type: "end", stage: "done" },
  },
};
const hints = { definition, stepId: "ship" };

describe("answerWord", () => {
  it("says what approving does here", () => {
    expect(answerWord(t, "approve")).toBe("Approve");
    expect(answerWord(t, "approve", hints)).toBe("Approve and open PR");
    expect(answerWord(t, "approve", { ...hints, missing: true })).toBe("Run the missing checks");
  });

  it("calls it changing the plan only where there is a plan", () => {
    const planned = (report: "plan" | "text") => {
      const steps = {
        ...definition.steps,
        build: { type: "agents" as const, stage: "in_flight" as const, use: ["b"], report, on: {} },
        ship: { type: "gate" as const, stage: "in_flight" as const, on: { revise: "build" } },
      };
      return answerWord(t, "revise", { definition: { ...definition, steps }, stepId: "ship" });
    };
    expect(planned("plan")).toBe("Change the plan");
    expect(planned("text")).toBe("Ask for changes");
  });

  it("names an answer the workflow made up by its name", () => {
    expect(answerWord(t, "hand-over", hints)).toBe("Hand over");
  });
});

describe("answerNeedsText", () => {
  it("asks for words only when bots work again because of the answer", () => {
    expect(answerNeedsText(definition, "ship", "request_changes")).toBe(true);
    expect(answerNeedsText(definition, "ship", "approve")).toBe(false);
    expect(answerNeedsText(definition, "ship", "hand-over")).toBe(false);
    expect(answerNeedsText(definition, null, "retry")).toBe(false);
  });
});
