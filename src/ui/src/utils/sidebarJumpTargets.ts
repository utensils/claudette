import type { ScmSummary } from "../types/plugin";
import type { Workspace } from "../types/workspace";

export interface SidebarWorkspaceFilter {
  showArchived: boolean;
  /** Drop sleeping workspaces (filter-menu "Hide sleeping"). */
  hideSleeping: boolean;
  /** Repo id or the literal `"all"` sentinel used by the sidebar dropdown. */
  repoFilter: string;
}

/**
 * The same visibility predicate the sidebar uses to derive its
 * `filteredWorkspaces` memo: drop remote rows, drop archived rows unless the
 * "show archived" toggle is on, drop sleeping rows when "hide sleeping" is
 * on, and drop rows from other repos when a repo
 * filter is active. Shared so the `Cmd+N` jump handler (which has to resolve
 * the Nth visible workspace from raw store state) can't accidentally drift
 * from what the user actually sees.
 */
export function filterSidebarWorkspaces(
  workspaces: readonly Workspace[],
  { showArchived, hideSleeping, repoFilter }: SidebarWorkspaceFilter,
): Workspace[] {
  return workspaces.filter((ws) => {
    if (ws.remote_connection_id) return false;
    if (!showArchived && ws.status === "Archived") return false;
    if (hideSleeping && ws.sleeping) return false;
    if (repoFilter !== "all" && ws.repository_id !== repoFilter) return false;
    return true;
  });
}

/**
 * How many local sleeping workspaces "Hide sleeping" is keeping out of the
 * sidebar right now, under the other filters (archived, repo). Pass `repoId`
 * to count one repo's group. Zero when the filter is off.
 */
export function countHiddenSleeping(
  workspaces: readonly Workspace[],
  filter: SidebarWorkspaceFilter,
  repoId?: string,
): number {
  if (!filter.hideSleeping) return 0;
  const shown = { ...filter, hideSleeping: false };
  return filterSidebarWorkspaces(workspaces, shown).filter(
    (ws) => ws.sleeping && (repoId === undefined || ws.repository_id === repoId),
  ).length;
}

export type StatusBucketKey =
  | "in-progress"
  | "in-review"
  | "draft"
  | "merged"
  | "closed"
  | "archived";

export const STATUS_BUCKET_ORDER: StatusBucketKey[] = [
  "merged",
  "in-review",
  "draft",
  "in-progress",
  "closed",
  "archived",
];

export function statusBucketGroupKey(key: StatusBucketKey): string {
  return `status:${key}`;
}

export function bucketForWorkspace(
  ws: Workspace,
  scmSummary: Record<string, ScmSummary>,
): StatusBucketKey {
  if (ws.status === "Archived") return "archived";
  const summary = scmSummary[ws.id];
  if (!summary?.hasPr) return "in-progress";
  if (summary.prState === "merged") return "merged";
  if (summary.prState === "closed") return "closed";
  if (summary.prState === "draft") return "draft";
  return "in-review";
}

export function buildStatusBuckets(
  filteredWorkspaces: readonly Workspace[],
  scmSummary: Record<string, ScmSummary>,
): Map<StatusBucketKey, Workspace[]> {
  const buckets = new Map<StatusBucketKey, Workspace[]>();
  for (const key of STATUS_BUCKET_ORDER) buckets.set(key, []);
  for (const ws of filteredWorkspaces) {
    buckets.get(bucketForWorkspace(ws, scmSummary))!.push(ws);
  }
  return buckets;
}

/**
 * The visible workspace order in status group mode — exactly the rows the
 * sidebar paints, top to bottom. Concatenates non-empty buckets in
 * `STATUS_BUCKET_ORDER` and skips workspaces inside a collapsed bucket so
 * the jump-shortcut badge (1..9) never points at a row the user can't see.
 *
 * This is the single source of truth shared by the sidebar's badge
 * rendering and the `Cmd+N` keyboard handler.
 */
export function computeStatusVisibleWorkspaces(
  filteredWorkspaces: readonly Workspace[],
  scmSummary: Record<string, ScmSummary>,
  statusGroupCollapsed: Record<string, boolean>,
): Workspace[] {
  const buckets = buildStatusBuckets(filteredWorkspaces, scmSummary);
  const out: Workspace[] = [];
  for (const key of STATUS_BUCKET_ORDER) {
    const ws = buckets.get(key)!;
    if (ws.length === 0) continue;
    if (statusGroupCollapsed[statusBucketGroupKey(key)]) continue;
    out.push(...ws);
  }
  return out;
}
