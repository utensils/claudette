import type { ScheduleCalendar, ScheduledTask } from "../../services/tauri";
import { type TaskStatus, needsAttention } from "./schedulerModel";

/** Which of the page's three layouts is showing. UI state, never persisted. */
export type SchedulerView = "week" | "day" | "list";

/** A loop that fires more often than this is drawn as a band, not chips. */
export const REPEATING_GAP_MS = 2 * 60 * 60 * 1000;

/** Minutes a chip covers on the week grid (18px at 22px an hour). Chips
 *  closer than this in one day are laid side by side. */
export const CHIP_MINUTES = 50;

const DAY_MS = 24 * 60 * 60 * 1000;

/** Local midnight on the day of `ms`. */
export function startOfDay(ms: number): Date {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

/** The local midnight `n` calendar days after `day`. Built from date parts,
 *  not by adding 24h, so a DST change can't shift it off midnight. */
export function addDays(day: Date, n: number): Date {
  return new Date(day.getFullYear(), day.getMonth(), day.getDate() + n);
}

/** Calendar range for a view: `days` local days starting at `anchor`. */
export function viewRange(anchor: Date, days: number): { from: Date; to: Date; days: Date[] } {
  const list = Array.from({ length: days }, (_, i) => addDays(anchor, i));
  return { from: list[0], to: addDays(anchor, days), days: list };
}

/** Index of the day in `days` that `ms` falls on, or -1. */
export function dayIndex(days: readonly Date[], ms: number): number {
  const start = startOfDay(ms).getTime();
  return days.findIndex((d) => d.getTime() === start);
}

/** Local wall-clock minutes since midnight. Positions by the clock, not by
 *  elapsed time, so 09:00 sits at 09:00 on a 23- or 25-hour day. */
export function minuteOfDay(ms: number): number {
  const d = new Date(ms);
  return d.getHours() * 60 + d.getMinutes();
}

/** Whether a task fires often enough to be a band: the median gap between
 *  its fires in range is under two hours. */
export function isRepeating(task: ScheduledTask, firesMs: readonly number[]): boolean {
  if (task.kind !== "cron" || !task.recurring || firesMs.length < 3) return false;
  const gaps = firesMs.slice(1).map((ms, i) => ms - firesMs[i]).sort((a, b) => a - b);
  return gaps[Math.floor(gaps.length / 2)] < REPEATING_GAP_MS;
}

/** What a chip says about a fire. */
export type FireState = "upcoming" | "paused" | "ok" | "failed";

export interface CalendarItem {
  /** Stable React key. */
  key: string;
  taskId: string;
  atMs: number;
  state: FireState;
  oneShot: boolean;
  /** Recorded run id, for past fires. */
  runId?: string;
}

export interface PlacedItem extends CalendarItem {
  /** Side-by-side slot among chips that overlap in time. */
  lane: number;
  lanes: number;
}

export interface Band {
  taskId: string;
  /** Fires per day index; 0 where the loop doesn't fire. */
  perDay: number[];
  running: boolean;
  paused: boolean;
  truncated: boolean;
}

/**
 * Which days a band covers. A truncated projection (the backend caps fires
 * per task, which an every-minute loop reaches in about a day and a half)
 * still fires after its last returned fire, so the band runs to the end of
 * the range instead of looking like the loop stops.
 */
export function bandDays(band: Band): boolean[] {
  const first = band.perDay.findIndex((c) => c > 0);
  return band.perDay.map((count, i) => count > 0 || (band.truncated && first >= 0 && i > first));
}

export interface WeekLayout {
  days: Date[];
  /** Chips per day, time order, with overlap lanes. */
  items: PlacedItem[][];
  bands: Band[];
}

function isOneShot(task: ScheduledTask): boolean {
  return !(task.kind === "cron" && task.recurring);
}

/** Lay chips that overlap in time side by side. Items must be sorted. */
export function placeDay(items: readonly CalendarItem[], spanMinutes = CHIP_MINUTES): PlacedItem[] {
  const placed: PlacedItem[] = [];
  let cluster: PlacedItem[] = [];
  let clusterEnd = -Infinity;
  const laneEnds: number[] = [];
  const flush = () => {
    const lanes = Math.max(1, ...cluster.map((c) => c.lane + 1));
    for (const c of cluster) c.lanes = lanes;
    cluster = [];
    laneEnds.length = 0;
  };
  for (const item of items) {
    const start = minuteOfDay(item.atMs);
    if (start >= clusterEnd) flush();
    let lane = laneEnds.findIndex((end) => end <= start);
    if (lane === -1) lane = laneEnds.length;
    laneEnds[lane] = start + spanMinutes;
    const p: PlacedItem = { ...item, lane, lanes: 1 };
    cluster.push(p);
    placed.push(p);
    clusterEnd = Math.max(clusterEnd, start + spanMinutes);
  }
  flush();
  return placed;
}

/**
 * Turn a calendar payload into the week grid: chips per day (past runs with
 * their result, future fires projected) and a band per repeating loop.
 * `visible` limits it to the tasks the filters let through.
 */
export function layoutWeek(
  calendar: ScheduleCalendar | null,
  days: Date[],
  tasks: readonly ScheduledTask[],
  visible: ReadonlySet<string>,
  statusOf: (task: ScheduledTask) => TaskStatus,
): WeekLayout {
  const perDay: CalendarItem[][] = days.map(() => []);
  const bands: Band[] = [];
  if (!calendar) return { days, items: perDay.map(() => []), bands };
  const byId = new Map(tasks.map((t) => [t.id, t]));

  // Gather each visible task's fires and runs, then decide per task whether
  // it's a band. Runs count too, so a busy loop's past day is a band even
  // when nothing is projected (a past week, or after it was paused).
  const fires = new Map<string, { ms: number[]; paused: boolean; truncated: boolean }>();
  for (const p of calendar.projections) {
    const task = byId.get(p.task_id);
    if (!task || !visible.has(task.id)) continue;
    const ms = p.fires.map((f) => Date.parse(f)).filter((v) => !Number.isNaN(v));
    fires.set(task.id, { ms, paused: p.paused, truncated: p.truncated });
  }
  const runs = new Map<string, typeof calendar.runs>();
  for (const run of calendar.runs) {
    const task = byId.get(run.task_id);
    if (!task || !visible.has(task.id)) continue;
    const list = runs.get(task.id) ?? [];
    list.push(run);
    runs.set(task.id, list);
  }

  for (const taskId of new Set([...fires.keys(), ...runs.keys()])) {
    const task = byId.get(taskId);
    if (!task) continue;
    const projected = fires.get(taskId);
    const past = runs.get(taskId) ?? [];
    const pastMs = past.map((r) => Date.parse(r.fired_at));
    const all = [...pastMs, ...(projected?.ms ?? [])].sort((a, b) => a - b);

    if (isRepeating(task, all)) {
      const counts = days.map(() => 0);
      for (const ms of all) {
        const i = dayIndex(days, ms);
        if (i >= 0) counts[i] += 1;
      }
      bands.push({
        taskId,
        perDay: counts,
        running: statusOf(task) === "running",
        paused: projected?.paused ?? false,
        truncated: projected?.truncated ?? false,
      });
      continue;
    }
    for (const ms of projected?.ms ?? []) {
      const i = dayIndex(days, ms);
      if (i < 0) continue;
      perDay[i].push({
        key: `f:${taskId}:${ms}`,
        taskId,
        atMs: ms,
        state: projected?.paused ? "paused" : "upcoming",
        oneShot: isOneShot(task),
      });
    }
    past.forEach((run, n) => {
      const i = dayIndex(days, pastMs[n]);
      if (i < 0) return;
      perDay[i].push({
        key: `r:${run.id}`,
        taskId,
        atMs: pastMs[n],
        state: run.error ? "failed" : "ok",
        oneShot: isOneShot(task),
        runId: run.id,
      });
    });
  }

  bands.sort((a, b) => Number(b.running) - Number(a.running));
  return {
    days,
    items: perDay.map((list) => placeDay([...list].sort((a, b) => a.atMs - b.atMs))),
    bands,
  };
}

export interface DayLane {
  taskId: string;
  /** Upcoming (or paused) fire instants that day. */
  fires: number[];
  /** Past runs that day. */
  runs: { atMs: number; ok: boolean }[];
  paused: boolean;
  truncated: boolean;
}

/** One lane per visible task with anything on `day`, soonest first. */
export function layoutDay(
  calendar: ScheduleCalendar | null,
  day: Date,
  tasks: readonly ScheduledTask[],
  visible: ReadonlySet<string>,
): DayLane[] {
  if (!calendar) return [];
  const start = day.getTime();
  const end = addDays(day, 1).getTime();
  const lanes = new Map<string, DayLane>();
  const lane = (taskId: string): DayLane => {
    let l = lanes.get(taskId);
    if (!l) {
      l = { taskId, fires: [], runs: [], paused: false, truncated: false };
      lanes.set(taskId, l);
    }
    return l;
  };
  for (const p of calendar.projections) {
    if (!visible.has(p.task_id)) continue;
    for (const f of p.fires) {
      const ms = Date.parse(f);
      if (ms >= start && ms < end) {
        const l = lane(p.task_id);
        l.fires.push(ms);
        l.paused = p.paused;
        l.truncated = p.truncated;
      }
    }
  }
  for (const r of calendar.runs) {
    if (!visible.has(r.task_id)) continue;
    const ms = Date.parse(r.fired_at);
    if (ms >= start && ms < end) lane(r.task_id).runs.push({ atMs: ms, ok: !r.error });
  }
  const known = new Set(tasks.map((t) => t.id));
  const first = (l: DayLane) => Math.min(...l.fires, ...l.runs.map((r) => r.atMs));
  return [...lanes.values()].filter((l) => known.has(l.taskId)).sort((a, b) => first(a) - first(b));
}

export interface AgendaRow {
  key: string;
  taskId: string;
  atMs: number;
  /** For a repeating loop: how many more times it fires that day. */
  more: number;
}

export interface AgendaGroup {
  day: Date;
  rows: AgendaRow[];
}

export interface Agenda {
  /** Repeating loops, once each, with their next fire. */
  repeating: AgendaRow[];
  groups: AgendaGroup[];
}

/**
 * The "Up next" list: fires after `now` grouped by local day. A repeating
 * loop shows once, at the top, rather than once per fire. Capped at `limit`
 * rows so a busy week stays scannable.
 */
export function buildAgenda(
  calendar: ScheduleCalendar | null,
  tasks: readonly ScheduledTask[],
  visible: ReadonlySet<string>,
  now: number,
  limit = 24,
): Agenda {
  const out: Agenda = { repeating: [], groups: [] };
  if (!calendar) return out;
  const byId = new Map(tasks.map((t) => [t.id, t]));
  const rows: AgendaRow[] = [];
  for (const p of calendar.projections) {
    const task = byId.get(p.task_id);
    if (!task || !visible.has(task.id) || p.paused) continue;
    const fires = p.fires.map((f) => Date.parse(f)).filter((ms) => ms >= now);
    if (fires.length === 0) continue;
    if (isRepeating(task, p.fires.map((f) => Date.parse(f)))) {
      const sameDay = startOfDay(fires[0]).getTime();
      const more = fires.filter((ms) => startOfDay(ms).getTime() === sameDay).length - 1;
      out.repeating.push({ key: `rep:${task.id}`, taskId: task.id, atMs: fires[0], more });
      continue;
    }
    for (const ms of fires) rows.push({ key: `${task.id}:${ms}`, taskId: task.id, atMs: ms, more: 0 });
  }
  out.repeating.sort((a, b) => a.atMs - b.atMs);
  rows.sort((a, b) => a.atMs - b.atMs);
  for (const row of rows.slice(0, limit)) {
    const day = startOfDay(row.atMs);
    const last = out.groups[out.groups.length - 1];
    if (last && last.day.getTime() === day.getTime()) last.rows.push(row);
    else out.groups.push({ day, rows: [row] });
  }
  return out;
}

/** Tasks that need the user: failing, or switched off by an error. */
export function attentionTasks(
  tasks: readonly ScheduledTask[],
  visible: ReadonlySet<string>,
  statusOf: (task: ScheduledTask) => TaskStatus,
): ScheduledTask[] {
  return tasks.filter((t) => visible.has(t.id) && needsAttention(statusOf(t)));
}

/** Days the week view shows for a page this wide. */
export function weekDaysForWidth(width: number): number {
  return width > 0 && width < 1100 ? 3 : 7;
}

/** Whole days between two local midnights (DST-safe). */
export function daysBetween(a: Date, b: Date): number {
  return Math.round((b.getTime() - a.getTime()) / DAY_MS);
}
