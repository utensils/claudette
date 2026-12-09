// Pure selectors behind the Tracks view: one row per task on a shared time
// axis, one segment per run, markers and spans from the timeline. Every
// function takes `now` so tests pin time.
import type {
  FactoryRun,
  FactoryTask,
  Lane,
  NeedItem,
  NextItem,
  ReviewVerdict,
  RunStatus,
  TaskStage,
  TimelineEvent,
  UsageTotals,
} from "../../../types/factory";

export const ZOOM_PRESETS = ["1h", "6h", "24h", "all"] as const;
export type Zoom = (typeof ZOOM_PRESETS)[number];

const HOUR = 3_600_000;
const ZOOM_MS: Record<Exclude<Zoom, "all">, number> = { "1h": HOUR, "6h": 6 * HOUR, "24h": 24 * HOUR };

/** Rows shown before "Show more"; each click adds this many again. */
export const TRACK_ROW_PAGE = 50;

/**
 * Milliseconds since the epoch for a stored timestamp: RFC 3339, or
 * SQLite's naive `YYYY-MM-DD HH:MM:SS[.f]`, which is UTC. `null` when it
 * does not parse.
 */
export function parseTime(text: string | null | undefined): number | null {
  if (!text) return null;
  const trimmed = text.trim();
  const naive = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(\.\d+)?$/.test(trimmed);
  const ms = Date.parse(naive ? `${trimmed.replace(" ", "T")}Z` : trimmed);
  return Number.isNaN(ms) ? null : ms;
}

const UNSETTLED: readonly RunStatus[] = ["queued", "running", "needs_attention"];

export function isUnsettled(status: RunStatus): boolean {
  return UNSETTLED.includes(status);
}

/** The verdict in a stored reviewer report, if it has one. */
export function reportVerdict(report: unknown): ReviewVerdict | null {
  if (!report || typeof report !== "object") return null;
  const v = (report as { verdict?: unknown }).verdict;
  return v === "approve" || v === "changes_requested" ? v : null;
}

export interface TrackSegment {
  run: FactoryRun;
  start: number;
  end: number;
  /** Still queued, running or waiting on attention: it ends at `now`. */
  live: boolean;
  /** Queued and not started: drawn from `created_at`. */
  queued: boolean;
  /** Overlapping runs on one task (fan-out reviewers) get their own lane. */
  lane: number;
  /** 1-based for `fix` runs, in start order; `null` otherwise. */
  fixRound: number | null;
  verdict: ReviewVerdict | null;
  usage: UsageTotals | null;
}

export type TrackMarker =
  | { kind: "stage"; at: number; to: TaskStage; from: TaskStage | null }
  | { kind: "verdict"; at: number; verdict: ReviewVerdict; runId: string };

export interface TrackSpan {
  kind: "attention" | "waiting_on_you";
  start: number;
  end: number;
  live: boolean;
  /** The owner action's text, for `waiting_on_you`. */
  label: string | null;
}

export interface TrackRow {
  task: FactoryTask;
  segments: TrackSegment[];
  markers: TrackMarker[];
  spans: TrackSpan[];
  lanes: number;
  /** Earliest segment start; `null` for a task that never ran. */
  firstStart: number | null;
}

export interface TracksInput {
  tasks: readonly FactoryTask[];
  runs: readonly FactoryRun[];
  timeline: readonly TimelineEvent[];
  runUsage: ReadonlyMap<string, UsageTotals>;
  now: number;
}

/** Greedy interval partitioning: each segment gets the lowest lane free at its start. */
function assignLanes(segments: TrackSegment[]): number {
  const laneEnds: number[] = [];
  for (const seg of [...segments].sort((a, b) => a.start - b.start || a.end - b.end)) {
    let lane = laneEnds.findIndex((end) => end <= seg.start);
    if (lane === -1) {
      lane = laneEnds.length;
      laneEnds.push(seg.end);
    } else {
      laneEnds[lane] = seg.end;
    }
    seg.lane = lane;
  }
  return Math.max(1, laneEnds.length);
}

