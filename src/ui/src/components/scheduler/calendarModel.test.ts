import { describe, expect, it } from "vitest";
import type {
  ScheduleCalendar,
  ScheduledTask,
  ScheduledTaskRun,
  TaskProjection,
} from "../../services/tauri";
import {
  addDays,
  attentionTasks,
  bandDays,
  buildAgenda,
  dayIndex,
  isRepeating,
  layoutDay,
  layoutWeek,
  minuteOfDay,
  placeDay,
  viewRange,
  weekDaysForWidth,
} from "./calendarModel";
import type { TaskStatus } from "./schedulerModel";

function makeTask(overrides: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: "t1",
    chat_session_id: "s1",
    workspace_id: "w1",
    repository_id: "r1",
    create_new_session: false,
    create_new_workspace: false,
    kind: "cron",
    name: null,
    prompt: "run the tests",
    reason: null,
    fire_at: null,
    cron_expr: "0 9 * * *",
    recurring: true,
    enabled: true,
    created_at: "2026-10-30T10:00:00Z",
    updated_at: "2026-10-30T10:00:00Z",
    last_fired_at: null,
    next_fire_at: null,
    failure_count: 0,
    last_failed_at: null,
    last_error: null,
    disabled_reason: null,
    backend_id: null,
    model: null,
    human_schedule: null,
    last_run: null,
    ...overrides,
  };
}

/** Local wall-clock instants, so the tests hold in any timezone. */
const at = (d: number, h: number, m = 0) => new Date(2027, 0, d, h, m).getTime();
const iso = (ms: number) => new Date(ms).toISOString();

function projection(taskId: string, fires: number[], extra: Partial<TaskProjection> = {}): TaskProjection {
  return { task_id: taskId, fires: fires.map(iso), truncated: false, paused: false, ...extra };
}

function run(taskId: string, ms: number, error: string | null = null): ScheduledTaskRun {
  return {
    id: `r-${taskId}-${ms}`,
    task_id: taskId,
    workspace_id: "w1",
    chat_session_id: null,
    source: "scheduled",
    fired_at: iso(ms),
    error,
  };
}

function calendar(projections: TaskProjection[], runs: ScheduledTaskRun[] = []): ScheduleCalendar {
  return { from: iso(at(11, 0)), to: iso(at(18, 0)), projections, runs };
}

const active = (): TaskStatus => "active";
const anchor = new Date(2027, 0, 11);
const week = viewRange(anchor, 7).days;

describe("ranges", () => {
  it("builds consecutive local midnights", () => {
    const r = viewRange(anchor, 7);
    expect(r.days).toHaveLength(7);
    expect(r.days.every((d) => d.getHours() === 0 && d.getMinutes() === 0)).toBe(true);
    expect(r.to.getTime()).toBe(addDays(anchor, 7).getTime());
  });

  it("finds the day an instant falls on", () => {
    expect(dayIndex(week, at(13, 23, 59))).toBe(2);
    expect(dayIndex(week, at(18, 0))).toBe(-1);
  });

  it("positions by wall clock", () => {
    expect(minuteOfDay(at(12, 9, 30))).toBe(9 * 60 + 30);
  });

  it("shows three days in a narrow page", () => {
    expect(weekDaysForWidth(900)).toBe(3);
    expect(weekDaysForWidth(1400)).toBe(7);
    expect(weekDaysForWidth(0)).toBe(7);
  });
});

describe("isRepeating", () => {
  const loop = makeTask();
  it("is true for a loop firing more often than every two hours", () => {
    const fires = Array.from({ length: 8 }, (_, i) => at(11, 8 + i));
    expect(isRepeating(loop, fires)).toBe(true);
  });
  it("is false for a daily loop and for one-shots", () => {
    expect(isRepeating(loop, [at(11, 9), at(12, 9), at(13, 9)])).toBe(false);
    const once = makeTask({ kind: "wakeup", recurring: false });
    expect(isRepeating(once, [at(11, 9), at(11, 9, 15), at(11, 9, 30)])).toBe(false);
  });
});

describe("placeDay", () => {
  it("puts overlapping chips side by side and leaves others full width", () => {
    const items = [at(11, 9), at(11, 9, 20), at(11, 14)].map((ms, i) => ({
      key: String(i),
      taskId: String(i),
      atMs: ms,
      state: "upcoming" as const,
      oneShot: false,
    }));
    const placed = placeDay(items);
    expect(placed.map((p) => [p.lane, p.lanes])).toEqual([
      [0, 2],
      [1, 2],
      [0, 1],
    ]);
  });
});

