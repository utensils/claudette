import type { TFunction } from "i18next";
import { loopAskFor, type NeedItem, type ReviewLoopAnswer, type ReviewRoundDetail } from "../../client";

// What the Factories screen does with each thing waiting on the owner. Kept
// apart from the components so the routing rules (#1247) are tested alone.

/** The answers the phone offers for a review loop's ask, in the host's order. */
export const LOOP_ANSWERS: readonly ReviewLoopAnswer[] = ["run_round", "accept", "take_over"];

export type ReadOnlyReason =
  /** A run waits on a person in its chat. */
  | "question"
  /** Raising the budget is not on the phone. */
  | "budget"
  /** The ask's round could not be checked, so it is not known how to answer it. */
  | "unchecked"
  /** A kind this phone does not know, or an item with nothing to complete. */
  | "other";

export type Decision =
  /** Complete the approval's owner action. */
  | { type: "approval"; eventId: number; mergeAfterApproval: boolean }
  /** A lead's ask: Done, or Reply with a note. */
  | { type: "leadAsk"; eventId: number }
  /** A review loop's ask: answer with one of the round's options and its ask id. */
  | {
      type: "loopAsk";
      eventId: number;
      taskId: string;
      askActionId: number;
      options: ReviewLoopAnswer[];
      /** What the task's review rounds cost so far, when the host says (as the desktop's ask card); null when it does not. */
      costUsd: number | null;
    }
  | { type: "readOnly"; reason: ReadOnlyReason };

/**
 * Route one need. `rounds` is the task's review rounds, `null` when the item
 * has no task, and `"failed"` when they could not be read: an ask that might
 * be a loop's is then shown read-only, because completing it as a plain
 * action is refused by the host.
 */
export function decisionFor(item: NeedItem, rounds: readonly ReviewRoundDetail[] | null | "failed"): Decision {
  if (item.budget_reached) return { type: "readOnly", reason: "budget" };
  const eventId = item.event_id;
  if (item.kind === "approval") {
    return eventId === null
      ? { type: "readOnly", reason: "other" }
      : { type: "approval", eventId, mergeAfterApproval: item.merge_after_approval };
  }
  if (item.kind === "question") return { type: "readOnly", reason: "question" };
  if (item.kind !== "action" || eventId === null) return { type: "readOnly", reason: "other" };
  if (item.task_id === null || rounds === null) return { type: "leadAsk", eventId };
  if (rounds === "failed") return { type: "readOnly", reason: "unchecked" };
  const round = loopAskFor(item, rounds);
  if (!round) return { type: "leadAsk", eventId };
  const options = (round.options ?? []).filter((o) => LOOP_ANSWERS.includes(o));
  if (round.ask_action_id === undefined || options.length === 0) return { type: "readOnly", reason: "other" };
  const costs = rounds.flatMap((r) => (typeof r.round_cost_usd === "number" ? [r.round_cost_usd] : []));
  const costUsd = costs.length > 0 ? costs.reduce((sum, c) => sum + c, 0) : null;
  return { type: "loopAsk", eventId, taskId: item.task_id, askActionId: round.ask_action_id, options, costUsd };
}

/** Whether a need's task has rounds worth reading: only a task's `action` can be a loop's ask. */
export function mayBeLoopAsk(item: NeedItem): boolean {
  return item.kind === "action" && item.task_id !== null && item.event_id !== null && !item.budget_reached;
}

/** Share of the budget spent, 0 to 100, or null when there is no budget to divide by. */
export function budgetPercent(spent: number, budget: number | null): number | null {
  if (budget === null || !(budget > 0)) return null;
  return Math.min(100, Math.max(0, (spent / budget) * 100));
}

/** "now", "11m", "3h", "2d": the compact age of a run or a wait. */
export function shortDuration(t: TFunction<"shell">, seconds: number): string {
  const s = Math.max(0, seconds);
  if (s < 60) return t("short_now");
  if (s < 3600) return t("short_minutes", { count: Math.floor(s / 60) });
  if (s < 86_400) return t("short_hours", { count: Math.floor(s / 3600) });
  return t("short_days", { count: Math.floor(s / 86_400) });
}
