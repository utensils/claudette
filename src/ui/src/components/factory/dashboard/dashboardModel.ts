// Pure selectors behind the per-factory dashboard. Every derived number is
// computed here so it can be tested without rendering.
import type {
  FactoryRun,
  FactoryTask,
  FactoryUsage,
  FactoryUsageByRole,
  RoleKind,
  SpendPoint,
  TaskStage,
  TimelineEvent,
} from "../../../types/factory";
import { TASK_STAGES } from "../../../types/factory";
import { isUnsettled, parseTime, reportVerdict } from "../tracks/tracksModel";

export type StageCounts = Record<TaskStage, number>;

function emptyCounts(): StageCounts {
  return Object.fromEntries(TASK_STAGES.map((s) => [s, 0])) as StageCounts;
}

export interface StagePoint {
  at: number;
  counts: StageCounts;
}

/**
 * Tasks per stage over time, replayed from the timeline: every task enters
 * the backlog when it is created, then each `stage_changed` moves one task
 * from `from` to `to`. One point per change, plus a closing point at `now`.
 * Changes for tasks not in `tasks` are ignored.
 */
export function stageCountsOverTime(
  tasks: readonly FactoryTask[],
  timeline: readonly TimelineEvent[],
  now: number,
): StagePoint[] {
  type Change = { at: number; order: number; task: string; from: TaskStage | null; to: TaskStage };
  const known = new Set(tasks.map((t) => t.id));
  const changes: Change[] = [];
  for (const task of tasks) {
    const at = parseTime(task.created_at);
    if (at !== null) changes.push({ at, order: -1, task: task.id, from: null, to: "backlog" });
  }
  for (const e of timeline) {
    if (e.kind !== "stage_changed" || !e.task_id || !known.has(e.task_id) || !e.to) continue;
    const at = parseTime(e.created_at);
    if (at !== null) changes.push({ at, order: e.id, task: e.task_id, from: e.from, to: e.to });
  }
  changes.sort((a, b) => a.at - b.at || a.order - b.order);

  const counts = emptyCounts();
  const stageOf = new Map<string, TaskStage>();
  const points: StagePoint[] = [];
  for (const c of changes) {
    const current = stageOf.get(c.task) ?? c.from;
    if (current) counts[current] = Math.max(0, counts[current] - 1);
    counts[c.to] += 1;
    stageOf.set(c.task, c.to);
    const last = points[points.length - 1];
    if (last && last.at === c.at) last.counts = { ...counts };
    else points.push({ at: c.at, counts: { ...counts } });
  }
  if (points.length > 0 && points[points.length - 1].at < now) points.push({ at: now, counts: { ...counts } });
  return points;
}

/**
 * Cycle time per task, in ms: from its first move out of the backlog to
 * its first arrival in `awaiting_approval` (or `done`, if it skipped
 * approval) after that. Tasks that have not got there are left out.
 */
export function cycleTimes(timeline: readonly TimelineEvent[]): Map<string, number> {
  const started = new Map<string, number>();
  const out = new Map<string, number>();
  for (const e of [...timeline].sort((a, b) => a.id - b.id)) {
    if (e.kind !== "stage_changed" || !e.task_id) continue;
    const at = parseTime(e.created_at);
    if (at === null) continue;
    if (e.from === "backlog" && !started.has(e.task_id)) started.set(e.task_id, at);
    const start = started.get(e.task_id);
    if (
      start !== undefined &&
      !out.has(e.task_id) &&
      (e.to === "awaiting_approval" || e.to === "done")
    ) {
      out.set(e.task_id, at - start);
    }
  }
  return out;
}

export function median(values: readonly number[]): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

/** Fix runs per task, for every task that has had any run. */
export function fixRoundsByTask(runs: readonly FactoryRun[]): Map<string, number> {
  const out = new Map<string, number>();
  for (const run of runs) {
    if (!run.task_id || run.role_kind === "lead") continue;
    out.set(run.task_id, (out.get(run.task_id) ?? 0) + (run.role_kind === "fix" ? 1 : 0));
  }
  return out;
}