describe("layoutWeek", () => {
  const daily = makeTask({ id: "daily" });
  const ci = makeTask({ id: "ci", cron_expr: "*/15 * * * *" });
  const once = makeTask({ id: "once", kind: "wakeup", recurring: false });
  const tasks = [daily, ci, once];
  const all = new Set(tasks.map((t) => t.id));

  it("draws daily loops as chips and frequent loops as a band", () => {
    const ciFires = Array.from({ length: 12 }, (_, i) => at(11, 15) + i * 15 * 60_000);
    const cal = calendar([
      projection("daily", [at(12, 9), at(13, 9)]),
      projection("ci", ciFires),
      projection("once", [at(11, 16)]),
    ]);
    const w = layoutWeek(cal, week, tasks, all, active);
    expect(w.bands.map((b) => b.taskId)).toEqual(["ci"]);
    expect(w.bands[0].perDay[0]).toBe(12);
    expect(w.items[0].map((i) => [i.taskId, i.oneShot])).toEqual([["once", true]]);
    expect(w.items[1].map((i) => i.taskId)).toEqual(["daily"]);
  });

  it("shows past runs with their result, in time order", () => {
    const cal = calendar(
      [projection("once", [at(11, 16)])],
      [run("daily", at(11, 9)), run("daily", at(11, 6), "npm audit exited 1")],
    );
    const w = layoutWeek(cal, week, tasks, all, active);
    expect(w.items[0].map((i) => i.state)).toEqual(["failed", "ok", "upcoming"]);
  });

  it("marks paused projections and drops filtered-out tasks", () => {
    const cal = calendar([
      projection("daily", [at(12, 2, 30)], { paused: true }),
      projection("once", [at(11, 16)]),
    ]);
    const w = layoutWeek(cal, week, tasks, new Set(["daily"]), active);
    expect(w.items[1][0].state).toBe("paused");
    expect(w.items[0]).toEqual([]);
  });

  it("bands a busy loop from its runs alone", () => {
    const runs = Array.from({ length: 6 }, (_, i) => run("ci", at(11, 8) + i * 15 * 60_000));
    const w = layoutWeek(calendar([], runs), week, tasks, all, active);
    expect(w.bands.map((b) => [b.taskId, b.perDay[0]])).toEqual([["ci", 6]]);
    expect(w.items[0]).toEqual([]);
  });

  it("puts a running band first", () => {
    const fires = (start: number) => Array.from({ length: 4 }, (_, i) => start + i * 30 * 60_000);
    const other = makeTask({ id: "other", cron_expr: "*/30 * * * *" });
    const cal = calendar([projection("other", fires(at(11, 8))), projection("ci", fires(at(11, 9)))]);
    const status = (t: ScheduledTask): TaskStatus => (t.id === "ci" ? "running" : "active");
    const w = layoutWeek(cal, week, [...tasks, other], new Set([...all, "other"]), status);
    expect(w.bands.map((b) => b.taskId)).toEqual(["ci", "other"]);
  });

  it("carries a truncated band to the end of the range", () => {
    const band = { taskId: "ci", perDay: [0, 1440, 576, 0, 0, 0, 0], running: false, paused: false };
    expect(bandDays({ ...band, truncated: true })).toEqual([false, true, true, true, true, true, true]);
    expect(bandDays({ ...band, truncated: false })).toEqual([false, true, true, false, false, false, false]);
  });

  it("is empty without data", () => {
    const w = layoutWeek(null, week, tasks, all, active);
    expect(w.items.flat()).toEqual([]);
    expect(w.bands).toEqual([]);
  });
});

describe("layoutDay", () => {
  it("gives each task with anything that day a lane, soonest first", () => {
    const tasks = [makeTask({ id: "a" }), makeTask({ id: "b" }), makeTask({ id: "c" })];
    const cal = calendar(
      [projection("a", [at(11, 16)]), projection("c", [at(12, 9)])],
      [run("b", at(11, 6), "boom")],
    );
    const lanes = layoutDay(cal, anchor, tasks, new Set(["a", "b", "c"]));
    expect(lanes.map((l) => l.taskId)).toEqual(["b", "a"]);
    expect(lanes[0].runs).toEqual([{ atMs: at(11, 6), ok: false }]);
  });
});

describe("buildAgenda", () => {
  const tasks = [
    makeTask({ id: "daily" }),
    makeTask({ id: "ci", cron_expr: "*/15 * * * *" }),
    makeTask({ id: "paused" }),
  ];
  const all = new Set(tasks.map((t) => t.id));

  it("lists upcoming fires by day and repeating loops once", () => {
    const now = at(11, 14, 20);
    const ciFires = Array.from({ length: 8 }, (_, i) => at(11, 14) + i * 15 * 60_000);
    const cal = calendar([
      projection("daily", [at(11, 9), at(12, 9), at(13, 9)]),
      projection("ci", ciFires),
      projection("paused", [at(12, 2, 30)], { paused: true }),
    ]);
    const a = buildAgenda(cal, tasks, all, now);
    expect(a.repeating.map((r) => [r.taskId, r.atMs, r.more])).toEqual([["ci", at(11, 14, 30), 5]]);
    expect(a.groups.map((g) => [g.day.getDate(), g.rows.map((r) => r.taskId)])).toEqual([
      [12, ["daily"]],
      [13, ["daily"]],
    ]);
  });

  it("caps the number of rows", () => {
    const fires = Array.from({ length: 6 }, (_, i) => at(12 + i, 9));
    const a = buildAgenda(calendar([projection("daily", fires)]), tasks, all, at(11, 0), 2);
    expect(a.groups.flatMap((g) => g.rows)).toHaveLength(2);
  });
});

describe("attentionTasks", () => {
  it("keeps failing and switched-off tasks that pass the filters", () => {
    const tasks = [makeTask({ id: "a" }), makeTask({ id: "b" }), makeTask({ id: "c" })];
    const status = (t: ScheduledTask): TaskStatus =>
      t.id === "a" ? "failing" : t.id === "b" ? "disabled" : "active";
    expect(attentionTasks(tasks, new Set(["a", "c"]), status).map((t) => t.id)).toEqual(["a"]);
  });
});
