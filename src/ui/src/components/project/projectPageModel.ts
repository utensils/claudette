import { PROJECT_PULL_REQUEST_LIMIT } from "../../services/tauri/scm";
import type { DashboardEntry } from "../dashboard/dashboardModel";

/** Cards the strip shows before "Show all", unless more than this need
 *  you or are running. */
export const STRIP_CAP = 4;

/** The strip's own order. A plan waiting for approval needs the user here
 *  (as in the needs-you queue), so it sits with `needs-you`, ahead of
 *  running. The dashboard's `STATUS_ORDER` is left alone. */
function stripRank(status: DashboardEntry["status"]): number {
  if (status === "needs-you" || status === "plan") return 0;
  return status === "running" ? 1 : 2;
}

/** How many workspaces the strip's summary reports as needing the user. */
export function stripNeedsYouCount(entries: readonly DashboardEntry[]): number {
  return entries.filter((e) => stripRank(e.status) === 0).length;
}

/**
 * The strip's cards: those needing you, then running, then the rest, each
 * in the order given. Collapsed, everyone who needs you or is running is
 * shown, topped up with others to the cap.
 */
export function stripEntries(
  entries: readonly DashboardEntry[],
  expanded: boolean,
  cap = STRIP_CAP,
): readonly DashboardEntry[] {
  // Stable, so the incoming order holds within each rank.
  const ordered = [...entries].sort((a, b) => stripRank(a.status) - stripRank(b.status));
  if (expanded) return ordered;
  const urgent = ordered.filter((e) => stripRank(e.status) < 2).length;
  return ordered.slice(0, Math.max(urgent, cap));
}

/** The tab badge for open pull requests. When the list hit the fetch limit
 *  the count is a floor, not a total. Payloads without `hit_limit` fall back
 *  to comparing the count with the limit. */
export function pullRequestCountLabel(
  payload:
    | {
        pull_requests: readonly unknown[];
        unsupported: boolean;
        error: string | null;
        hit_limit?: boolean;
      }
    | undefined,
): string | undefined {
  if (!payload || payload.unsupported) return undefined;
  const n = payload.pull_requests.length;
  if (payload.error && n === 0) return undefined;
  const more = payload.hit_limit ?? n >= PROJECT_PULL_REQUEST_LIMIT;
  return more ? `${n}+` : String(n);
}
