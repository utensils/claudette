import { describe, expect, it } from "vitest";
import type { TimelineEvent, UsageTotals } from "../../../types/factory";
import { makeRun, makeTask } from "../testFixtures";
import {
  axisTicks,
  buildTrackRows,
  inWindow,
  parseTime,
  percentAt,
  timeWindow,
  type TrackRow,
} from "./tracksModel";

const T0 = Date.parse("2026-11-27T10:00:00Z");
const min = (n: number) => T0 + n * 60_000;
const iso = (ms: number) => new Date(ms).toISOString();
const NOW = min(120);

function event(id: number, over: Partial<TimelineEvent>): TimelineEvent {
  return {
    id,
    kind: "stage_changed",
    task_id: null,
    run_id: null,
    created_at: iso(T0),
    from: null,
    to: null,
    action_id: null,
    summary: "",
    ...over,
  };
}

function rows(over: Partial<Parameters<typeof buildTrackRows>[0]> = {}): TrackRow[] {
  return buildTrackRows({
    tasks: [makeTask("t1")],
    runs: [],
    timeline: [],
    runUsage: new Map(),
    now: NOW,
    ...over,
  });
}

describe("parseTime", () => {
  it("reads RFC 3339 and SQLite's naive UTC form the same way", () => {
    expect(parseTime("2026-11-27 10:00:00")).toBe(T0);
    expect(parseTime("2026-11-27 10:00:00.000000")).toBe(T0);
    expect(parseTime("2026-11-27T10:00:00Z")).toBe(T0);
    expect(parseTime("2026-11-27T11:00:00+01:00")).toBe(T0);
    expect(parseTime("nope")).toBeNull();
    expect(parseTime(null)).toBeNull();
  });
});

