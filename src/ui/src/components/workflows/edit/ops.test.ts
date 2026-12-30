import { describe, expect, it } from "vitest";
import { copyTitle, starterWorkflow, uniqueWorkflowId } from "./create";
import { everyField, withUnknownFields } from "./fixtures";
import { historyOf, MERGE_MS, record, redo, undo } from "./history";
import { readJson, sameJson } from "./json";
import {
  deleteStep,
  insertAtStart,
  insertOnWay,
  resolveTarget,
  reportOutcomes,
  setFailed,
  setRoute,
  setStepKey,
  setStepWork,
} from "./ops";

describe("edits", () => {
  it("leave every field they do not change as it was, at every level", () => {
    const before = withUnknownFields();
    const edited = [
      setStepKey(before, "check", "title", "Checks"),
      setFailed(before, "retry", 3),
      setRoute(before, "check", "passed", "approve"),
      setStepWork(before, "plan", "access", "write"),
      insertOnWay(before, { from: "check", outcomes: ["passed"] }, "gate", "Look")!.def,
      insertAtStart(before, "agents", "First").def,
    ];
    const expected = [
      (d: ReturnType<typeof withUnknownFields>) => (d.steps.check.title = "Checks"),
      (d: ReturnType<typeof withUnknownFields>) => (d.defaults.failed.retry = 3),
      (d: ReturnType<typeof withUnknownFields>) => {
        if (d.steps.check.type === "command") d.steps.check.on.passed = "approve";
      },
      (d: ReturnType<typeof withUnknownFields>) => {
        if (d.steps.plan.type === "agents") d.steps.plan.access = "write";
      },
      (d: ReturnType<typeof withUnknownFields>) => {
        if (d.steps.check.type === "command") d.steps.check.on.passed = "gate_step";
        d.steps.gate_step = { type: "gate", title: "Look", stage: "awaiting_approval", on: { approve: "review" } };
      },
      (d: ReturnType<typeof withUnknownFields>) => {
        d.start = "agents_step";
        d.steps.agents_step = {
          type: "agents",
          title: "First",
          stage: "in_flight",
          use: [],
          access: "read",
          wait: "all",
          on: { answered: "plan" },
        };
      },
    ];
    edited.forEach((got, i) => {
      const want = withUnknownFields();
      expected[i](want);
      expect(got).toStrictEqual(want);
    });
    expect(before).toStrictEqual(withUnknownFields());
  });

  it("put a step on exactly the results asked for, and lead it where they led", () => {
    const before = everyField();
    const made = insertOnWay(before, { from: "review", outcomes: ["blocking"] }, "command", "Lint")!;
    expect(made.def.steps.review).toMatchObject({ on: { clean: "approve", blocking: made.id } });
    expect(made.def.steps[made.id]).toMatchObject({ on: { passed: "fix", failed: "ask_owner" } });
    // Other ways to the same step are not moved.
    expect(made.def.steps.check).toStrictEqual(before.steps.check);
    expect(made.def.steps.approve).toStrictEqual(before.steps.approve);

    const past = insertOnWay(before, { from: "fix", outcomes: [null] }, "gate", "Ask")!;
    expect(past.def.steps.fix).toMatchObject({ exhausted: past.id, on: { completed: "check" } });
    expect(past.def.steps[past.id]).toMatchObject({ on: { approve: "stopped" } });
    // A limit with nowhere written goes to you, and so does the step on it.
    const unwritten = setStepKey(before, "fix", "exhausted", undefined);
    const asked = insertOnWay(unwritten, { from: "fix", outcomes: [null] }, "gate", "Ask")!;
    expect(asked.def.steps[asked.id]).toMatchObject({ on: { approve: "ask_owner" } });
  });

  it("delete a step with one way on by joining what led to it to what it led to", () => {
    const got = deleteStep(everyField(), "build");
    expect(got.steps.plan).toMatchObject({ on: { ready: "check" } });
    // Its session is gone with it, so the step starts a conversation of its own.
    expect(got.steps.fix).not.toHaveProperty("session");
    expect(got.steps).not.toHaveProperty("build");

    const rounds = deleteStep(everyField(), "stopped");
    expect(rounds.steps.fix).not.toHaveProperty("exhausted");

    const first = deleteStep(everyField(), "plan");
    expect(first.start).toBe("build");

    const failing = deleteStep(setFailed(everyField(), "then", "stopped"), "stopped");
    expect(failing.defaults.failed.then).toBe("ask_owner");
  });

  it("delete a step with several ways on by leaving what names it, to show as a problem", () => {
    const got = deleteStep(everyField(), "check");
    expect(got.steps.build).toMatchObject({ on: { completed: "check" } });
    expect(got.steps.fix).toMatchObject({ on: { completed: "check" } });
    // What an approval rests on is never shortened without saying so.
    expect(got.steps.approve).toMatchObject({ requires: ["check", "review"] });
    expect(deleteStep(setStepKey(everyField(), "plan", "on", { ready: "build", other: "done" }), "plan").start).toBe(
      "plan",
    );
  });

  it("carry the best result over when what a step hands back changes", () => {
    const got = setStepWork(everyField(), "review", "report", "text");
    expect(got.steps.review).toMatchObject({ on: { answered: "approve", blocking: "fix" } });
    expect(got.steps.review).not.toHaveProperty("combine");
    expect(setStepWork(got, "review", "report", "findings").steps.review).toMatchObject({
      combine: "findings",
      on: { clean: "approve", blocking: "fix" },
    });
  });

  it("make an end for a result that wants a new one", () => {
    const made = resolveTarget(everyField(), "new_stop", "Stopped");
    expect(made.id).toBe("stopped_2");
    expect(made.def.steps.stopped_2).toStrictEqual({ type: "end", title: "Stopped", stage: "backlog" });
  });
});

