import type { DailyPoint, MetricsRange, RepoSplit } from "../../../types/metrics";
import type { MetricSplit } from "../../../types/metrics";
import type { DetailRange } from "./types";

/** Local `YYYY-MM-DD` of an RFC3339 timestamp: the backend buckets days by
 *  `date(started_at, 'localtime')`, so a UTC slice would miss the chart day. */
export function localDate(iso: string): string | undefined {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return undefined;
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** The fields every session-like detail row shares. */
interface OpenableRow {
  chatSessionId: string | null;
  workspaceId: string | null;
  workspaceDeleted: boolean;
}

/** Where a row opens, or why it can't: a row opens only when both its chat
 *  and its workspace still exist. Never fall back to the agent session id. */
export function rowTarget(
  row: OpenableRow,
  hints: { deleted: string; unlinked: string },
): { workspaceId: string; sessionId: string; openable: boolean; hint?: string } {
  if (row.chatSessionId && row.workspaceId && !row.workspaceDeleted) {
    return { workspaceId: row.workspaceId, sessionId: row.chatSessionId, openable: true };
  }
  return {
    workspaceId: row.workspaceId ?? "",
    sessionId: row.chatSessionId ?? "",
    openable: false,
    hint: row.workspaceDeleted || !row.workspaceId ? hints.deleted : hints.unlinked,
  };
}

/** The modal's range on the wire: "all" is an omitted range (all time). */
export function wireRange(range: DetailRange): MetricsRange | undefined {
  return range === "all" ? undefined : range;
}

/** A config split key on the wire: "backend" is `backend_kind`. */
export function wireSplit(split: string): MetricSplit | undefined {
  switch (split) {
    case "none":
    case "repository":
    case "model":
    case "effort":
    case "workspace":
      return split;
    case "backend":
      return "backend_kind";
    default:
      return undefined;
  }
}

/** Split keys in the series, by total, largest first. `keyOf` folds keys
 *  together (every removed repository into one) before they are ranked. */
export function splitKeysByTotal<T>(
  daily: readonly DailyPoint<T>[],
  size: (v: T) => number,
  keyOf: (key: string) => string = (key) => key,
): string[] {
  const totals = new Map<string, number>();
  for (const day of daily) {
    for (const [raw, v] of Object.entries(day.splits)) {
      const key = keyOf(raw);
      totals.set(key, (totals.get(key) ?? 0) + size(v));
    }
  }
  return [...totals.entries()].sort((a, b) => b[1] - a[1]).map(([key]) => key);
}

/** Whether a not-available rejection from `get_metric_detail` (a plain
 *  string from the Rust error's Display). */
export function isNotAvailable(error: unknown): boolean {
  const text = typeof error === "string" ? error : error instanceof Error ? error.message : "";
  return /not available/i.test(text);
}

/** The one series key every removed repository shares. Repository keys
 *  are UUIDs, so it can't collide with one. */
export const REMOVED_REPO_KEY = "removed-repository";

/** A repository split key's series key: a repository that still has a name
 *  keeps its id; every removed one (no name, or not listed) shares
 *  `REMOVED_REPO_KEY`, so the chart and legend show one "Removed
 *  repository" rather than one per deleted repository. */
export function repoSeriesKey(
  repos: readonly { repositoryId: string; name: string | null }[],
): (id: string) => string {
  const named = new Set(repos.filter((r) => r.name != null).map((r) => r.repositoryId));
  return (id) => (named.has(id) ? id : REMOVED_REPO_KEY);
}

/** Repository splits with every removed repository pooled into one entry
 *  (`REMOVED_REPO_KEY`, no name) after the named ones. `merge` pools two
 *  values; shares add up. */
export function mergeRemovedRepos<T>(
  repos: readonly RepoSplit<T>[],
  merge: (a: T, b: T) => T,
): RepoSplit<T>[] {
  const named = repos.filter((r) => r.name != null);
  const removed = repos.filter((r) => r.name == null);
  if (removed.length === 0) return named;
  return [
    ...named,
    {
      repositoryId: REMOVED_REPO_KEY,
      name: null,
      value: removed.slice(1).reduce((acc, r) => merge(acc, r.value), removed[0].value),
      share: removed.reduce((sum, r) => sum + r.share, 0),
    },
  ];
}
