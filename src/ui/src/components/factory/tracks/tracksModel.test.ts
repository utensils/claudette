import { describe, expect, it } from "vitest";
import type { TimelineEvent, UsageTotals } from "../../../types/factory";
import type { Lane, NeedItem, NextItem } from "../../../types/factory";
import { makeRun, makeStall, makeTask } from "../testFixtures";
import {
  assignWorkerSlots,
  axisTicks,
  buildTrackRows,
  buildWorkerTracks,
  busyBuckets,
  splitIdleRows,
  windowFor,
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

const iv = (id: string, start: number, end: number, live = false) => ({
  id,
  start: min(start),
  end: min(end),
  live,
});

describe("assignWorkerSlots", () => {
  it("gives an overlapping run the next slot and reuses a slot once it is free", () => {
    const slots = assignWorkerSlots([iv("a", 0, 30), iv("b", 10, 40), iv("c", 35, 50), iv("d", 45, 60)], []);
    expect([...slots]).toEqual([
      ["a", 1],
      ["b", 2],
      ["c", 1],
      ["d", 2],
    ]);
  });

  it("puts every member of a panel of three in its own slot", () => {
    const slots = assignWorkerSlots([iv("r1", 0, 20), iv("r2", 0, 20), iv("r3", 0, 20)], []);
    expect([...slots.values()]).toEqual([1, 2, 3]);
  });

  it("reuses a gap: a late run drops back into slot 1", () => {
    const slots = assignWorkerSlots([iv("a", 0, 10), iv("b", 5, 15), iv("c", 20, 30)], []);
    expect(slots.get("c")).toBe(1);
  });

  it("keeps a live run in its overview lane slot, and replays the rest around it", () => {
    const lanes: Lane[] = [
      { slot: 3, run: { run_id: "live" } as Lane["run"] },
      { slot: 1, run: null },
    ];
    const slots = assignWorkerSlots([iv("old", 0, 10), iv("live", 5, 120, true), iv("other", 30, 60)], lanes);
    expect(slots.get("live")).toBe(3);
    expect(slots.get("old")).toBe(1);
    expect(slots.get("other")).toBe(1);
  });
});

describe("buildWorkerTracks", () => {
  const base = { timeline: [], lanes: [], needsYou: [], upNext: [], maxWorkers: 2, now: NOW };
  const tasks = [makeTask("t1", "f1", { title: "Alpha" }), makeTask("t2", "f1", { title: "Beta" })];

  it("draws a row per slot up to max_workers, even when empty, and leaves lead runs out of the slots", () => {
    const out = buildWorkerTracks({ ...base, tasks, runs: [makeRun("lead1", null, { role_kind: "lead", started_at: iso(min(0)), finished_at: iso(min(5)) })] });
    expect(out.slots).toHaveLength(2);
    expect(out.slots.flat()).toHaveLength(0);
    expect(out.lead).toHaveLength(1);
  });

  it("maps run state to bar state: finished, running, stalled (silent), waiting on you", () => {
    const lanes = [{ slot: 1, run: { run_id: "silent", stall: makeStall("run_silent") } }] as unknown as Lane[];
    const out = buildWorkerTracks({
      ...base,
      lanes,
      tasks,
      runs: [
        makeRun("fin", "t1", { started_at: iso(min(0)), finished_at: iso(min(10)) }),
        makeRun("run", "t2", { status: "running", started_at: iso(min(20)), finished_at: null }),
        makeRun("silent", "t1", { status: "running", started_at: iso(min(5)), finished_at: null }),
        makeRun("ask", "t2", { status: "needs_attention", started_at: iso(min(6)), finished_at: null }),
        makeRun("rev", "t1", { role_kind: "review", started_at: iso(min(12)), finished_at: iso(min(18)) }),
        makeRun("fx", "t1", { role_kind: "fix", started_at: iso(min(40)), finished_at: iso(min(50)) }),
      ],
    });
    const bars = new Map(out.slots.flat().map((b) => [b.run.id, b]));
    expect(bars.get("fin")).toMatchObject({ state: "finished", suffix: null, taskTitle: "Alpha" });
    expect(bars.get("run")?.state).toBe("running");
    expect(bars.get("silent")?.state).toBe("stalled");
    expect(bars.get("ask")?.state).toBe("waiting");
    expect(bars.get("rev")?.suffix).toBe("review");
    expect(bars.get("fx")?.suffix).toBe("fix");
  });

  it("a run that is silent but not in a lane is just running", () => {
    const out = buildWorkerTracks({ ...base, tasks, runs: [makeRun("x", "t1", { status: "running", started_at: iso(min(5)), finished_at: null })] });
    expect(out.slots.flat()[0].state).toBe("running");
  });

  it("the You lane has one bar per open ask, from when it opened to now, approvals solid", () => {
    const needsYou = [
      { kind: "approval", event_id: 1, task_id: "t1", summary: "Approve Alpha", since: iso(min(10)) },
    ] as unknown as NeedItem[];
    const out = buildWorkerTracks({
      ...base,
      tasks,
      runs: [],
      needsYou,
      timeline: [
        event(1, { kind: "owner_action", task_id: "t1", created_at: iso(min(10)), summary: "raw" }),
        event(2, { kind: "owner_action", task_id: null, created_at: iso(min(40)), summary: "Add the CI secret" }),
        event(3, { kind: "owner_action", task_id: null, created_at: iso(min(50)), summary: "Done one" }),
        event(4, { kind: "owner_action_done", action_id: 3, created_at: iso(min(60)) }),
      ],
    });
    expect(out.you.map((y) => [y.label, y.approval, y.start, y.end, y.row])).toEqual([
      ["Approve Alpha", true, min(10), NOW, 0],
      ["Add the CI secret", false, min(40), NOW, 1],
    ]);
    expect(out.youRows).toBe(2);
  });

  it("adds a need the timeline window did not include", () => {
    const needsYou = [{ kind: "question", event_id: 9, task_id: "t1", summary: "cursor or offset?", since: iso(min(30)) }] as unknown as NeedItem[];
    const out = buildWorkerTracks({ ...base, tasks, runs: [], needsYou });
    expect(out.you.map((y) => y.label)).toEqual(["cursor or offset?"]);
  });

  it("places the first ready tasks in the slots that free first, only ready ones", () => {
    const next = (id: string, kind: "ready" | "slot"): NextItem =>
      ({ task_id: id, title: id, waits_on: kind === "ready" ? { kind, position: 1 } : { kind } }) as NextItem;
    const out = buildWorkerTracks({
      ...base,
      tasks,
      upNext: [next("n1", "ready"), next("n2", "slot"), next("n3", "ready"), next("n4", "ready")],
      runs: [
        makeRun("a", "t1", { status: "running", started_at: iso(min(10)), finished_at: null }),
        makeRun("b", "t2", { status: "running", started_at: iso(min(5)), finished_at: null }),
      ],
    });
    // both slots busy: the longest-running (slot 1) frees first; only two slots, so two sketches.
    expect(out.upNext.map((u) => [u.title, u.slot])).toEqual([
      ["n1", 1],
      ["n3", 2],
    ]);
    expect(out.upNext[0].start).toBe(NOW);
  });

  it("an idle slot is taken before a busy one", () => {
    const out = buildWorkerTracks({
      ...base,
      tasks,
      upNext: [{ task_id: "n1", title: "n1", waits_on: { kind: "ready", position: 1 } } as NextItem],
      runs: [makeRun("a", "t1", { status: "running", started_at: iso(min(10)), finished_at: null })],
    });
    expect(out.upNext[0].slot).toBe(2);
  });
});

describe("busyBuckets", () => {
  it("counts the slots with a run in each bucket, and nothing after now", () => {
    const w = { start: min(0), end: min(140) };
    const slots = [
      [{ start: min(0), end: min(60) }],
      [{ start: min(30), end: min(120) }],
    ];
    const buckets = busyBuckets(slots, w, NOW, 14);
    expect(buckets.slice(0, 3)).toEqual([1, 1, 1]);
    expect(buckets[4]).toBe(2);
    expect(buckets[11]).toBe(1);
    expect(buckets[12]).toBe(0);
  });
});

describe("windowFor", () => {
  it("leaves room after now for the up-next sketches", () => {
    const w = windowFor("6h", NOW, NOW, 0.2);
    expect(w.end - NOW).toBeCloseTo(0.2 * 6 * 3_600_000, 3);
  });
});

describe("splitIdleRows", () => {
  it("collapses tasks with no run in the window, counting them", () => {
    const all = rows({
      tasks: [makeTask("t1"), makeTask("t2"), makeTask("t3")],
      runs: [
        makeRun("r1", "t1", { started_at: iso(min(100)), finished_at: iso(min(110)) }),
        makeRun("old", "t2", { started_at: iso(min(-600)), finished_at: iso(min(-590)) }),
      ],
    });
    const { active, idle } = splitIdleRows(all, timeWindow("1h", all, NOW));
    expect(active.map((r) => r.task.id)).toEqual(["t1"]);
    expect(idle).toBe(2);
  });
});

describe("splitIdleRows keeps rows with something else to draw", () => {
  it("keeps a row with an open waiting-on-you span or a stage marker but no run in the window", () => {
    const all = rows({
      tasks: [makeTask("t1"), makeTask("t2"), makeTask("t3")],
      runs: [],
      timeline: [
        event(1, { kind: "owner_action", task_id: "t1", created_at: iso(min(100)), summary: "Approve" }),
        event(2, { kind: "stage_changed", task_id: "t2", to: "in_review", created_at: iso(min(110)) }),
      ],
    });
    const { active, idle } = splitIdleRows(all, timeWindow("1h", all, NOW));
    expect(active.map((r) => r.task.id).sort()).toEqual(["t1", "t2"]);
    expect(idle).toBe(1);
  });
});

describe("odd run durations", () => {
  const tasks = [makeTask("t1")];
  const base = { tasks, timeline: [], lanes: [], needsYou: [], upNext: [], maxWorkers: 1, now: NOW };
  const bars = (runs: ReturnType<typeof makeRun>[]) => buildWorkerTracks({ ...base, runs }).slots.flat();

  it("a zero-length run is a bar with equal start and end, kept in its slot", () => {
    const [bar] = bars([makeRun("z", "t1", { started_at: iso(min(10)), finished_at: iso(min(10)) })]);
    expect([bar.start, bar.end, bar.slot]).toEqual([min(10), min(10), 1]);
  });

  it("a run that finished before it started is clamped to zero length, never negative", () => {
    const [bar] = bars([makeRun("n", "t1", { started_at: iso(min(20)), finished_at: iso(min(5)) })]);
    expect(bar.end).toBe(bar.start);
    const [seg] = rows({ runs: [makeRun("n", "t1", { started_at: iso(min(20)), finished_at: iso(min(5)) })] })[0].segments;
    expect(seg.end - seg.start).toBe(0);
  });

  it("a run longer than the window is clipped to it: left 0, width to its end", () => {
    const w = windowFor("1h", NOW, NOW, 0.15);
    const [bar] = bars([makeRun("long", "t1", { status: "running", started_at: iso(min(-300)), finished_at: null })]);
    const left = percentAt(bar.start, w);
    expect(left).toBe(0);
    expect(percentAt(bar.end, w) - left).toBeCloseTo(100 / 1.15, 6);
  });
});
