import { describe, expect, it } from "vitest";
import { readableName, stepTitle, workflowTitle } from "./readableName";

describe("readableName", () => {
  it.each([
    ["fix-findings", "Fix findings"],
    ["approve_plan", "Approve plan"],
    ["plan-to_pr", "Plan to pr"],
    ["open_PR", "Open PR"],
    ["done", "Done"],
    ["a--b", "A b"],
    ["-lead-", "Lead"],
    ["step.2", "Step.2"],
    ["émigré_step", "Émigré step"],
    ["__", ""],
    ["", ""],
  ])("%j reads as %j", (id, name) => {
    expect(readableName(id)).toBe(name);
  });
});

describe("titles", () => {
  it("uses the title, then the id, then the step's type", () => {
    expect(workflowTitle({ id: "plan-to-pr", title: "Plan to PR" })).toBe("Plan to PR");
    expect(workflowTitle({ id: "plan-to-pr" })).toBe("Plan to pr");
    expect(stepTitle("open_pr", { type: "scm", title: "Open it" })).toBe("Open it");
    expect(stepTitle("open_pr", { type: "scm", title: null })).toBe("Open pr");
    expect(stepTitle("_", { type: "agents" })).toBe("Agents");
  });
});
