import { describe, expect, it } from "vitest";
import { factoryErrorCode, factoryErrorMessage } from "../../utils/factoryError";
import {
  backendModelLabel,
  formatAge,
  moveBefore,
  moveByOne,
  orderedColumns,
  parseLines,
  placementForWorkspace,
  runningAgents,
  spendFigure,
} from "./factoryModel";
import { makeFactory, makeRunSummary, makeSnapshot, makeSummary, makeTask } from "./testFixtures";

describe("placementForWorkspace", () => {
  const factories = [makeFactory("f1"), makeFactory("f2")];
  const tasks = {
    f1: [makeTask("t1", "f1", { workspace_id: "w1" })],
    f2: [makeTask("t2", "f2", { workspace_id: "w2" })],
  };

  it("finds a lead by the stored lead workspace id and a worker by its task", () => {
    expect(placementForWorkspace("lead-f2", factories, tasks)).toMatchObject({ kind: "lead" });
    const worker = placementForWorkspace("w2", factories, tasks);
    expect(worker).toMatchObject({ kind: "worker" });
    expect(worker && worker.kind === "worker" && worker.task.id).toBe("t2");
  });

  it("is null for an ordinary workspace, nothing selected, or a name that merely looks like one", () => {
    expect(placementForWorkspace("plain", factories, tasks)).toBeNull();
    expect(placementForWorkspace(null, factories, tasks)).toBeNull();
    expect(placementForWorkspace("f1/t1", factories, tasks)).toBeNull();
  });
});

describe("spendFigure", () => {
  it("is a dash while nothing is priced, never $0.00", () => {
    expect(spendFigure(makeSnapshot(), undefined)).toEqual({ kind: "none" });
  });

  it("flags the figure estimated as soon as part of it is", () => {
    const snap = makeSnapshot();
    const usage = { spent_usd: 4, estimated_usd: 1 } as never;
    expect(spendFigure(snap, usage)).toEqual({ kind: "amount", usd: 4, estimated: true });
    expect(spendFigure(snap, { spent_usd: 4, estimated_usd: 0 } as never)).toEqual({
      kind: "amount",
      usd: 4,
      estimated: false,
    });
  });

  it("falls back to the snapshot's own total before usage has loaded", () => {
    const snap = makeSnapshot();
    snap.spend.spent_usd = 2.5;
    expect(spendFigure(snap, undefined)).toEqual({ kind: "amount", usd: 2.5, estimated: false });
  });
});

describe("board helpers", () => {
  it("counts running and waiting-on-you runs as agents running, not queued ones", () => {
    const snap = makeSnapshot(
      {},
      {
        active_runs: [
          makeRunSummary("a", "t", { status: "running" }),
          makeRunSummary("b", "t", { status: "needs_attention" }),
          makeRunSummary("c", "t", { status: "queued" }),
        ],
      },
    );
    expect(runningAgents(snap)).toBe(2);
  });

  it("does not count the lead's own run as an agent running", () => {
    const lead = makeRunSummary("lead", null, { role: "lead", role_kind: "lead" });
    expect(runningAgents(makeSnapshot({}, { active_runs: [lead] }))).toBe(0);
    expect(
      runningAgents(
        makeSnapshot({}, { active_runs: [lead, makeRunSummary("a", "t"), makeRunSummary("b", "t")] }),
      ),
    ).toBe(2);
  });

  it("always yields the five stages in order, even when the backend omits an empty one", () => {
    const snap = makeSnapshot({ done: [makeSummary("d")] });
    snap.stages = snap.stages.filter((c) => c.stage === "done");
    expect(orderedColumns(snap).map((c) => c.stage)).toEqual([
      "backlog",
      "in_flight",
      "in_review",
      "awaiting_approval",
      "done",
    ]);
  });

  it("moves an id before another, to the end, or one step, and ignores unknown ids", () => {
    expect(moveBefore(["a", "b", "c"], "c", "a")).toEqual(["c", "a", "b"]);
    expect(moveBefore(["a", "b", "c"], "a", null)).toEqual(["b", "c", "a"]);
    expect(moveBefore(["a", "b"], "a", "a")).toEqual(["a", "b"]);
    expect(moveBefore(["a", "b"], "x", "a")).toEqual(["a", "b"]);
    expect(moveBefore(["a", "b"], "a", "x")).toEqual(["a", "b"]);
    expect(moveByOne(["a", "b", "c"], "b", -1)).toEqual(["b", "a", "c"]);
    expect(moveByOne(["a", "b", "c"], "a", -1)).toEqual(["a", "b", "c"]);
    expect(moveByOne(["a", "b", "c"], "c", 1)).toEqual(["a", "b", "c"]);
  });

  it("splits textarea input into trimmed non-empty lines", () => {
    expect(parseLines(" a \r\n\n b\n  \n")).toEqual(["a", "b"]);
  });

  it("formats an age relative to now and is null for a bad timestamp", () => {
    const now = Date.parse("2026-11-26T12:00:00Z");
    expect(formatAge("2026-11-26T09:00:00Z", now, "en")).toMatch(/3 hr/);
    expect(formatAge("2026-11-24T12:00:00Z", now, "en")).toMatch(/2 days/);
    expect(formatAge("not a date", now, "en")).toBeNull();
  });
});

describe("factory command errors", () => {
  it("reads {code, message}, Error and string rejections", () => {
    expect(factoryErrorMessage({ code: "invalid", message: "bad title" })).toBe("bad title");
    expect(factoryErrorMessage(new Error("boom"))).toBe("boom");
    expect(factoryErrorMessage("plain")).toBe("plain");
    expect(factoryErrorCode({ code: "invalid", message: "x" })).toBe("invalid");
    expect(factoryErrorCode("plain")).toBeNull();
  });
});

describe("backendModelLabel", () => {
  const backends = [{ id: "claude", label: "Claude Code" }];
  it("joins the backend label and model", () => {
    expect(backendModelLabel({ backend_id: "claude", model: "sonnet" }, backends, "?")).toBe("Claude Code · sonnet");
  });
  it("falls back when neither is recorded", () => {
    expect(backendModelLabel({ backend_id: null, model: null }, backends, "default")).toBe("default");
  });
});