/** Mean fix rounds over tasks that have run; `null` when none has. */
export function meanFixRounds(runs: readonly FactoryRun[]): number | null {
  const counts = [...fixRoundsByTask(runs).values()];
  return counts.length === 0 ? null : counts.reduce((a, b) => a + b, 0) / counts.length;
}

export type FirstPass = "passed" | "failed";

/**
 * Whether each reviewed task passed its first review round. The first
 * round is every review and merge-review run created before the task's
 * first fix run (all of them if it never had one). With fan-out the round's
 * verdict is its merge-review's, the last completed one; without one, the
 * round passes only if every reviewer that returned a verdict approved.
 * Tasks whose first round has no verdict yet are left out.
 */
export function firstPassByTask(runs: readonly FactoryRun[]): Map<string, FirstPass> {
  const byTask = new Map<string, FactoryRun[]>();
  for (const run of runs) {
    if (!run.task_id) continue;
    const list = byTask.get(run.task_id) ?? [];
    list.push(run);
    byTask.set(run.task_id, list);
  }
  const out = new Map<string, FirstPass>();
  for (const [task, list] of byTask) {
    const ordered = [...list].sort((a, b) => (parseTime(a.created_at) ?? 0) - (parseTime(b.created_at) ?? 0));
    const firstFix = ordered.findIndex((r) => r.role_kind === "fix");
    const round = firstFix === -1 ? ordered : ordered.slice(0, firstFix);
    const verdictOf = (r: FactoryRun) => (r.status === "completed" ? reportVerdict(r.report) : null);
    const merges = round.filter((r) => r.role_kind === "merge_review" && verdictOf(r) !== null);
    let verdict;
    if (merges.length > 0) {
      verdict = verdictOf(merges[merges.length - 1]);
    } else {
      const reviews = round.filter((r) => r.role_kind === "review").map(verdictOf).filter((v) => v !== null);
      if (reviews.length === 0) continue;
      verdict = reviews.every((v) => v === "approve") ? "approve" : "changes_requested";
    }
    out.set(task, verdict === "approve" ? "passed" : "failed");
  }
  return out;
}

/** Share of reviewed tasks that passed the first round; `null` when none has a verdict. */
export function firstPassRate(runs: readonly FactoryRun[]): number | null {
  const results = [...firstPassByTask(runs).values()];
  if (results.length === 0) return null;
  return results.filter((r) => r === "passed").length / results.length;
}

export interface AgentStat {
  roleKind: RoleKind;
  backendId: string | null;
  model: string | null;
  runs: number;
  completed: number;
  failed: number;
  timedOut: number;
  stopped: number;
  /** Queued, running or needing attention. */
  active: number;
  /** Median of settled runs that have both a start and a finish. */
  medianMs: number | null;
}

/** Runs grouped by role kind, backend and model; most runs first. */
export function agentStats(runs: readonly FactoryRun[]): AgentStat[] {
  const groups = new Map<string, { stat: AgentStat; durations: number[] }>();
  for (const run of runs) {
    const key = JSON.stringify([run.role_kind, run.backend_id, run.model]);
    let g = groups.get(key);
    if (!g) {
      g = {
        stat: {
          roleKind: run.role_kind,
          backendId: run.backend_id,
          model: run.model,
          runs: 0,
          completed: 0,
          failed: 0,
          timedOut: 0,
          stopped: 0,
          active: 0,
          medianMs: null,
        },
        durations: [],
      };
      groups.set(key, g);
    }
    const s = g.stat;
    s.runs += 1;
    if (run.status === "completed") s.completed += 1;
    else if (run.status === "failed") s.failed += 1;
    else if (run.status === "timed_out") s.timedOut += 1;
    else if (run.status === "stopped") s.stopped += 1;
    else if (isUnsettled(run.status)) s.active += 1;
    const start = parseTime(run.started_at);
    const end = parseTime(run.finished_at);
    if (!isUnsettled(run.status) && start !== null && end !== null && end >= start) {
      g.durations.push(end - start);
    }
  }
  return [...groups.values()]
    .map(({ stat, durations }) => ({ ...stat, medianMs: median(durations) }))
    .sort(
      (a, b) =>
        b.runs - a.runs ||
        a.roleKind.localeCompare(b.roleKind) ||
        (a.model ?? "").localeCompare(b.model ?? ""),
    );
}

