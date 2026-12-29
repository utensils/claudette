import { describe, expect, it } from "vitest";
import type { FactoryOverview } from "../../../types/factory";
import { makeSnapshot, makeSummary } from "../testFixtures";
import {
  approveKey,
  blockedOutside,
  laneView,
  leadDecisions,
  leadLine,
  needFullText,
  needHasMore,
  needItemKey,
  needView,
  notRunning,
  pulseFor,
  queuedForSlot,
  spendSeries,
  stallView,
  tick,
  tilesFor,
  waitsView,
} from "./overviewModel";
import { makeDecision, makeHealth, makeLaneRun, makeLanes, makeNeed, makeNext, makeOverview, makeStall } from "./overviewFixtures";

const pulse = (over: Partial<FactoryOverview>) => pulseFor(makeOverview(over));

describe("pulseFor", () => {
  it("says you are the bottleneck while work moves, adds what the shared sentence lacks, and omits eta when null", () => {
    const p = pulse({
      health: makeHealth("waiting_on_you", { count: 3, blocks_tasks: 2, oldest_seconds: 100 }),
      workers_busy: 4,
      pace: { done_today: 1, done_per_day: [], median_to_ready_seconds: null, eta_seconds: 6 * 3600 },
    });
    expect(p.title.key).toBe("health.waiting_title_moving");
    expect(p.state).toBe("needs-you");
    expect(p.line).toBe(true);
    expect(p.extras.map((x) => [x.key, x.count])).toEqual([
      ["health.waiting_blocks", 2],
      ["health.eta_clause", undefined],
    ]);
    expect(p.extras[1].durations).toEqual({ eta: 6 * 3600 });
    const idle = pulse({ health: makeHealth("waiting_on_you", { count: 1, blocks_tasks: 0 }), workers_busy: 0 });
    expect(idle.title.key).toBe("health.waiting_title_idle");
    expect(idle.extras).toEqual([]);
  });

  it("has one title per kind; ended factories say so instead of the shared sentence", () => {
    const title = (over: Partial<FactoryOverview>) => pulse(over).title.key;
    expect(title({ health: makeHealth("done"), status: "active" })).toBe("health.done_title");
    expect(title({ health: makeHealth("done"), status: "completed" })).toBe("health.ended_title");
    expect(pulse({ health: makeHealth("done"), status: "archived" })).toMatchObject({ line: false, extras: [{ key: "health.ended_sub" }] });
    expect(title({ health: makeHealth("never_started") })).toBe("health.never_started_title");
    expect(title({ health: makeHealth("paused", { seconds: 600 }) })).toBe("health.paused_title");
    expect(title({ health: makeHealth("capacity", { queued: 2 }) })).toBe("health.capacity_title");
    expect(title({ health: makeHealth("on_track") })).toBe("health.on_track_title");
    expect(title({ health: makeHealth("budget", { held: true }) })).toBe("health.budget_title");
    expect(title({ health: makeHealth("stalled", { count: 1, cause: "no_run" }) })).toBe("health.stalled_title");
  });

  it("a full factory adds the pace clause only with an eta", () => {
    const base = { done_today: 0, done_per_day: [], median_to_ready_seconds: null };
    expect(pulse({ health: makeHealth("capacity", { queued: 2 }), pace: { ...base, eta_seconds: null } }).extras).toEqual([]);
    expect(pulse({ health: makeHealth("capacity", { queued: 2 }), pace: { ...base, eta_seconds: 3600 } }).extras[0].key).toBe(
      "health.eta_clause",
    );
  });

  it("a running factory with workers shows running, an idle one idle", () => {
    expect(pulse({ workers_busy: 2 }).state).toBe("running");
    expect(pulse({ workers_busy: 0 }).state).toBe("idle");
  });
});

