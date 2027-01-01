import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import type { WorkflowRunProblem } from "../../../types/workflowRuns";
import { run } from "../../chat/bots/fixtures";
import { atPlanGate, DEFINITION, LATER, AT, stepState, visit } from "./fixtures";
import { endText, exitOf, findingsOfVisit, lineKey, problemText, pushNote, roundText, takenLines, visitStatus, secondsBetween } from "./runModel";
import { runPhase } from "./runStateText";

const t = i18n.getFixedT("en", "workflowRun");

describe("runPhase", () => {
  it.each([
    [{ status: "pending" }, "starting"],
    [{ status: "running" }, "working"],
    [{ status: "running", waiting_for: "chat:c" }, "waiting"],
    [{ status: "running", waiting_for: "bot:c" }, "waiting"],
    [{ status: "running", waiting_for: "remote_control:c" }, "waiting"],
    [{ status: "needs_owner" }, "needs_you"],
    [{ status: "done" }, "done"],
    [{ status: "stopped" }, "stopped"],
    [{ status: "failed" }, "failed"],
  ] as const)("reads %o", (over, phase) => {
    expect(runPhase(run(over))).toBe(phase);
  });

  it("calls a workflow that ended itself at a stopping end stopped", () => {
    const ended = atPlanGate({ status: "done", history: [visit(1, "stopped")] });
    expect(runPhase(ended)).toBe("stopped");
    expect(runPhase({ ...ended, history: [visit(1, "done")] })).toBe("done");
  });
});

describe("takenLines", () => {
  it("follows where the run says it went, not where the result points", () => {
    const history = [
      visit(1, "checks", { status: "problem", outcome: "failed", next: "fix" }),
      // Out of rounds: no result names this line.
      visit(3, "fix", { outcome: "completed", next: "ask_rounds" }),
      // An approval that did not count ran the checks again.
      visit(4, "approve", { outcome: "approve", next: "checks", counted: false }),
      visit(5, "fix", { status: "problem", next: "ask_owner" }),
      visit(6, "fix", { kind: "ask_owner", outcome: "retry", next: "fix" }),
      // Still here.
      visit(7, "build", { finished_at: null }),
    ];
    expect([...takenLines(DEFINITION, history)]).toEqual([
      lineKey("checks", "fix"),
      lineKey("fix", "ask_rounds"),
      lineKey("approve", "checks"),
      lineKey("fix", null),
    ]);
    expect(history.map((v) => exitOf(DEFINITION, v)?.byOutcome)).toEqual([true, false, false, false, undefined, undefined]);
  });
});

describe("the words", () => {
  it("counts rounds as the run does", () => {
    const state = (over: object) => stepState("fix", "running", over);
    expect(roundText(t, state({ round: 4, rounds: { used: 2, limit: 3 } }))).toBe("Round 2 of 3");
    expect(roundText(t, state({ round: 4 }))).toBe("Round 4");
    expect(roundText(t, state({ round: 1 }))).toBeNull();
  });

  it("says about pushing only what the run says", () => {
    expect(pushNote(t, true)).toBe("You’ll be asked again before anything is pushed.");
    expect(pushNote(t, false)).toBe("It can push without asking you.");
    expect(pushNote(t, null)).toBeNull();
  });

  it.each([
    [{ why: "agents_failed", agents: { a: "x" } }, "No answer from Ann."],
    [{ why: "action_failed", reason: "interrupted" }, "Claudette closed while this step was at work, so it is not known how it ended."],
    [{ why: "action_failed", reason: "time_limit" }, "The step ran out of time."],
    [{ why: "action_failed", reason: "no shell" }, "The step could not run: no shell"],
    [{ why: "commit_failed", reason: "locked" }, "The changes could not be committed: locked"],
    [{ why: "choice_failed", reason: "no bots" }, "The bots could not be picked: no bots"],
    [{ why: "unhandled_outcome" }, "It ended with a result the workflow has no next step for."],
    [{ why: "asked" }, "The workflow asks you after this result."],
    [{ why: "rounds_exhausted" }, "All the rounds were used."],
    [{ why: "commit_kept_moving" }, "The branch kept changing while the step was at work."],
    [{ why: "something new" }, "The run needs you."],
  ])("explains %o", (problem, words) => {
    expect(problemText(t, { step: "s", ...problem } as WorkflowRunProblem, () => "Ann")).toBe(words);
  });

  it.each([
    [{ status: "stopped", end_reason: "session_deleted" }, "The run’s chat was deleted."],
    [{ status: "stopped", end_reason: "agent_session_deleted" }, "A bot’s chat was deleted."],
    [{ status: "failed", end_reason: "invalid_definition" }, "The workflow saved with this run cannot be used."],
    [{ status: "failed", end_reason: "unreadable" }, "What is stored about this run cannot be read."],
    [{ status: "failed", end_reason: "inconsistent" }, "What is stored about this run cannot be read."],
    [{ status: "failed", end_reason: "missing_bot" }, "A bot the run needs is missing."],
    [{ status: "failed", error: "boom" }, "boom"],
    [{ status: "failed" }, "Something went wrong and it could not go on."],
    [{ status: "stopped" }, "It was stopped before it finished."],
  ] as const)("says why %o ended", (over, words) => {
    expect(endText(t, run(over), undefined)).toBe(words);
  });

  it("names the end the workflow reached", () => {
    expect(endText(t, atPlanGate({ status: "done", history: [visit(1, "done")] }), DEFINITION)).toBe("It went through to the end.");
    expect(endText(t, atPlanGate({ status: "done", history: [visit(1, "stopped")] }), DEFINITION)).toBe("It ended at “Stopped”.");
  });

  it("takes the visit's combined findings, and otherwise each reviewer's own", () => {
    const report = { blocking: [{ path: "a.rs", line: 3, scenario: "breaks", fix: "" }] };
    const detail = run({ agents: [{ ...run().agents[0], report }] });
    expect(findingsOfVisit(detail, visit(1, "review"))).toMatchObject([{ path: "a.rs", line: 3, reviewers: ["reviewer"] }]);
    const combined = {
      outcome: "blocking" as const,
      unexplained: [],
      findings: [{ id: "1", path: "b.rs", line: null, priority: null, blocking: true, raised_by: ["reviewer"], raised: [] }],
    };
    expect(findingsOfVisit(detail, visit(1, "review", { combined }))).toMatchObject([{ path: "b.rs" }]);
  });

  it("does not call an end the workflow stopped at done", () => {
    expect(visitStatus(DEFINITION, visit(1, "stopped"))).toBe("stopped");
    expect(visitStatus(DEFINITION, visit(1, "done"))).toBe("done");
  });

  it("reads both kinds of stored time", () => {
    expect(secondsBetween(AT, LATER, 0)).toBe(240);
    expect(secondsBetween("2026-12-22 10:00:00", null, Date.parse(LATER))).toBe(240);
    expect(secondsBetween("soon", null, 0)).toBeNull();
  });
});