describe("buildTrackRows", () => {
  it("draws one segment per run, a still-running one up to now, with a visible gap between runs", () => {
    const [row] = rows({
      runs: [
        makeRun("impl", "t1", { started_at: iso(min(0)), finished_at: iso(min(30)), status: "completed" }),
        makeRun("fix", "t1", {
          role_kind: "fix",
          started_at: iso(min(60)),
          finished_at: null,
          status: "running",
        }),
      ],
    });
    expect(row.segments.map((s) => [s.run.id, s.start, s.end, s.live])).toEqual([
      ["impl", min(0), min(30), false],
      ["fix", min(60), NOW, true],
    ]);
    // The 30 minutes between them belong to no segment.
    expect(row.segments[1].start - row.segments[0].end).toBe(30 * 60_000);
    expect(row.segments[1].fixRound).toBe(1);
    expect(row.segments[0].fixRound).toBeNull();
    expect(row.lanes).toBe(1);
  });

  it("draws a queued run from its creation, flagged queued and live", () => {
    const [row] = rows({
      runs: [makeRun("q", "t1", { status: "queued", started_at: null, finished_at: null, created_at: iso(min(90)) })],
    });
    expect(row.segments[0]).toMatchObject({ start: min(90), end: NOW, queued: true, live: true });
  });

  it("puts overlapping fan-out reviewers in separate lanes and reuses a lane once it is free", () => {
    const review = (id: string, from: number, to: number) =>
      makeRun(id, "t1", { role_kind: "review", started_at: iso(min(from)), finished_at: iso(min(to)) });
    const [row] = rows({ runs: [review("a", 0, 20), review("b", 5, 25), review("c", 22, 30)] });
    const lane = (id: string) => row.segments.find((s) => s.run.id === id)!.lane;
    expect([lane("a"), lane("b"), lane("c")]).toEqual([0, 1, 0]);
    expect(row.lanes).toBe(2);
  });

  it("leaves out the lead's task-less run and attaches per-run spend", () => {
    const usage: UsageTotals = { turns: 2, cost: 1.5, estimated_cost: 0, unpriced_turns: 0, tokens: 10 };
    const [row] = rows({
      runs: [makeRun("lead", null, { role_kind: "lead" }), makeRun("impl", "t1")],
      runUsage: new Map([["impl", usage]]),
    });
    expect(row.segments.map((s) => s.run.id)).toEqual(["impl"]);
    expect(row.segments[0].usage).toBe(usage);
  });

  it("marks stage changes and completed review verdicts", () => {
    const [row] = rows({
      runs: [
        makeRun("r1", "t1", {
          role_kind: "review",
          started_at: iso(min(10)),
          finished_at: iso(min(20)),
          report: { verdict: "changes_requested", blocking: [], nits: [], risksChecked: [], summary: "" },
        }),
        // A failed review has no verdict marker.
        makeRun("r2", "t1", {
          role_kind: "review",
          status: "failed",
          started_at: iso(min(30)),
          finished_at: iso(min(31)),
          report: { verdict: "approve" },
        }),
      ],
      timeline: [
        event(1, { task_id: "t1", from: "backlog", to: "in_flight", created_at: iso(min(1)) }),
        event(2, { task_id: "t2", from: "backlog", to: "in_flight", created_at: iso(min(2)) }),
      ],
    });
    expect(row.markers).toEqual([
      { kind: "stage", at: min(1), from: "backlog", to: "in_flight" },
      { kind: "verdict", at: min(20), verdict: "changes_requested", runId: "r1" },
    ]);
  });

  it("spans attention until cleared, until the run settled, or until now", () => {
    const runs = [
      makeRun("a", "t1", { status: "completed", started_at: iso(min(0)), finished_at: iso(min(50)) }),
      makeRun("b", "t1", { status: "needs_attention", started_at: iso(min(60)), finished_at: null }),
    ];
    const timeline = [
      event(1, { kind: "needs_attention", run_id: "a", created_at: iso(min(5)) }),
      event(2, { kind: "attention_cleared", run_id: "a", created_at: iso(min(10)) }),
      event(3, { kind: "needs_attention", run_id: "a", created_at: iso(min(40)) }),
      event(4, { kind: "needs_attention", run_id: "b", created_at: iso(min(70)) }),
    ];
    const [row] = rows({ runs, timeline });
    expect(row.spans.map((s) => [s.kind, s.start, s.end, s.live])).toEqual([
      ["attention", min(5), min(10), false],
      ["attention", min(40), min(50), false],
      ["attention", min(70), NOW, true],
    ]);
  });

  it("shows waiting on you only for an owner action on the task that is still open", () => {
    const timeline = [
      event(1, { kind: "owner_action", task_id: "t1", created_at: iso(min(10)), summary: "approve PR" }),
      event(2, { kind: "owner_action", task_id: "t1", created_at: iso(min(20)), summary: "done already" }),
      event(3, { kind: "owner_action_done", task_id: "t1", action_id: 2, created_at: iso(min(25)) }),
      event(4, { kind: "owner_action", task_id: null, created_at: iso(min(30)), summary: "untagged" }),
    ];
    const [row] = rows({ timeline });
    expect(row.spans).toEqual([
      { kind: "waiting_on_you", start: min(10), end: NOW, live: true, label: "approve PR" },
    ]);
  });

  it("orders rows by first run, then tasks that never ran in board order", () => {
    const tasks = [
      makeTask("idle-b", "f1", { sort_order: 2 }),
      makeTask("late"),
      makeTask("idle-a", "f1", { sort_order: 1 }),
      makeTask("early"),
    ];
    const runs = [
      makeRun("r-late", "late", { started_at: iso(min(50)) }),
      makeRun("r-early", "early", { started_at: iso(min(5)) }),
    ];
    expect(rows({ tasks, runs }).map((r) => r.task.id)).toEqual(["early", "late", "idle-a", "idle-b"]);
  });
});

describe("time window", () => {
  it("ends a preset just after now so the now line is inside, and spans the preset", () => {
    const w = timeWindow("1h", [], NOW);
    expect(w.start).toBe(NOW - 3_600_000);
    expect(w.end).toBeGreaterThan(NOW);
    const nowPct = percentAt(NOW, w);
    expect(nowPct).toBeGreaterThan(90);
    expect(nowPct).toBeLessThan(100);
  });

  it("starts 'all' at the earliest thing drawn", () => {
    const [row] = rows({
      runs: [makeRun("r", "t1", { started_at: iso(min(-600)), finished_at: iso(min(-500)) })],
    });
    expect(timeWindow("all", [row], NOW).start).toBe(min(-600));
  });

  it("clamps positions and tells what overlaps", () => {
    const w = { start: min(0), end: min(100) };
    expect(percentAt(min(-10), w)).toBe(0);
    expect(percentAt(min(50), w)).toBe(50);
    expect(percentAt(min(200), w)).toBe(100);
    expect(inWindow(min(-20), min(-10), w)).toBe(false);
    expect(inWindow(min(-20), min(10), w)).toBe(true);
  });

  it("puts ticks on round boundaries inside the window", () => {
    const ticks = axisTicks({ start: min(0) + 7 * 60_000, end: min(0) + 6 * 3_600_000 });
    expect(ticks.length).toBeGreaterThan(2);
    expect(ticks.length).toBeLessThanOrEqual(7);
    for (const tick of ticks) expect(tick % (60 * 60_000)).toBe(0);
  });
});