describe("tilesFor", () => {
  it("shows workers against max_workers, never lanes, with the queue when full", () => {
    const o = makeOverview({
      workers_busy: 3,
      lanes_busy: 4,
      max_workers: 3,
      capacity_left: 0,
      full_since: "2026-12-07T14:40:00Z",
      up_next: [makeNext("a", { kind: "slot" }), makeNext("b", { kind: "slot" }), makeNext("c", { kind: "ready", position: 1 })],
    });
    const t = tilesFor(o);
    expect(t.workers.busy).toBe(3);
    expect(t.workers.max).toBe(3);
    expect(t.workers.line.msg).toEqual({ key: "tiles.workers_full_queued", count: 2 });
    expect(t.workers.line.clock?.iso).toBe("2026-12-07T14:40:00Z");
  });

  it("says full with no queue, and free slots when not full", () => {
    expect(tilesFor(makeOverview({ full_since: "2026-12-07T14:40:00Z", capacity_left: 0 })).workers.line.msg.key).toBe("tiles.workers_full");
    const free = tilesFor(makeOverview({ capacity_left: 2 })).workers.line.msg;
    expect(free).toEqual({ key: "tiles.workers_free", count: 2 });
    expect(tilesFor(makeOverview({ capacity_left: -1 })).workers.line.msg.count).toBe(0);
  });

  it("counts queued as health does: only tasks waiting for a slot", () => {
    expect(queuedForSlot([makeNext("a", { kind: "slot" }), makeNext("b", { kind: "owner", event_id: 1 })])).toBe(1);
  });

  it("done: counts, today and median, and only real per-day data", () => {
    const t = tilesFor(
      makeOverview({
        done: 3,
        total: 14,
        pace: { done_today: 2, done_per_day: [0, 1, 0, 0, 0, 0, 2], median_to_ready_seconds: 7800, eta_seconds: null },
      }),
    );
    expect(t.done.line?.msg).toEqual({ key: "tiles.done_today_median", count: 2 });
    expect(t.done.line?.durations).toEqual({ median: 7800 });
    expect(t.done.perDay).toEqual([0, 1, 0, 0, 0, 0, 2]);
    const none = tilesFor(makeOverview({ done: 0, total: 3 }));
    expect(none.done.perDay).toBeNull();
    expect(none.done.line?.msg.key).toBe("tiles.done_today");
    expect(tilesFor(makeOverview({ total: 0 })).done.line).toBeNull();
  });

  it("spend: warning only when over the budget, nothing for a null projection", () => {
    const over = tilesFor(
      makeOverview({ spend: { spent_usd: 28.52, budget_usd: 60, projected_usd: 71, over_budget: true } }),
    ).spend;
    expect(over.line).toMatchObject({ msg: { key: "tiles.spend_over" }, tone: "warn", money: { projected: 71, budget: 60 } });
    const under = tilesFor(
      makeOverview({ spend: { spent_usd: 10, budget_usd: 60, projected_usd: 40, over_budget: false } }),
    ).spend;
    expect(under.line).toMatchObject({ msg: { key: "tiles.spend_pace" }, tone: "muted" });
    const nullProjection = tilesFor(
      makeOverview({ spend: { spent_usd: 10, budget_usd: 60, projected_usd: null, over_budget: false } }),
    ).spend;
    expect(nullProjection.line?.msg.key).toBe("tiles.spend_budget");
    const bare = tilesFor(makeOverview({ spend: { spent_usd: 0, budget_usd: null, projected_usd: null, over_budget: false } })).spend;
    expect(bare.line).toBeNull();
    expect(bare.priced).toBe(false);
  });

  it("waiting: leaves out the budget action and takes blocks only from the health", () => {
    const needs = [
      makeNeed({ event_id: 1, waiting_seconds: 7800, unblocks: 1 }),
      makeNeed({ event_id: 2, waiting_seconds: 60, unblocks: 1 }),
      makeNeed({ event_id: 3, waiting_seconds: 99999, unblocks: 5, budget_reached: true }),
    ];
    const t = tilesFor(makeOverview({ needs_you: needs, health: makeHealth("waiting_on_you", { count: 2, blocks_tasks: 2 }) })).waiting;
    expect(t.count).toBe(2);
    expect(t.oldestSeconds).toBe(7800);
    expect(t.line.msg).toEqual({ key: "tiles.waiting_oldest_blocks", count: 2 });
    // Not the sum of unblocks (7): without the health's union there is no "blocks" clause.
    const noHealth = tilesFor(makeOverview({ needs_you: needs, health: makeHealth("on_track") })).waiting;
    expect(noHealth.line.msg.key).toBe("tiles.waiting_oldest");
    expect(tilesFor(makeOverview()).waiting.line.msg.key).toBe("tiles.waiting_none");
  });
});

describe("spendSeries", () => {
  it("accumulates hourly costs and needs two points and some cost", () => {
    expect(spendSeries([{ hour: "2026-12-07T10:00:00Z", cost: 1 }])).toBeNull();
    expect(spendSeries([{ hour: "2026-12-07T11:00:00Z", cost: 2 }, { hour: "2026-12-07T10:00:00Z", cost: 1 }])).toEqual([1, 3]);
    expect(spendSeries([{ hour: "2026-12-07T10:00:00Z", cost: 0 }, { hour: "2026-12-07T11:00:00Z", cost: 0 }])).toBeNull();
  });
});

