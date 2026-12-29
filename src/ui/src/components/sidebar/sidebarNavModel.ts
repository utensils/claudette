import type { SchedulerSummary } from "../scheduler/schedulerModel";

/** What the Scheduled row says at its right edge. */
export type ScheduledStatus =
  | { kind: "attention"; count: number }
  | { kind: "running" }
  | { kind: "armed"; count: number }
  | null;

/** First match wins: something needs you, then a run in progress, then
 *  the number armed. Nothing when none is armed. */
export function scheduledStatus(
  summary: Pick<SchedulerSummary, "attention" | "running" | "looping" | "scheduled">,
): ScheduledStatus {
  if (summary.attention > 0) return { kind: "attention", count: summary.attention };
  if (summary.running > 0) return { kind: "running" };
  const armed = summary.looping + summary.scheduled;
  return armed > 0 ? { kind: "armed", count: armed } : null;
}

/** The Documents row's count: nothing at zero, 99+ above 99. */
export function documentsCountText(total: number): string | null {
  if (total <= 0) return null;
  return total > 99 ? "99+" : String(total);
}
