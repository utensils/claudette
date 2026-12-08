import { describe, expect, it } from "vitest";
import { makeRun, makeTask } from "../testFixtures";
import { health, portfolioRow } from "./portfolioFixtures";
import {
  buildRow,
  buildRows,
  countRows,
  filterRows,
  healthLine,
  inboxSummary,
  portfolioTotals,
  sortRows,
  type PortfolioFormat,
  type PortfolioSources,
} from "./portfolioModel";

const fmt: PortfolioFormat = {
  duration: (s) => `${s}s`,
  pause: (s) => `${s}s paused`,
  usd: (n) => `$${n}`,
};
const src: PortfolioSources = {
  repositoryNames: new Map([["repo-1", "seed-shop"]]),
  tasksByFactory: {},
  runsByFactory: {},
};
const build = (over: Parameters<typeof portfolioRow>[1]) => buildRow(portfolioRow("a", over), src, fmt);

describe("healthLine: one sentence per kind", () => {
  it("on track, with and without an estimate", () => {
    expect(healthLine(health("on_track"), fmt)).toEqual({ key: "health.on_track", params: {} });
    expect(healthLine(health("on_track", { eta_seconds: 90 }), fmt)).toEqual({
      key: "health.on_track_eta",
      params: { duration: "90s" },
    });
  });
  it("waiting on you counts the items", () => {
    expect(healthLine(health("waiting_on_you", { count: 3 }), fmt)).toEqual({
      key: "health.waiting_on_you",
      params: { count: 3 },
    });
  });
  it("budget reached names the amounts and whether the lead is held", () => {
    const d = { spent_usd: 60, budget_usd: 60 };
    expect(healthLine(health("budget", d), fmt)).toEqual({
      key: "health.budget",
      params: { spent: "$60", budget: "$60" },
    });
    expect(healthLine(health("budget", { ...d, held: true }), fmt).key).toBe("health.budget_held");
    expect(healthLine(health("budget"), fmt).key).toBe("health.budget_plain");
  });
  it("stalled gives its cause, or the silent lead", () => {
    expect(healthLine(health("stalled", { cause: "run_silent", longest_seconds: 2400 }), fmt)).toEqual({
      key: "health.stalled_cause.run_silent",
      params: { duration: "2400s" },
    });
    expect(healthLine(health("stalled", { lead: true, longest_seconds: 60 }), fmt).key).toBe("health.stalled_lead");
    expect(healthLine(health("stalled"), fmt).key).toBe("health.stalled_plain");
  });
  it("paused never says who paused", () => {
    expect(healthLine(health("paused", { seconds: 5, by_owner: true }), fmt)).toEqual({
      key: "health.paused_for",
      params: { duration: "5s paused" },
    });
    expect(healthLine(health("paused"), fmt).key).toBe("health.paused");
  });
  it("capacity, draft, done and an older app", () => {
    expect(healthLine(health("capacity", { queued: 2 }), fmt)).toEqual({
      key: "health.capacity_queued",
      params: { count: 2 },
    });
    expect(healthLine(health("capacity"), fmt).key).toBe("health.capacity");
    expect(healthLine(health("never_started"), fmt).key).toBe("health.never_started");
    expect(healthLine(health("done"), fmt).key).toBe("health.done");
    expect(healthLine(null, fmt).key).toBe("health.unknown");
  });
});

