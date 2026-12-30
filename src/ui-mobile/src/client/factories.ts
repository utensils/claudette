import { asRecord, str } from "./decode";

// A4 (#1187): the Factories tab's contract, over the desktop's existing
// `factory_*` methods. Mirrors `src/model/capabilities/factories.rs`, the
// read models in `src/model/factory_overview.rs` and `FactoriesPortfolio`
// in `src/factory/insights.rs`. Only the fields the tab reads are typed;
// the host sends more, and a field a newer host adds is ignored. Fields
// marked optional may be absent from an older desktop.
//
// | Board element                          | Method                          | Role   |
// |----------------------------------------|---------------------------------|--------|
// | Factory list                           | `factory_portfolio`             | viewer |
// | Lane counts, budget, decisions, runs   | `factory_get_overview`          | viewer |
// | A review loop's ask                    | `factory_task_review_rounds`    | viewer |
// | Approve merge; answer a lead's ask     | `factory_owner_action_complete` | owner  |
// | Answer a review loop's ask             | `factory_review_loop_answer`    | owner  |
// | Refresh                                | event `factory-updated`         | viewer |
//
// Every one is whole-machine only: a person granted a workspace or a
// repository is refused all of them and never gets the event.

/** Advertised by a desktop that serves this contract; the headless server never does. */
export const FACTORIES_FEATURE = "factories";

/** `{connection_id, payload: {factory_id}}`: refetch that factory (and the list). */
export const FACTORY_UPDATED_EVENT = "factory-updated";

export const FACTORY_METHOD = {
  portfolio: "factory_portfolio",
  overview: "factory_get_overview",
  reviewRounds: "factory_task_review_rounds",
  completeAction: "factory_owner_action_complete",
  answerReviewLoop: "factory_review_loop_answer",
} as const;

export type FactoryStatus = "active" | "paused" | "completed" | "archived";
export type TaskStage = "backlog" | "in_flight" | "in_review" | "awaiting_approval" | "done";
export type RoleKind = "lead" | "implement" | "review" | "merge_review" | "fix";
/** `"running"`, `"queued"`, `"needs_attention"`, a settled status, or a newer one. */
export type RunStatus = string;
export type HealthKind =
  | "waiting_on_you"
  | "budget"
  | "stalled"
  | "capacity"
  | "paused"
  | "never_started"
  | "done"
  | "on_track";

export interface FactoryHealth {
  /** A kind from a newer host is a plain string: show it as on track. */
  kind: HealthKind | string;
  detail: {
    count?: number | null;
    oldest_seconds?: number | null;
    spent_usd?: number | null;
    budget_usd?: number | null;
    held?: boolean;
  };
}

/** One row of `factory_portfolio`: active and paused factories, oldest first. */
export interface PortfolioRow {
  factory_id: string;
  name: string;
  status: FactoryStatus;
  health?: FactoryHealth | null;
  /** Items waiting on the owner (the overview's `needs_you` length). */
  needs_you: number;
  needs_you_oldest_seconds?: number | null;
  spent_usd: number;
  /** `null`: no budget set. */
  budget_usd: number | null;
  done: number;
  total: number;
  workers_busy: number;
  max_workers: number;
  paused_seconds?: number | null;
}

/** `factory_portfolio` `{since?}`. */
export interface FactoriesPortfolio {
  rows: PortfolioRow[];
  needs_you_total: number;
  needs_you_oldest_seconds?: number | null;
}

/** Tasks per board column; they add up to `total`. All zero from a desktop before #1187. */
export interface StageCounts {
  backlog: number;
  in_flight: number;
  in_review: number;
  awaiting_approval: number;
  done: number;
}

export interface SpendProjection {
  spent_usd: number;
  budget_usd: number | null;
  projected_usd?: number | null;
  over_budget: boolean;
}

export interface RoundTally {
  reviewers: number;
  reported: number;
  approve: number;
  changes_requested: number;
  /** Blocking findings; prefer `open_blocking` when present. */
  blocking: number;
  open_blocking?: number | null;
}

/**
 * One thing waiting on the owner. What the tab does with it:
 * - `approval`: "Approve merge" completes `event_id`; `merge_after_approval`
 *   says approving also merges the PR.
 * - `action`: a lead's ask (or another owner action). Answer it by
 *   completing `event_id` with the answer as `note`, unless it is a review
 *   loop's ask (see `loopAskFor`): then answer the loop instead.
 * - `question`: a run waits on a person; the phone shows it read-only.
 */
export interface NeedItem {
  /** `"approval"`, `"action"`, `"question"`, or a newer kind (show read-only). */
  kind: "approval" | "action" | "question" | string;
  task_id: string | null;
  task_title: string | null;
  /** The owner action to complete, for `approval` and `action`. */
  event_id: number | null;
  run_id: string | null;
  /** First line, at most 160 characters. */
  summary: string;
  /** RFC 3339. */
  since: string;
  waiting_seconds: number;
  pr_number: number | null;
  pr_url: string | null;
  review?: RoundTally | null;
  merge_after_approval: boolean;
  /** The budget's own action: answering it is raising the budget, which the phone does not do. */
  budget_reached: boolean;
}

/** The run (or review round) in a worker slot. */
export interface LaneRun {
  run_id: string;
  task_id: string | null;
  task_title: string | null;
  /** The recipe role id (`"implement-risky"`). */
  role: string;
  /** The role's label (`"Implement (risky)"`), else its id. */
  role_label: string;
  role_kind: RoleKind | string;
  review_round?: number | null;
  backend_id: string | null;
  /** The model id as the desktop stores it; `null` for the backend's default. */
  model: string | null;
  status: RunStatus;
  /** Seconds since the lane started, when the overview was read. */
  age_seconds: number;
  cost_usd: number;
}