describe("results", () => {
  it("are all of what a worker can answer", () => {
    expect(reportOutcomes(everyField().steps.build)).toEqual(["completed", "needs_decision", "blocked"]);
  });

  it("move only as asked when several lead to one place", () => {
    const def = setRoute(everyField(), "review", "clean", "fix");
    const moved = (outcomes: string[]) =>
      insertOnWay(def, { from: "review", outcomes }, "gate", "Look")!.def.steps.review;
    expect(moved(["clean"])).toMatchObject({ on: { clean: "gate_step", blocking: "fix" } });
    expect(moved(["blocking"])).toMatchObject({ on: { clean: "fix", blocking: "gate_step" } });
    expect(setRoute(def, "review", "blocking", "done").steps.review).toMatchObject({
      on: { clean: "fix", blocking: "done" },
    });
  });
});

describe("history", () => {
  it("takes typing in one field as one step, and drops what was undone on a new change", () => {
    let h = historyOf("a");
    h = record(h, "ab", "title", 0);
    h = record(h, "abc", "title", MERGE_MS - 1);
    h = record(h, "abcd", "title", 10 * MERGE_MS);
    h = record(h, "x", null, 10 * MERGE_MS + 1);
    expect([h.present, ...h.past]).toEqual(["x", "a", "abc", "abcd"]);
    h = undo(undo(h));
    expect(h.present).toBe("abc");
    expect(redo(h).present).toBe("abcd");
    expect(record(h, "y", null, 0).future).toEqual([]);
  });
});

describe("typed JSON", () => {
  it("is taken when the editor can hold it, whatever the core will say of it", () => {
    const def = withUnknownFields();
    expect(readJson(JSON.stringify(def))).toStrictEqual({ definition: def });
  });

  it("says which line or step is wrong, or that it is the whole file", () => {
    const text = JSON.stringify({ ...everyField(), steps: { ...everyField().steps, check: { type: "command", run: "make" } } }, null, 2);
    const read = readJson(text);
    expect("problem" in read && read.problem).toMatchObject({ kind: "shape", step: "check" });
    const line = "problem" in read ? read.problem.line! : 0;
    expect(text.split("\n")[line - 1]).toContain('"run": "make"');
    expect(readJson("[]")).toEqual({ problem: { kind: "shape", step: null, field: null, line: null } });
    const torn = readJson("{");
    expect("problem" in torn && torn.problem.kind).toBe("syntax");
  });

  it("compares definitions whatever order their keys are in", () => {
    expect(sameJson({ a: 1, b: [2] }, { b: [2], a: 1 })).toBe(true);
    expect(sameJson({ a: 1 }, { a: 1, b: undefined })).toBe(false);
  });
});

describe("new workflows and copies", () => {
  it("get ids and titles nobody has", () => {
    expect(uniqueWorkflowId("plan-to-pr", ["PLAN-TO-PR", "plan-to-pr-copy"])).toBe("plan-to-pr-copy-2");
    expect(starterWorkflow(["custom-review"]).id).toBe("custom-review-copy");
    const say = (title: string, n: number) => (n === 1 ? `${title} copy` : `${title} copy ${n}`);
    expect(copyTitle("Plan", ["plan copy"], say)).toBe("Plan copy 2");
    const long = copyTitle("x".repeat(80), [], say);
    expect(long).toHaveLength(80);
    expect(long.endsWith(" copy")).toBe(true);
  });
});