describe("buildRow: one view-model per health kind", () => {
  it("on track with workers busy is running, workers against max_workers (never lanes)", () => {
    const r = build({ workers_busy: 2, lanes_busy: 5, max_workers: 3 });
    expect(r.glyph).toBe("running");
    expect(r.workers).toEqual({ busy: 2, max: 3 });
    expect(r.repositoryName).toBe("seed-shop");
  });
  it("on track with nothing running is idle", () => {
    expect(build({ workers_busy: 0 }).glyph).toBe("idle");
  });
  it("waiting on you shows needs-you and the count", () => {
    const r = build({ health: health("waiting_on_you", { count: 3 }), needs_you: 3, needs_you_oldest_seconds: 7800 });
    expect(r.glyph).toBe("needs-you");
    expect(r.needsYou).toBe(3);
    expect(r.oldestSeconds).toBe(7800);
  });
  it("budget reached stays running while workers are busy; its action does not make it needs-you", () => {
    const r = build({ health: health("budget", { spent_usd: 60, budget_usd: 60 }), workers_busy: 1, needs_you: 1 });
    expect(r.glyph).toBe("running");
    expect(r.healthKind).toBe("budget");
  });
  it("stalled keeps the running glyph while a worker holds a slot", () => {
    const r = build({ health: health("stalled", { cause: "run_silent", longest_seconds: 60 }), workers_busy: 1 });
    expect(r.glyph).toBe("running");
    expect(r.health.key).toBe("health.stalled_cause.run_silent");
  });
  it("paused is sleeping, with no busy workers and no 'working on'", () => {
    const sources: PortfolioSources = {
      ...src,
      tasksByFactory: { a: [makeTask("t1", "a")] },
      runsByFactory: { a: [makeRun("r1", "t1", { status: "running", role_kind: "implement" })] },
    };
    const r = buildRow(
      portfolioRow("a", { status: "paused", health: health("paused", { seconds: 10 }), workers_busy: 2 }),
      sources,
      fmt,
    );
    expect(r.glyph).toBe("sleeping");
    expect(r.paused).toBe(true);
    expect(r.workers).toEqual({ busy: 0, max: 3 });
    expect(r.workingOn).toEqual([]);
  });
  it("a draft is idle, never working or stalled", () => {
    const r = build({ health: health("never_started"), never_started: true, workers_busy: 1 });
    expect(r.glyph).toBe("idle");
    expect(r.draft).toBe(true);
    expect(r.workers?.busy).toBe(0);
  });
  it("ended is done", () => {
    expect(build({ health: health("done") }).glyph).toBe("done");
  });
  it("lists the tasks implement and fix runs hold, not review runs", () => {
    const sources: PortfolioSources = {
      ...src,
      tasksByFactory: { a: [makeTask("t1", "a", { title: "Webhooks" }), makeTask("t2", "a", { title: "Docs" })] },
      runsByFactory: {
        a: [
          makeRun("r1", "t1", { status: "running", role_kind: "implement" }),
          makeRun("r2", "t2", { status: "running", role_kind: "review" }),
        ],
      },
    };
    expect(buildRow(portfolioRow("a", { workers_busy: 1 }), sources, fmt).workingOn).toEqual(["Webhooks"]);
  });
});

describe("spend", () => {
  it("is spent against budget with a percentage", () => {
    expect(build({ spent_usd: 28.52, budget_usd: 60 }).spend).toEqual({ spent: 28.52, budget: 60, percent: 48 });
  });
  it("has no percentage without a budget", () => {
    expect(build({ spent_usd: 12.1, budget_usd: null }).spend).toEqual({ spent: 12.1, budget: null, percent: null });
    expect(build({ spent_usd: 12.1, budget_usd: 0 }).spend.percent).toBeNull();
  });
  it("is unknown when the app sends no spend", () => {
    expect(build({ spent_usd: undefined }).spend.spent).toBeNull();
  });
});

describe("rows, counts, sorting, filter", () => {
  const rows = [
    portfolioRow("a", { name: "Alpha", health: health("on_track"), spent_usd: 5 }),
    portfolioRow("b", { name: "Bravo", health: health("waiting_on_you", { count: 3 }), needs_you: 3, spent_usd: 20 }),
    portfolioRow("c", { name: "Charlie", status: "paused", health: health("paused"), spent_usd: 40 }),
    portfolioRow("d", { name: "Delta", status: "completed", health: health("done") }),
    portfolioRow("e", { name: "Echo", health: health("never_started"), never_started: true }),
    portfolioRow("f", { name: "Foxtrot", repository_id: "repo-2", health: health("stalled", { longest_seconds: 5 }) }),
  ];
  const built = buildRows(rows, src, fmt);

  it("lists active and paused factories, not completed or archived", () => {
    expect(built.map((r) => r.name)).toEqual(["Alpha", "Bravo", "Charlie", "Echo", "Foxtrot"]);
  });
  it("can be scoped to one repository", () => {
    expect(buildRows(rows, src, fmt, "repo-2").map((r) => r.name)).toEqual(["Foxtrot"]);
  });
  it("counts active, paused and not started apart", () => {
    expect(countRows(built)).toEqual({ active: 3, paused: 1, notStarted: 1 });
  });
  it("sorts by attention by default: needs you, then most urgent health", () => {
    const names = sortRows(built, { key: "attention", reversed: false }).map((r) => r.name);
    expect(names).toEqual(["Bravo", "Foxtrot", "Alpha", "Charlie", "Echo"]);
  });
  it("sorts by name, spend and health, and reverses", () => {
    const sorted = (key: "name" | "spend" | "health" | "needs", reversed = false) =>
      sortRows(built, { key, reversed }).map((r) => r.name);
    expect(sorted("name")).toEqual(["Alpha", "Bravo", "Charlie", "Echo", "Foxtrot"]);
    expect(sorted("name", true)).toEqual(["Foxtrot", "Echo", "Charlie", "Bravo", "Alpha"]);
    expect(sorted("spend")[0]).toBe("Charlie");
    expect(sorted("needs")[0]).toBe("Bravo");
    expect(sorted("health")[0]).toBe("Bravo");
  });
  it("filters to what needs you", () => {
    expect(filterRows(built, true).map((r) => r.name)).toEqual(["Bravo"]);
    expect(filterRows(built, false)).toHaveLength(5);
  });
  it("does not mutate its input when sorting", () => {
    const copy = [...built];
    sortRows(built, { key: "name", reversed: true });
    expect(built).toEqual(copy);
  });
});