function segmentFor(run: FactoryRun, now: number, runUsage: ReadonlyMap<string, UsageTotals>): TrackSegment | null {
  const started = parseTime(run.started_at);
  const created = parseTime(run.created_at);
  const start = started ?? created;
  if (start === null) return null;
  const live = isUnsettled(run.status);
  const finished = parseTime(run.finished_at);
  const end = live ? now : (finished ?? start);
  return {
    run,
    start,
    end: Math.max(start, end),
    live,
    queued: started === null,
    lane: 0,
    fixRound: null,
    verdict:
      (run.role_kind === "review" || run.role_kind === "merge_review") && run.status === "completed"
        ? reportVerdict(run.report)
        : null,
    usage: runUsage.get(run.id) ?? null,
  };
}

/**
 * One row per task. Lead runs (no task) are left out. Rows with runs come
 * first, by their first run's start; tasks that never ran follow in board
 * order.
 */
export function buildTrackRows({ tasks, runs, timeline, runUsage, now }: TracksInput): TrackRow[] {
  const runsByTask = new Map<string, FactoryRun[]>();
  for (const run of runs) {
    if (!run.task_id || run.role_kind === "lead") continue;
    const list = runsByTask.get(run.task_id) ?? [];
    list.push(run);
    runsByTask.set(run.task_id, list);
  }
  const runById = new Map(runs.map((r) => [r.id, r]));

  // Owner actions still open: an `owner_action` with no `owner_action_done` naming it.
  const doneActions = new Set(
    timeline.filter((e) => e.kind === "owner_action_done" && e.action_id !== null).map((e) => e.action_id),
  );

  const rows = tasks.map((task): TrackRow => {
    const segments = (runsByTask.get(task.id) ?? [])
      .map((r) => segmentFor(r, now, runUsage))
      .filter((s): s is TrackSegment => s !== null)
      .sort((a, b) => a.start - b.start);
    let fix = 0;
    for (const seg of segments) {
      if (seg.run.role_kind === "fix") seg.fixRound = ++fix;
    }
    const lanes = assignLanes(segments);

    const markers: TrackMarker[] = [];
    const spans: TrackSpan[] = [];
    for (const seg of segments) {
      if (seg.verdict) markers.push({ kind: "verdict", at: seg.end, verdict: seg.verdict, runId: seg.run.id });
    }
    const attentionOpen = new Map<string, number>();
    for (const e of timeline) {
      const at = parseTime(e.created_at);
      if (at === null) continue;
      if (e.kind === "stage_changed" && e.task_id === task.id && e.to) {
        markers.push({ kind: "stage", at, to: e.to, from: e.from });
      } else if (e.kind === "needs_attention" && e.run_id && runById.get(e.run_id)?.task_id === task.id) {
        if (!attentionOpen.has(e.run_id)) attentionOpen.set(e.run_id, at);
      } else if (e.kind === "attention_cleared" && e.run_id && attentionOpen.has(e.run_id)) {
        spans.push({ kind: "attention", start: attentionOpen.get(e.run_id)!, end: at, live: false, label: null });
        attentionOpen.delete(e.run_id);
      } else if (e.kind === "owner_action" && e.task_id === task.id && !doneActions.has(e.id)) {
        spans.push({ kind: "waiting_on_you", start: at, end: now, live: true, label: e.summary || null });
      }
    }
    // Attention never cleared: it lasts until the run settled, or until now.
    for (const [runId, start] of attentionOpen) {
      const run = runById.get(runId);
      const live = !run || isUnsettled(run.status);
      const end = live ? now : (parseTime(run.finished_at) ?? now);
      spans.push({ kind: "attention", start, end: Math.max(start, end), live, label: null });
    }
    markers.sort((a, b) => a.at - b.at);
    spans.sort((a, b) => a.start - b.start);
    return {
      task,
      segments,
      markers,
      spans,
      lanes,
      firstStart: segments.length > 0 ? segments[0].start : null,
    };
  });

  return rows.sort((a, b) => {
    if (a.firstStart !== null && b.firstStart !== null) return a.firstStart - b.firstStart;
    if (a.firstStart !== null) return -1;
    if (b.firstStart !== null) return 1;
    return a.task.sort_order - b.task.sort_order || a.task.created_at.localeCompare(b.task.created_at);
  });
}

export interface TimeWindow {
  start: number;
  end: number;
}

/**
 * The visible range. A preset ends a little after `now`, so the "now" line
 * sits inside the chart; "all" starts at the earliest segment, marker or
 * span (or an hour ago when nothing has happened).
 */