export interface Lane {
  slot: number;
  /** `null`: the slot is free. */
  run: LaneRun | null;
}

export interface LeadLane {
  /** `"working"`, `"waiting_for_run"`, `"held"`, `"budget_held"`, `"stopped"`, `"silent"`. */
  state: string;
  run_id: string | null;
  backend_id: string | null;
  model: string | null;
}

/** `factory_get_overview` `{factory_id, since?}`. */
export interface FactoryOverview {
  factory_id: string;
  name: string;
  status: FactoryStatus;
  health: FactoryHealth;
  spend: SpendProjection;
  done: number;
  total: number;
  /** Absent from a desktop before #1187 (which also lacks the feature). */
  stage_counts?: StageCounts;
  max_workers: number;
  workers_busy: number;
  /** Most unblocking first, then oldest. */
  needs_you: NeedItem[];
  /** One per worker slot; `run: null` is free. */
  lanes: Lane[];
  lead: LeadLane;
  pr_number: number | null;
  pr_url: string | null;
}

export type ReviewLoopAnswer = "run_round" | "accept" | "take_over";

/** One review round of `factory_task_review_rounds` `{factory_id, task_id}`, oldest first. */
export interface ReviewRoundDetail {
  round: number;
  open_blocking: number;
  /** The owner action that asks about this round. */
  ask_action_id?: number;
  ask_open: boolean;
  /** This round waits on the owner now. */
  waiting?: boolean;
  /** The answers the owner may give now, in the desktop's order (first is primary). */
  options?: ReviewLoopAnswer[];
  /** The task's spend since the previous round resolved. */
  round_cost_usd?: number;
  rounds_counted?: number;
  rounds_allowed?: number;
  lead_take?: { event_id: number; text: string };
}

/** `factory_owner_action_complete`'s reply: the `owner_action_done` event. */
export interface FactoryEvent {
  id: number;
  factory_id: string;
  task_id: string | null;
  kind: string;
  body: string;
  data: unknown;
  created_at: string;
}

/** `factory_review_loop_answer`'s reply. */
export interface ReviewLoopAnswerOutcome {
  task_id: string;
  round: number;
  answer: ReviewLoopAnswer;
  closed_action_id?: number;
  event_id: number;
}

/** Params and results, merged into the client's method table. */
export interface FactoryMethods {
  factory_portfolio: { params: { since?: string }; result: FactoriesPortfolio };
  factory_get_overview: { params: { factory_id: string; since?: string }; result: FactoryOverview };
  factory_task_review_rounds: {
    params: { factory_id: string; task_id: string };
    result: ReviewRoundDetail[];
  };
  factory_owner_action_complete: {
    params: { factory_id: string; action_id: number; note?: string };
    result: FactoryEvent;
  };
  factory_review_loop_answer: {
    params: {
      factory_id: string;
      task_id: string;
      answer: ReviewLoopAnswer;
      /**
       * The ask the owner saw (the round's `ask_action_id`, the item's
       * `event_id`). Optional on the host; the phone always sends it, so a
       * stale card or a retry never answers a later round: that is
       * refused as already decided.
       */
      ask_action_id: number;
    };
    result: ReviewLoopAnswerOutcome;
  };
}

/**
 * The round a need item is the ask of, if any: the task's round that waits
 * on the owner with this item's action as its ask. Answer it with
 * `factory_review_loop_answer`, one of its `options` and its
 * `ask_action_id`; completing it as a
 * plain action is refused (`review_loop_ask_needs_answer`).
 */
export function loopAskFor(
  item: NeedItem,
  rounds: readonly ReviewRoundDetail[],
): ReviewRoundDetail | null {
  if (item.event_id === null || item.task_id === null) return null;
  return rounds.find((r) => r.waiting === true && r.ask_action_id === item.event_id) ?? null;
}

// The host's texts for a decision that was already made (from this phone,
// another one, or the desktop), pinned on the Rust side by
// `the_review_loop_refusal_texts_are_pinned` and
// `a_second_completion_is_already_decided_and_changes_nothing`. The phone
// sees only the message, not the error's `data.code`.
const OWNER_ACTION_DONE = /^owner action \d+ is already done$/;
const LOOP_NOT_WAITING = /^the review loop of task \S+ is not waiting on you: (.*)$/;
const LOOP_ALREADY_ANSWERED = [
  "no review round is waiting on an answer",
  "that round was answered already",
];

/**
 * Whether a decision's error means it was already made: refetch the
 * overview and drop the item instead of showing a failure. A loop that
 * refuses "one more round" (`then: stop`) is a real failure, not this.
 */
export function isAlreadyDecidedMessage(message: string): boolean {
  if (OWNER_ACTION_DONE.test(message)) return true;
  const loop = LOOP_NOT_WAITING.exec(message);
  return loop !== null && LOOP_ALREADY_ANSWERED.includes(loop[1]);
}

/** The phone's local midnight, RFC 3339 with its offset: what `since` takes, so "today" is the owner's. */
export function localMidnight(now: Date = new Date()): string {
  const d = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const offset = -d.getTimezoneOffset();
  const sign = offset >= 0 ? "+" : "-";
  const pad = (n: number) => String(Math.floor(Math.abs(n))).padStart(2, "0");
  const date = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  return `${date}T00:00:00${sign}${pad(offset / 60)}:${pad(offset % 60)}`;
}

/** The factory a `factory-updated` event names, with its connection. */
export function parseFactoryUpdated(
  raw: unknown,
): { connectionId: string; factoryId: string } | null {
  const o = asRecord(raw);
  const payload = o && asRecord(o.payload);
  const connectionId = o && str(o, "connection_id");
  const factoryId = payload && str(payload, "factory_id");
  return connectionId && factoryId ? { connectionId, factoryId } : null;
}
