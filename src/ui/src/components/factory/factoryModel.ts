import type {
  Factory,
  FactoryStatusSnapshot,
  FactoryTask,
  FactoryUsage,
  RunSummary,
  SpawnBlock,
  StageColumn,
  TaskStage,
} from "../../types/factory";
import { TASK_STAGES } from "../../types/factory";

/** How a workspace relates to the factories in the store. */
export type FactoryPlacement =
  | { kind: "lead"; factory: Factory }
  | { kind: "worker"; factory: Factory; task: FactoryTask };

/**
 * Whether `workspaceId` is a factory's lead workspace or a task's worker
 * workspace. Membership comes from the stored relation only
 * (`factory.lead_workspace_id`, `task.workspace_id`), never from names. The
 * lead wins if a workspace is somehow both.
 */
export function placementForWorkspace(
  workspaceId: string | null,
  factories: readonly Factory[],
  tasksByFactory: Readonly<Record<string, readonly FactoryTask[]>>,
): FactoryPlacement | null {
  if (!workspaceId) return null;
  const lead = factories.find((f) => f.lead_workspace_id === workspaceId);
  if (lead) return { kind: "lead", factory: lead };
  for (const factory of factories) {
    const task = tasksByFactory[factory.id]?.find((t) => t.workspace_id === workspaceId);
    if (task) return { kind: "worker", factory, task };
  }
  return null;
}

/** The snapshot's columns in board order, one per stage even if the backend omitted an empty one. */
export function orderedColumns(snapshot: FactoryStatusSnapshot): StageColumn[] {
  const byStage = new Map(snapshot.stages.map((c) => [c.stage, c]));
  return TASK_STAGES.map((stage) => byStage.get(stage) ?? { stage, tasks: [], total: 0 });
}

export function totalTasks(snapshot: FactoryStatusSnapshot): number {
  return snapshot.stages.reduce((sum, c) => sum + c.total, 0);
}

export function doneTasks(snapshot: FactoryStatusSnapshot): number {
  return snapshot.stages.find((c) => c.stage === "done")?.total ?? 0;
}

/**
 * Runs that count as "agents running": working or waiting on a person. The
 * lead's own run is not one of them (as in Tracks and the dashboard): it is
 * unsettled for as long as the factory lives, so a factory with only its
 * lead is idle.
 */
export function runningAgents(snapshot: FactoryStatusSnapshot): number {
  return snapshot.active_runs.filter(
    (r) => r.role_kind !== "lead" && (r.status === "running" || r.status === "needs_attention"),
  ).length;
}

export function activeRunsForTask(snapshot: FactoryStatusSnapshot, taskId: string): RunSummary[] {
  return snapshot.active_runs.filter((r) => r.task_id === taskId);
}

/** Reasons a worker cannot start, as translation keys under `factory:blocked`. */
export const SPAWN_BLOCK_KEYS: { [K in SpawnBlock]: K } = {
  not_active: "not_active",
  at_capacity: "at_capacity",
  over_budget: "over_budget",
};

export type SpendFigure =
  | { kind: "none" }
  | { kind: "amount"; usd: number; estimated: boolean };

/**
 * What the header shows for spend. Nothing priced yet is a dash, never
 * `$0.00`. A figure is flagged estimated as soon as any part of it is.
 */
export function spendFigure(
  snapshot: FactoryStatusSnapshot,
  usage: FactoryUsage | undefined,
  /** The overview's spend, the figure the Spend tile shows; it wins when read so the two never differ. */
  overviewSpent?: number,
): SpendFigure {
  const usd = overviewSpent ?? (usage ? usage.spent_usd : snapshot.spend.spent_usd);
  if (!(usd > 0)) return { kind: "none" };
  return { kind: "amount", usd, estimated: (usage?.estimated_usd ?? 0) > 0 };
}

export function formatUsd(usd: number, locale?: string): string {
  try {
    return new Intl.NumberFormat(locale, {
      style: "currency",
      currency: "USD",
      minimumFractionDigits: 2,
      maximumFractionDigits: usd >= 100 ? 0 : 2,
    }).format(usd);
  } catch {
    return `$${usd.toFixed(2)}`;
  }
}

/** "3 hr. ago" in the UI language, from an ISO timestamp. `null` when it does not parse. */
export function formatAge(iso: string, now: number, locale?: string): string | null {
  const then = Date.parse(iso.includes("T") || iso.endsWith("Z") ? iso : `${iso.replace(" ", "T")}Z`);
  if (Number.isNaN(then)) return null;
  const seconds = Math.max(0, Math.round((now - then) / 1000));
  let value: number;
  let unit: Intl.RelativeTimeFormatUnit;
  if (seconds < 90) {
    value = 0;
    unit = "second";
  } else if (seconds < 90 * 60) {
    value = Math.round(seconds / 60);
    unit = "minute";
  } else if (seconds < 36 * 3600) {
    value = Math.round(seconds / 3600);
    unit = "hour";
  } else {
    value = Math.round(seconds / 86400);
    unit = "day";
  }
  try {
    return new Intl.RelativeTimeFormat(locale, { numeric: "auto", style: "short" }).format(
      -value,
      unit,
    );
  } catch {
    return null;
  }
}

/** Split a textarea into trimmed, non-empty lines. */
export function parseLines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

/**
 * `ids` with `id` moved to sit just before `beforeId` (or last when
 * `beforeId` is null). Unknown ids leave the list unchanged.
 */
export function moveBefore(ids: readonly string[], id: string, beforeId: string | null): string[] {
  if (!ids.includes(id) || id === beforeId) return [...ids];
  if (beforeId !== null && !ids.includes(beforeId)) return [...ids];
  const rest = ids.filter((x) => x !== id);
  const at = beforeId === null ? rest.length : rest.indexOf(beforeId);
  return [...rest.slice(0, at), id, ...rest.slice(at)];
}

/** `ids` with `id` moved one place up (-1) or down (+1); unchanged at an end. */
export function moveByOne(ids: readonly string[], id: string, delta: -1 | 1): string[] {
  const from = ids.indexOf(id);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= ids.length) return [...ids];
  const next = [...ids];
  [next[from], next[to]] = [next[to], next[from]];
  return next;
}

export function sameOrder(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((id, i) => id === b[i]);
}

export function isStage(value: string): value is TaskStage {
  return (TASK_STAGES as readonly string[]).includes(value);
}

/** "Backend · model" for a run chip; `fallback` when neither is recorded. */
export function agentLabel(
  backendId: string | null,
  model: string | null,
  backends: readonly { id: string; label: string }[],
  fallback: string,
): string {
  const backend = backendId ? (backends.find((b) => b.id === backendId)?.label ?? backendId) : null;
  const parts = [backend, model].filter((p): p is string => !!p);
  return parts.length > 0 ? parts.join(" · ") : fallback;
}

/** "Claude Code · sonnet" for a run: its backend's label and model; `fallback` when neither is recorded. */
export function backendModelLabel(
  run: { backend_id: string | null; model: string | null },
  backends: readonly { id: string; label: string }[],
  fallback: string,
): string {
  return agentLabel(run.backend_id, run.model, backends, fallback);
}

/** A settled run's report summary, when its stored report is a worker or reviewer report. */
export function reportSummary(report: unknown): string | null {
  if (report && typeof report === "object" && "summary" in report) {
    const summary = (report as { summary: unknown }).summary;
    if (typeof summary === "string" && summary.trim()) return summary.trim();
  }
  return null;
}

/** First line of an event summary or body. */
export function firstLine(text: string): string {
  return text.split(/\r?\n/, 1)[0]?.trim() ?? "";
}