export function timeWindow(zoom: Zoom, rows: readonly TrackRow[], now: number): TimeWindow {
  let earliest = now;
  if (zoom === "all") {
    for (const row of rows) {
      for (const s of row.segments) earliest = Math.min(earliest, s.start);
      for (const m of row.markers) earliest = Math.min(earliest, m.at);
      for (const s of row.spans) earliest = Math.min(earliest, s.start);
    }
  }
  return windowFor(zoom, earliest, now);
}

/** The window for a preset; `earliest` only matters for "all". `pad` is the share of the span drawn after "now". */
export function windowFor(zoom: Zoom, earliest: number, now: number, pad = 0.03): TimeWindow {
  const span = zoom === "all" ? Math.max(now - earliest, HOUR) : ZOOM_MS[zoom];
  return { start: now - span, end: now + span * pad };
}

/** Where `t` falls in the window, as a percentage clamped to 0..100. */
export function percentAt(t: number, w: TimeWindow): number {
  const ratio = (t - w.start) / (w.end - w.start);
  return Math.min(100, Math.max(0, ratio * 100));
}

/** Whether `[start, end]` overlaps the window at all. */
export function inWindow(start: number, end: number, w: TimeWindow): boolean {
  return end >= w.start && start <= w.end;
}

/** Evenly spaced tick times inside the window, on round boundaries. */
export function axisTicks(w: TimeWindow, target = 6): number[] {
  const span = w.end - w.start;
  const steps = [5, 10, 15, 30, 60, 120, 180, 360, 720, 1440, 2880, 10080].map((m) => m * 60_000);
  const step = steps.find((s) => span / s <= target) ?? steps[steps.length - 1];
  const ticks: number[] = [];
  for (let t = Math.ceil(w.start / step) * step; t <= w.end; t += step) ticks.push(t);
  return ticks;
}

/** Whole hours and minutes (or seconds under a minute) of a duration. */
export function durationParts(ms: number): { h: number; m: number; s: number } {
  const total = Math.max(0, Math.round(ms / 1000));
  return { h: Math.floor(total / 3600), m: Math.floor((total % 3600) / 60), s: total % 60 };
}

// ---------------------------------------------------------------------------
// By task: rows with nothing to draw collapse into one line.
// ---------------------------------------------------------------------------

/**
 * Rows with something to draw in the window (a run, a waiting-on-you or
 * attention span, a stage or verdict marker), and how many others were left out.
 */
export function splitIdleRows(rows: readonly TrackRow[], w: TimeWindow): { active: TrackRow[]; idle: number } {
  const active = rows.filter(
    (row) =>
      row.segments.some((s) => inWindow(s.start, s.end, w)) ||
      row.spans.some((s) => inWindow(s.start, s.end, w)) ||
      row.markers.some((m) => inWindow(m.at, m.at, w)),
  );
  return { active, idle: rows.length - active.length };
}

// ---------------------------------------------------------------------------
// By worker: one row per slot, then the lead, then the owner.
// ---------------------------------------------------------------------------

/** How a run bar reads; carried by its outline, never by fill alone. */
export type BarState = "finished" | "running" | "stalled" | "waiting";

export interface WorkerBar {
  run: FactoryRun;
  /** 1-based worker slot. */
  slot: number;
  taskTitle: string;
  start: number;
  end: number;
  live: boolean;
  queued: boolean;
  state: BarState;
  /** Appended to the title: a reviewer's or a fix run's bar says so. */
  suffix: "review" | "fix" | null;
}

export interface LeadBar {
  run: FactoryRun;
  start: number;
  end: number;
  live: boolean;
}

export interface YouBar {
  /** The timeline event or the need's event id; stable across reloads. */
  key: string;
  label: string;
  /** An approval asks for a decision (solid); anything else is a task to do (dashed). */
  approval: boolean;
  taskId: string | null;
  start: number;
  end: number;
  /** Stacked sub-row (0-based) when asks overlap. */
  row: number;
}

export interface UpNextBar {
  taskId: string;
  title: string;
  slot: number;
  start: number;
  end: number;
}

