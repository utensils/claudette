import { describe, expect, it } from "vitest";
import type { FactoryUsage, TimelineEvent } from "../../../types/factory";
import { makeRun, makeTask } from "../testFixtures";
import { stackedStepPaths } from "./DashboardCharts";
import {
  agentStats,
  cachedShare,
  cumulativeSpend,
  cycleTimes,
  firstPassByTask,
  firstPassRate,
  meanFixRounds,
  median,
  spendByModel,
  spendByRole,
  splitModelKey,
  stageCountsOverTime,
  topTasks,
} from "./dashboardModel";

const T0 = Date.parse("2026-11-27T10:00:00Z");
const min = (n: number) => T0 + n * 60_000;
const iso = (ms: number) => new Date(ms).toISOString();

function move(id: number, task: string, from: TimelineEvent["from"], to: TimelineEvent["to"], at: number): TimelineEvent {
  return {
    id,
    kind: "stage_changed",
    task_id: task,
    run_id: null,
    created_at: iso(at),
    from,
    to,
    action_id: null,
    summary: "",
  };
}

const approve = { verdict: "approve", blocking: [], nits: [], risksChecked: [], summary: "" };
const changes = { ...approve, verdict: "changes_requested" };

function usage(over: Partial<FactoryUsage> = {}): FactoryUsage {
  return {
    spent_usd: 0,
    estimated_usd: 0,
    input_tokens: 0,
    output_tokens: 0,
    cache_read_tokens: 0,
    by_role: [],
    by_task: [],
    ...over,
  };
}

describe("stageCountsOverTime", () => {
  it("replays creation into the backlog and every move, ending at now", () => {
    const tasks = [
      makeTask("a", "f1", { created_at: iso(min(0)) }),
      makeTask("b", "f1", { created_at: iso(min(5)) }),
    ];
    const timeline = [
      move(1, "a", "backlog", "in_flight", min(10)),
      move(2, "a", "in_flight", "in_review", min(20)),
      move(3, "b", "backlog", "in_flight", min(20)),
      move(4, "ghost", "backlog", "in_flight", min(25)),
      move(5, "a", "in_review", "awaiting_approval", min(30)),
      move(6, "a", "awaiting_approval", "done", min(40)),
    ];
    const points = stageCountsOverTime(tasks, timeline, min(60));
    const at = (t: number) => points.find((p) => p.at === t)!.counts;
    expect(at(min(5))).toMatchObject({ backlog: 2, in_flight: 0 });
    // Two changes at the same instant collapse into one point.
    expect(points.filter((p) => p.at === min(20))).toHaveLength(1);
    expect(at(min(20))).toMatchObject({ backlog: 0, in_flight: 1, in_review: 1 });
    expect(at(min(40))).toMatchObject({ in_flight: 1, done: 1, awaiting_approval: 0 });
    expect(points[points.length - 1]).toEqual({ at: min(60), counts: at(min(40)) });
    // The unknown task never counts.
    for (const p of points) {
      expect(Object.values(p.counts).reduce((a, b) => a + b, 0)).toBeLessThanOrEqual(2);
    }
  });

  it("stacks the chart in the same order as the legend with a closed path per stage", () => {
    const points = stageCountsOverTime([makeTask("a", "f1", { created_at: iso(min(0)) })], [], min(10));
    const paths = stackedStepPaths(points);
    expect(paths.backlog.startsWith("M") && paths.backlog.endsWith("Z")).toBe(true);
    expect(Object.keys(paths)).toEqual(["done", "awaiting_approval", "in_review", "in_flight", "backlog"]);
  });
});

describe("cycleTimes and fix rounds", () => {
  it("measures from leaving the backlog to first ready for approval (or done), once", () => {
    const timeline = [
      move(1, "a", "backlog", "in_flight", min(0)),
      move(2, "a", "in_flight", "in_review", min(30)),
      move(3, "a", "in_review", "awaiting_approval", min(45)),
      move(4, "a", "awaiting_approval", "in_flight", min(50)),
      move(5, "a", "in_flight", "in_review", min(70)),
      move(6, "a", "in_review", "awaiting_approval", min(90)),
      // Straight to done without approval.
      move(7, "b", "backlog", "in_flight", min(10)),
      move(8, "b", "in_flight", "in_review", min(15)),
      move(9, "b", "in_review", "awaiting_approval", min(20)),
      // Still working.
      move(10, "c", "backlog", "in_flight", min(0)),
    ];
    const cycles = cycleTimes(timeline);
    expect(cycles.get("a")).toBe(45 * 60_000);
    expect(cycles.get("b")).toBe(10 * 60_000);
    expect(cycles.has("c")).toBe(false);
    expect(median([...cycles.values()])).toBe(27.5 * 60_000);
    expect(median([])).toBeNull();
  });

  it("averages fix rounds over tasks that have run", () => {
    const runs = [
      makeRun("i1", "a"),
      makeRun("f1", "a", { role_kind: "fix" }),
      makeRun("f2", "a", { role_kind: "fix" }),
      makeRun("i2", "b"),
      makeRun("lead", null, { role_kind: "lead" }),
    ];
    expect(meanFixRounds(runs)).toBe(1);
    expect(meanFixRounds([])).toBeNull();
  });
});