describe("leadLine", () => {
  it("prefers what the snapshot knows: not active, held, budget, silent; else the overview's state", () => {
    expect(leadLine(makeSnapshot({}, { status: "paused" }), "working")).toBe("paused");
    expect(leadLine(makeSnapshot({}, { status: "paused", never_started: true }), null)).toBe("not_started");
    expect(leadLine(makeSnapshot({}, { status: "completed" }), "working")).toBe("ended");
    expect(leadLine(makeSnapshot({}, { status: "archived" }), null)).toBe("ended");
    expect(leadLine(makeSnapshot({}, { lead_wakes_held: true }), "working")).toBe("held");
    expect(leadLine(makeSnapshot({}, { budget_wakes_held: true }), "working")).toBe("budget_held");
    expect(leadLine(makeSnapshot({}, { lead_stall: makeStall("run_silent") }), "working")).toBe("silent");
    expect(leadLine(makeSnapshot(), "working")).toBe("working");
    expect(leadLine(makeSnapshot(), "waiting_for_run")).toBe("waiting_for_run");
    expect(leadLine(makeSnapshot(), null)).toBeNull();
  });
});

describe("tick", () => {
  it("adds the seconds since the read and never goes below zero", () => {
    expect(tick(60, 1_000, 11_000)).toBe(70);
    expect(tick(60, 5_000, 1_000)).toBe(60);
  });
});

describe("laneView", () => {
  const titles = (id: string) => (id === "t9" ? "From the store" : null);

  it("a free slot is quiet", () => {
    const v = laneView({ slot: 2, run: null }, [], titles);
    expect(v).toMatchObject({ slot: 2, free: true, stall: null, asked: null, cost: null });
  });

  it("a working lane keeps its numbers, hides an empty meter and an unpriced cost", () => {
    const run = makeLaneRun("r1", { acceptance: { met: 3, total: 5, indices: [] }, cost_usd: 1.84, backend_id: "claude", model: "sonnet" });
    const v = laneView({ slot: 1, run }, [], titles);
    expect(v).toMatchObject({ free: false, state: "running", title: "Task r1", acceptance: { met: 3, total: 5 }, cost: 1.84 });
    const bare = laneView({ slot: 1, run: makeLaneRun("r2") }, [], titles);
    expect(bare.acceptance).toBeNull();
    expect(bare.cost).toBeNull();
  });

  it("a review lane keeps its round and falls back to the store title", () => {
    const run = makeLaneRun("r3", { role_label: "Review", review_round: 2, task_title: null, task_id: "t9" });
    const v = laneView({ slot: 4, run }, [], titles);
    expect(v.reviewRound).toBe(2);
    expect(v.title).toBe("From the store");
  });

  it("a stalled lane carries its stall", () => {
    const stall = makeStall("run_silent", { actions: ["nudge", "open_session", "stop"] });
    expect(laneView({ slot: 1, run: makeLaneRun("r4", { stall }) }, [], titles).stall).toBe(stall);
  });

  it("a lane waiting on you shows what the worker asked, not an owner stall", () => {
    const run = makeLaneRun("r5", { status: "needs_attention", stall: makeStall("waiting_on_owner") });
    const asked = makeNeed({ kind: "question", run_id: "r5", summary: "cursor or offset pagination?" });
    const v = laneView({ slot: 3, run }, [asked], titles);
    expect(v.state).toBe("needs-you");
    expect(v.asked).toEqual({ text: "cursor or offset pagination?" });
    expect(v.stall).toBeNull();
    expect(laneView({ slot: 3, run }, [], titles).asked).toEqual({ text: null });
  });
});