export interface WorkerTracks {
  /** Index 0 is slot 1. */
  slots: WorkerBar[][];
  lead: LeadBar[];
  you: YouBar[];
  youRows: number;
  upNext: UpNextBar[];
  /** Earliest start of anything drawn, for the "All" window. */
  earliest: number;
}

export interface WorkerTracksInput {
  tasks: readonly FactoryTask[];
  runs: readonly FactoryRun[];
  timeline: readonly TimelineEvent[];
  /** The overview's lanes (1-based `slot`); empty without an overview. */
  lanes: readonly Lane[];
  needsYou: readonly NeedItem[];
  upNext: readonly NextItem[];
  /** Worker slots; the overview's `max_workers`, never the lane count. */
  maxWorkers: number;
  now: number;
}

const DEFAULT_NEXT_MS = 30 * 60_000;

const overlaps = (a: { start: number; end: number }, b: { start: number; end: number }) =>
  a.start < b.end && b.start < a.end;

/**
 * Slot of every non-lead run. A live run in an overview lane keeps the
 * lane's slot, so this view and the overview agree. Every other run, in
 * start order, takes the lowest slot with nothing overlapping it (the rule
 * the overview uses for live lanes). Each member of a review panel takes
 * its own slot.
 */
export function assignWorkerSlots(
  runs: readonly { id: string; start: number; end: number; live: boolean }[],
  lanes: readonly Lane[],
): Map<string, number> {
  const slotOf = new Map<string, number>();
  const taken = new Map<number, { start: number; end: number }[]>();
  const put = (slot: number, iv: { start: number; end: number }) => {
    const list = taken.get(slot) ?? [];
    list.push(iv);
    taken.set(slot, list);
  };
  const pinned = new Map<string, number>();
  for (const lane of lanes) if (lane.run) pinned.set(lane.run.run_id, lane.slot);
  for (const r of runs) {
    const slot = r.live ? pinned.get(r.id) : undefined;
    if (slot !== undefined) {
      slotOf.set(r.id, slot);
      put(slot, r);
    }
  }
  for (const r of [...runs].sort((a, b) => a.start - b.start || a.end - b.end)) {
    if (slotOf.has(r.id)) continue;
    let slot = 1;
    while ((taken.get(slot) ?? []).some((iv) => overlaps(iv, r))) slot++;
    slotOf.set(r.id, slot);
    put(slot, r);
  }
  return slotOf;
}

/** Greedy packing of `[start, end]` spans into the fewest stacked rows. */
function packRows<T extends { start: number; end: number }>(items: T[]): number[] {
  const ends: number[] = [];
  const rows = new Map<T, number>();
  for (const it of [...items].sort((a, b) => a.start - b.start)) {
    let row = ends.findIndex((e) => e <= it.start);
    if (row === -1) {
      row = ends.length;
      ends.push(it.end);
    } else {
      ends[row] = it.end;
    }
    rows.set(it, row);
  }
  return items.map((it) => rows.get(it) ?? 0);
}