describe("first-pass review", () => {
  const review = (id: string, task: string, at: number, report: unknown, over = {}) =>
    makeRun(id, task, { role_kind: "review", created_at: iso(min(at)), report, ...over });

  it("passes on a first-round approval, fails on changes before the first fix", () => {
    const runs = [
      // a: approved first time.
      makeRun("ia", "a", { created_at: iso(min(0)) }),
      review("ra", "a", 10, approve),
      // b: changes, a fix, then approved: failed the first round.
      review("rb1", "b", 10, changes),
      makeRun("fb", "b", { role_kind: "fix", created_at: iso(min(20)) }),
      review("rb2", "b", 30, approve),
      // c: fan-out, one reviewer each way, merge says approve: passed.
      review("rc1", "c", 10, approve),
      review("rc2", "c", 10, changes),
      makeRun("mc", "c", { role_kind: "merge_review", created_at: iso(min(15)), report: approve }),
      // d: fan-out without a merge, one asks for changes: failed.
      review("rd1", "d", 10, approve),
      review("rd2", "d", 11, changes),
      // e: review still running, no verdict: left out.
      review("re", "e", 10, null, { status: "running" }),
      // f: a failed review's report does not count.
      review("rf", "f", 10, approve, { status: "failed" }),
    ];
    expect(Object.fromEntries(firstPassByTask(runs))).toEqual({
      a: "passed",
      b: "failed",
      c: "passed",
      d: "failed",
    });
    expect(firstPassRate(runs)).toBe(0.5);
    expect(firstPassRate([])).toBeNull();
  });
});

describe("agentStats", () => {
  it("groups by role, backend and model with outcomes and a median of settled runs", () => {
    const run = (id: string, minutes: number, over = {}) =>
      makeRun(id, "t", {
        backend_id: "claude",
        model: "opus",
        started_at: iso(min(0)),
        finished_at: iso(min(minutes)),
        ...over,
      });
    const stats = agentStats([
      run("a", 10),
      run("b", 30, { status: "failed" }),
      run("c", 20, { status: "timed_out" }),
      run("d", 0, { status: "running", finished_at: null }),
      run("e", 5, { model: "sonnet" }),
      run("f", 5, { role_kind: "review" }),
    ]);
    expect(stats[0]).toMatchObject({
      roleKind: "implement",
      model: "opus",
      runs: 4,
      completed: 1,
      failed: 1,
      timedOut: 1,
      active: 1,
      medianMs: 20 * 60_000,
    });
    expect(stats).toHaveLength(3);
  });
});

describe("spend selectors", () => {
  const u = usage({
    spent_usd: 7,
    input_tokens: 300,
    cache_read_tokens: 700,
    by_role: [
      { role_kind: "lead", model: "opus", harness: "claude_code", turns: 2, cost: 3, estimated_cost: 0, tokens: 10 },
      { role_kind: "implement", model: "opus", harness: "claude_code", turns: 1, cost: 1, estimated_cost: 0, tokens: 5 },
      { role_kind: "implement", model: "gpt", harness: "codex_app_server", turns: 1, cost: 3, estimated_cost: 3, tokens: 5 },
    ],
    by_task: [
      { task_id: "a", cost: 3, tokens: 5, runs: 1, fix_rounds: 0 },
      { task_id: "b", cost: 0, tokens: 0, runs: 1, fix_rounds: 0 },
    ],
  });

  it("groups by role and by model and harness, keeping the estimated part", () => {
    expect(spendByRole(u).map((g) => [g.key, g.cost, g.estimated])).toEqual([
      ["implement", 4, 3],
      ["lead", 3, 0],
    ]);
    const models = spendByModel(u).map((g) => [splitModelKey(g.key), g.cost]);
    expect(models).toEqual([
      [{ harness: "claude_code", model: "opus" }, 4],
      [{ harness: "codex_app_server", model: "gpt" }, 3],
    ]);
    expect(splitModelKey("\u0000")).toEqual({ harness: null, model: null });
  });

  it("lists the costliest tasks with titles, skipping ones with nothing spent", () => {
    expect(topTasks(u, [makeTask("a", "f1", { title: "Alpha" })])).toEqual([
      { task_id: "a", cost: 3, tokens: 5, runs: 1, fix_rounds: 0, title: "Alpha" },
    ]);
  });

  it("accumulates spend by hour from zero up to now", () => {
    const point = (hour: number, cost: number, est = 0) => ({
      hour: iso(T0 + hour * 3_600_000),
      turns: 1,
      cost,
      estimated_cost: est,
      unpriced_turns: 0,
      tokens: 1,
    });
    const now = T0 + 10 * 3_600_000;
    const series = cumulativeSpend([point(2, 1.5, 0.5), point(0, 1)], now);
    expect(series.map((p) => [p.at, p.cost, p.estimated])).toEqual([
      [T0, 0, 0],
      [T0 + 3_600_000, 1, 0],
      [T0 + 3 * 3_600_000, 2.5, 0.5],
      [now, 2.5, 0.5],
    ]);
    expect(cumulativeSpend([], now)).toEqual([]);
    // The hour still running ends at now, never in the future.
    const midHour = T0 + 2.5 * 3_600_000;
    const live = cumulativeSpend([point(2, 1)], midHour);
    expect(Math.max(...live.map((p) => p.at))).toBe(midHour);
  });

  it("reports the cached share of input-side tokens", () => {
    expect(cachedShare(u)).toBe(0.7);
    expect(cachedShare(usage())).toBeNull();
  });
});
