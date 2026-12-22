import type { DashboardEntry } from "../dashboard/dashboardModel";

/** Cards the strip shows before "Show all", unless more than this need
 *  you or are running. */
export const STRIP_CAP = 4;

/**
 * The strip's cards. `entries` are already ordered needs-you, running, then
 * the rest (the dashboard's order), so the collapsed strip is a prefix:
 * everyone who needs you or is running, topped up with others to the cap.
 */
export function stripEntries(
  entries: readonly DashboardEntry[],
  expanded: boolean,
  cap = STRIP_CAP,
): readonly DashboardEntry[] {
  if (expanded) return entries;
  const urgent = entries.filter((e) => e.status === "needs-you" || e.status === "running").length;
  return entries.slice(0, Math.max(urgent, cap));
}

/** The tab badge for open pull requests. The backend fetches at most 50, so
 *  a full page is a floor, not a total. */
export function pullRequestCountLabel(
  payload: { pull_requests: readonly unknown[]; unsupported: boolean; error: string | null } | undefined,
): string | undefined {
  if (!payload || payload.unsupported) return undefined;
  const n = payload.pull_requests.length;
  if (payload.error && n === 0) return undefined;
  return n >= 50 ? "50+" : String(n);
}