export function buildWorkerTracks({
  tasks,
  runs,
  timeline,
  lanes,
  needsYou,
  upNext,
  maxWorkers,
  now,
}: WorkerTracksInput): WorkerTracks {
  const titleOf = new Map(tasks.map((t) => [t.id, t.title]));
  const silent = new Set(
    lanes.flatMap((l) => (l.run?.stall?.cause === "run_silent" ? [l.run.run_id] : [])),
  );

  const timed: WorkerBar[] = [];
  const lead: LeadBar[] = [];
  for (const run of runs) {
    const started = parseTime(run.started_at);
    const start = started ?? parseTime(run.created_at);
    if (start === null) continue;
    const live = isUnsettled(run.status);
    const end = Math.max(start, live ? now : (parseTime(run.finished_at) ?? start));
    if (run.role_kind === "lead") {
      lead.push({ run, start, end, live });
      continue;
    }
    if (!run.task_id) continue;
    const state: BarState =
      run.status === "needs_attention"
        ? "waiting"
        : live && silent.has(run.id)
          ? "stalled"
          : live
            ? "running"
            : "finished";
    timed.push({
      run,
      slot: 0,
      taskTitle: titleOf.get(run.task_id) ?? run.task_id,
      start,
      end,
      live,
      queued: started === null,
      state,
      suffix:
        run.role_kind === "review" || run.role_kind === "merge_review"
          ? "review"
          : run.role_kind === "fix"
            ? "fix"
            : null,
    });
  }
  lead.sort((a, b) => a.start - b.start);

  const slotOf = assignWorkerSlots(
    timed.map((b) => ({ id: b.run.id, start: b.start, end: b.end, live: b.live })),
    lanes,
  );
  let slotCount = Math.max(1, maxWorkers);
  for (const bar of timed) {
    bar.slot = slotOf.get(bar.run.id) ?? 1;
    slotCount = Math.max(slotCount, bar.slot);
  }
  const slots: WorkerBar[][] = Array.from({ length: slotCount }, () => []);
  for (const bar of timed.sort((a, b) => a.start - b.start)) slots[bar.slot - 1].push(bar);

  // What waits on the owner: open owner actions from the timeline, plus any
  // need the timeline window did not include.
  const done = new Set(timeline.filter((e) => e.kind === "owner_action_done" && e.action_id !== null).map((e) => e.action_id));
  const needByEvent = new Map(needsYou.filter((n) => n.event_id !== null).map((n) => [n.event_id as number, n]));
  const asks: Omit<YouBar, "row">[] = [];
  const seen = new Set<number>();
  for (const e of timeline) {
    if (e.kind !== "owner_action" || done.has(e.id)) continue;
    const at = parseTime(e.created_at);
    if (at === null) continue;
    const need = needByEvent.get(e.id);
    seen.add(e.id);
    asks.push({
      key: `event-${e.id}`,
      label: need?.summary || e.summary,
      approval: need?.kind === "approval",
      taskId: e.task_id,
      start: at,
      end: Math.max(at, now),
    });
  }
  for (const n of needsYou) {
    if (n.event_id !== null && seen.has(n.event_id)) continue;
    const at = parseTime(n.since);
    if (at === null) continue;
    asks.push({
      key: n.event_id !== null ? `event-${n.event_id}` : `need-${n.run_id ?? n.task_id ?? at}`,
      label: n.summary,
      approval: n.kind === "approval",
      taskId: n.task_id,
      start: at,
      end: Math.max(at, now),
    });
  }
  asks.sort((a, b) => a.start - b.start);
  const youRowOf = packRows(asks);
  const you = asks.map((a, i) => ({ ...a, row: youRowOf[i] }));

  // Up next: the first ready tasks, in the slots that free first (idle now,
  // then the longest-running), as a sketch the width of a typical run.
  const finishedMs = timed.filter((b) => !b.live).map((b) => b.end - b.start).sort((a, b) => a - b);
  const typical = finishedMs.length > 0 ? finishedMs[Math.floor(finishedMs.length / 2)] : DEFAULT_NEXT_MS;
  const order = slots
    .map((bars, i) => ({ slot: i + 1, live: bars.find((b) => b.live) ?? null }))
    .sort((a, b) => (a.live ? 1 : 0) - (b.live ? 1 : 0) || (a.live?.start ?? 0) - (b.live?.start ?? 0) || a.slot - b.slot);
  const ready = upNext.filter((n) => n.waits_on.kind === "ready").slice(0, order.length);
  const placed: UpNextBar[] = ready.map((n, i) => ({
    taskId: n.task_id,
    title: n.title,
    slot: order[i].slot,
    start: now,
    end: now + Math.max(typical, 60_000),
  }));

  let earliest = now;
  for (const b of timed) earliest = Math.min(earliest, b.start);
  for (const b of lead) earliest = Math.min(earliest, b.start);
  for (const y of you) earliest = Math.min(earliest, y.start);

  return {
    slots,
    lead,
    you,
    youRows: Math.max(1, ...you.map((y) => y.row + 1)),
    upNext: placed,
    earliest,
  };
}

/** Per time bucket up to now, how many slots have a run in it. */
export function busyBuckets(slots: readonly (readonly { start: number; end: number }[])[], w: TimeWindow, now: number, buckets = 24): number[] {
  const width = (w.end - w.start) / buckets;
  return Array.from({ length: buckets }, (_, i) => {
    const b = { start: w.start + i * width, end: w.start + (i + 1) * width };
    if (b.start >= now) return 0;
    return slots.filter((bars) => bars.some((bar) => overlaps(bar, b))).length;
  });
}