describe("portfolioTotals", () => {
  it("sums workers of running factories, needs, done and spend", () => {
    const built = buildRows(
      [
        portfolioRow("a", { workers_busy: 2, max_workers: 3, needs_you: 3, done: 3, total: 14, spent_usd: 28.5, budget_usd: 60 }),
        portfolioRow("b", { workers_busy: 1, max_workers: 2, done: 4, total: 9, spent_usd: 12, budget_usd: 40 }),
        portfolioRow("c", { status: "paused", health: health("paused"), max_workers: 5, done: 7, total: 12, spent_usd: 1, budget_usd: 10 }),
      ],
      src,
      fmt,
    );
    expect(portfolioTotals(built)).toEqual({
      workers: { busy: 3, max: 5 },
      needsYou: 3,
      done: { done: 14, total: 35 },
      spent: 41.5,
      budget: 110,
    });
  });
  it("has no total budget when any factory has none", () => {
    const built = buildRows(
      [portfolioRow("a", { spent_usd: 1, budget_usd: 10 }), portfolioRow("b", { spent_usd: 2, budget_usd: null })],
      src,
      fmt,
    );
    expect(portfolioTotals(built).spent).toBe(3);
    expect(portfolioTotals(built).budget).toBeNull();
  });
  it("is empty for no rows", () => {
    expect(portfolioTotals([])).toEqual({ workers: null, needsYou: 0, done: null, spent: null, budget: null });
  });
});

describe("inboxSummary", () => {
  it("is empty when nothing needs you", () => {
    const s = inboxSummary(buildRows([portfolioRow("a")], src, fmt));
    expect(s).toEqual({ total: 0, perFactory: [], oldestSeconds: null, target: null });
  });
  it("names the one factory when everything is in it", () => {
    const s = inboxSummary(
      buildRows([portfolioRow("a", { name: "Checkout", needs_you: 3, needs_you_oldest_seconds: 7800 }), portfolioRow("b")], src, fmt),
    );
    expect(s.total).toBe(3);
    expect(s.perFactory).toEqual([{ factoryId: "a", name: "Checkout", count: 3 }]);
    expect(s.oldestSeconds).toBe(7800);
    expect(s.target).toBe("a");
  });
  it("counts per factory when several wait, opens the one with most (oldest breaks a tie)", () => {
    const s = inboxSummary(
      buildRows(
        [
          portfolioRow("a", { name: "A", needs_you: 1, needs_you_oldest_seconds: 100 }),
          portfolioRow("b", { name: "B", needs_you: 2, needs_you_oldest_seconds: 50 }),
          portfolioRow("c", { name: "C", needs_you: 2, needs_you_oldest_seconds: 900 }),
        ],
        src,
        fmt,
      ),
    );
    expect(s.total).toBe(5);
    expect(s.perFactory.map((f) => f.name)).toEqual(["C", "B", "A"]);
    expect(s.oldestSeconds).toBe(900);
    expect(s.target).toBe("c");
  });
});