describe("stallView", () => {
  const titleOf = (id: string) => (id === "holder" ? "Address autocomplete" : null);

  it("run_silent: silence and the time left, or past", () => {
    const base = { silent_seconds: 840 };
    const left = stallView(makeStall("run_silent", {}, { ...base, deadline_in_seconds: 1080 }), titleOf);
    expect(left.msg.key).toBe("stall.silent_timeout");
    expect(left.durations).toEqual({ silent: 840, timeout: 1080 });
    const past = stallView(makeStall("run_silent", {}, { ...base, deadline_in_seconds: -120 }), titleOf);
    expect(past.msg.key).toBe("stall.silent_overdue");
    expect(past.durations.over).toBe(120);
    expect(stallView(makeStall("run_silent", {}, base), titleOf).msg.key).toBe("stall.silent");
  });

  it("no_run: says how the last run ended", () => {
    const key = (d: Parameters<typeof makeStall>[2]) => stallView(makeStall("no_run", {}, d), titleOf).msg.key;
    expect(key({ last_run_end: "failed" })).toBe("stall.no_run_failed");
    expect(key({ last_run_end: "timed_out" })).toBe("stall.no_run_timed_out");
    expect(key({ last_run_end: "missing_report" })).toBe("stall.no_run_missing_report");
    expect(key({ last_run_end: "stopped" })).toBe("stall.no_run_stopped");
    expect(key({ last_run_end: "completed" })).toBe("stall.no_run_completed");
    expect(key({ last_run_end: "failed", workspace_gone: true })).toBe("stall.no_run_workspace_gone");
    expect(key({})).toBe("stall.no_run");
  });

  it("waiting_on_lease: names the file and who holds it", () => {
    const v = stallView(
      makeStall("waiting_on_lease", {}, { lease_resource: "src/session/store.ts", holder_task_id: "holder" }),
      titleOf,
    );
    expect(v.msg.key).toBe("stall.lease_file_held");
    expect(v.texts).toEqual({ resource: "src/session/store.ts", holder: "Address autocomplete" });
    expect(stallView(makeStall("waiting_on_lease", {}, { lease_resource: "a.ts" }), titleOf).msg.key).toBe("stall.lease_file");
    expect(stallView(makeStall("waiting_on_lease"), titleOf).msg.key).toBe("stall.lease");
  });

  it("waiting_on_owner: approval or an action", () => {
    expect(stallView(makeStall("waiting_on_owner", {}, { approval: true }), titleOf).msg.key).toBe("stall.owner_approval");
    expect(stallView(makeStall("waiting_on_owner"), titleOf).msg.key).toBe("stall.owner_action");
  });

  it("keeps the actions in the order given", () => {
    expect(stallView(makeStall("run_silent", { actions: ["nudge", "open_session", "stop"] }), titleOf).actions).toEqual([
      "nudge",
      "open_session",
      "stop",
    ]);
  });
});

describe("notRunning", () => {
  it("lists tasks stalled with no run, and none that have a lane", () => {
    const stall = makeStall("no_run");
    const snapshot = makeSnapshot({
      in_flight: [
        makeSummary("a", { stall }),
        makeSummary("b", { stall }),
        makeSummary("c", { stall: makeStall("waiting_on_lease") }),
        makeSummary("d"),
      ],
    });
    expect(notRunning(snapshot, new Set(["b"])).map((x) => x.task.id)).toEqual(["a"]);
    expect(notRunning(undefined, new Set())).toEqual([]);
  });
});

describe("waitsView", () => {
  it("one reason per kind", () => {
    expect(waitsView({ kind: "ready", position: 1 }, 0).msg.key).toBe("next.ready_slot");
    expect(waitsView({ kind: "ready", position: 1 }, 2).msg.key).toBe("next.ready_next");
    expect(waitsView({ kind: "slot" }, 0).msg.key).toBe("next.slot");
    const dep = waitsView({ kind: "dependency", tasks: [{ id: "a", title: "Gift card" }, { id: "b", title: "CI secret" }] }, 0);
    expect(dep.msg).toEqual({ key: "next.dependency", count: 2 });
    expect(dep.texts.tasks).toBe("Gift card, CI secret");
    const lease = waitsView(
      { kind: "lease", lease_kind: null, resource: "src/session/store.ts", holder_run_id: null, holder_task_id: null, holder_task_title: "Address autocomplete" },
      0,
    );
    expect(lease.msg.key).toBe("next.lease_held");
    expect(lease.texts).toEqual({ resource: "src/session/store.ts", holder: "Address autocomplete" });
    expect(
      waitsView({ kind: "lease", lease_kind: null, resource: "a.ts", holder_run_id: null, holder_task_id: null, holder_task_title: null }, 0).msg.key,
    ).toBe("next.lease");
    expect(waitsView({ kind: "owner", event_id: 4 }, 0).msg.key).toBe("next.owner");
    const blocked = waitsView({ kind: "blocked", reason: "tax-table access" }, 0);
    expect(blocked.msg.key).toBe("next.blocked");
    expect(blocked.texts.reason).toBe("tax-table access");
    expect(blocked.blocked).toBe(true);
  });
});