export interface SpendGroup {
  key: string;
  cost: number;
  estimated: number;
  tokens: number;
  turns: number;
}

function group(rows: readonly FactoryUsageByRole[], keyOf: (r: FactoryUsageByRole) => string): SpendGroup[] {
  const out = new Map<string, SpendGroup>();
  for (const r of rows) {
    const key = keyOf(r);
    const g = out.get(key) ?? { key, cost: 0, estimated: 0, tokens: 0, turns: 0 };
    g.cost += r.cost;
    g.estimated += r.estimated_cost;
    g.tokens += r.tokens;
    g.turns += r.turns;
    out.set(key, g);
  }
  return [...out.values()].sort((a, b) => b.cost - a.cost || b.tokens - a.tokens || a.key.localeCompare(b.key));
}

/** Spend per role kind. */
export function spendByRole(usage: FactoryUsage): SpendGroup[] {
  return group(usage.by_role, (r) => r.role_kind);
}

/** Spend per model and harness; `key` is `harness\u0000model` with empty parts for unknowns. */
export function spendByModel(usage: FactoryUsage): SpendGroup[] {
  return group(usage.by_role, (r) => `${r.harness ?? ""}\u0000${r.model ?? ""}`);
}

export function splitModelKey(key: string): { harness: string | null; model: string | null } {
  const [harness, model] = key.split("\u0000");
  return { harness: harness || null, model: model || null };
}

/** The `n` costliest tasks with their titles. */
export function topTasks(usage: FactoryUsage, tasks: readonly FactoryTask[], n = 5) {
  const titles = new Map(tasks.map((t) => [t.id, t.title]));
  return usage.by_task
    .filter((t) => t.cost > 0 || t.tokens > 0)
    .slice(0, n)
    .map((t) => ({ ...t, title: titles.get(t.task_id) ?? t.task_id }));
}

export interface CumulativePoint {
  at: number;
  cost: number;
  estimated: number;
}

/**
 * Cumulative spend over time, one point per hour that had turns, placed at
 * the hour's end (or at `now` for the hour still running, so no point sits
 * in the future). Starts at zero at the first such hour and ends at `now`.
 */
export function cumulativeSpend(points: readonly SpendPoint[], now: number): CumulativePoint[] {
  const parsed = points
    .map((p) => ({ at: parseTime(p.hour), p }))
    .filter((x): x is { at: number; p: SpendPoint } => x.at !== null)
    .sort((a, b) => a.at - b.at);
  if (parsed.length === 0) return [];
  const out: CumulativePoint[] = [{ at: parsed[0].at, cost: 0, estimated: 0 }];
  let cost = 0;
  let estimated = 0;
  for (const { at, p } of parsed) {
    cost += p.cost;
    estimated += p.estimated_cost;
    out.push({ at: Math.min(at + 3_600_000, Math.max(now, at)), cost, estimated });
  }
  if (out[out.length - 1].at < now) out.push({ at: now, cost, estimated });
  return out;
}

/** Share of input-side tokens that were cache reads; `null` with no input. */
export function cachedShare(usage: FactoryUsage): number | null {
  const denominator = usage.input_tokens + usage.cache_read_tokens;
  return denominator > 0 ? usage.cache_read_tokens / denominator : null;
}
