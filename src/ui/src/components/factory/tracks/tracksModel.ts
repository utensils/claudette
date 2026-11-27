// Pure selectors behind the Tracks view: one row per task on a shared time
// axis, one segment per run, markers and spans from the timeline. Every
// function takes `now` so tests pin time.
import type {
  FactoryRun,
  FactoryTask,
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
  let span: number;
  if (zoom === "all") {
    let earliest = now;
    for (const row of rows) {
      for (const s of row.segments) earliest = Math.min(earliest, s.start);
      for (const m of row.markers) earliest = Math.min(earliest, m.at);
      for (const s of row.spans) earliest = Math.min(earliest, s.start);
    }
    span = Math.max(now - earliest, HOUR);
  } else {
    span = ZOOM_MS[zoom];
  }
  const pad = span * 0.03;
  return { start: now - span, end: now + pad };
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