describe("needs", () => {
  it("maps kinds, and unknown kinds to a generic row", () => {
    expect(needView(makeNeed({ kind: "approval" }))).toBe("approval");
    expect(needView(makeNeed({ kind: "question" }))).toBe("question");
    expect(needView(makeNeed({ kind: "action" }))).toBe("action");
    expect(needView({ ...makeNeed(), kind: "review_loop_ask" as never })).toBe("other");
  });

  it("says merge only when approving merges in per_task_pr mode", () => {
    expect(approveKey({ merge_after_approval: true })).toBe("needs.approve_merge");
    expect(approveKey({ merge_after_approval: false })).toBe("needs.approve");
    expect(approveKey({ merge_after_approval: true }, "integration_branch")).toBe("needs.approve");
    expect(approveKey({ merge_after_approval: false }, "integration_branch")).toBe("needs.approve");
  });
});

describe("makeLanes", () => {
  it("never has fewer lanes than runs", () => {
    expect(makeLanes(1, [makeLaneRun("a"), makeLaneRun("b")])).toHaveLength(2);
  });
});

describe("blockedOutside", () => {
  it("counts blocked tasks and gives the first reason, or nothing", () => {
    expect(blockedOutside([makeNext("a", { kind: "slot" })])).toBeNull();
    expect(
      blockedOutside([makeNext("a", { kind: "blocked", reason: "x" }), makeNext("b", { kind: "blocked", reason: "y" })]),
    ).toEqual({ count: 2, reason: "x" });
  });
});

describe("leadDecisions", () => {
  it("prefers full overview decisions when present", () => {
    const full = [makeDecision(5, { text: "Full text", reason: "Because" }), makeDecision(4)];
    const snap = makeSnapshot({}, { recent_decisions: [{ event_id: 1, seq: 1, task_id: null, summary: "Old", created_at: "2026-12-07T08:00:00Z" }] });
    expect(leadDecisions(makeOverview({ decisions: full }), snap)).toEqual(full);
  });

  it("falls back to snapshot recent_decisions sorted newest first for older backends", () => {
    const snap = makeSnapshot(
      {},
      {
        recent_decisions: [
          { event_id: 2, seq: 2, task_id: null, summary: "Second", created_at: "2026-12-07T08:00:00Z" },
          { event_id: 5, seq: 5, task_id: null, summary: "Fifth", created_at: "2026-12-07T10:00:00Z" },
          { event_id: 3, seq: 3, task_id: null, summary: "Third", created_at: "2026-12-07T09:00:00Z" },
        ],
      },
    );
    expect(leadDecisions(makeOverview(), snap).map((d) => [d.seq, d.text, d.reason])).toEqual([
      [5, "Fifth", null],
      [3, "Third", null],
      [2, "Second", null],
    ]);
  });

  it("returns empty when neither overview nor snapshot has decisions", () => {
    expect(leadDecisions(makeOverview({ decisions: [] }), makeSnapshot())).toEqual([]);
  });
});

describe("need detail helpers", () => {
  it("falls back to summary when body is absent or blank", () => {
    expect(needFullText(makeNeed({ summary: "Short action" }))).toBe("Short action");
    expect(needFullText(makeNeed({ summary: "Short action", body: null }))).toBe("Short action");
    expect(needFullText(makeNeed({ summary: "Short action", body: "   " }))).toBe("Short action");
    expect(needHasMore(makeNeed({ summary: "Short action" }))).toBe(false);
    expect(needHasMore(makeNeed({ summary: "Short action", body: "Short action" }))).toBe(false);
  });

  it("returns the full body and flags hasMore when truncated or multi-line", () => {
    const truncated = makeNeed({
      summary: "Add vars: NATS_URL, NATS_…",
      body: "Add vars: NATS_URL, NATS_NKEY_SEED, NATS_SUBJECT",
    });
    expect(needFullText(truncated)).toBe("Add vars: NATS_URL, NATS_NKEY_SEED, NATS_SUBJECT");
    expect(needHasMore(truncated)).toBe(true);

    const multiline = makeNeed({
      summary: "Add the CI secret",
      body: "Add the CI secret\nStep 1: open settings\nStep 2: paste token",
    });
    expect(needFullText(multiline)).toBe("Add the CI secret\nStep 1: open settings\nStep 2: paste token");
    expect(needHasMore(multiline)).toBe(true);
  });

  it("builds stable keys preferring event_id, then run_id, then fallback tuple", () => {
    expect(needItemKey(makeNeed({ event_id: 42, run_id: "r1" }), 0)).toBe("event:42");
    expect(needItemKey(makeNeed({ event_id: null, run_id: "r1" }), 0)).toBe("run:r1");
    expect(needItemKey(makeNeed({ event_id: null, run_id: null, task_id: "t1", since: "2026-12-07T09:00:00Z" }), 2)).toBe(
      "action:t1:2026-12-07T09:00:00Z:2",
    );
  });
});
