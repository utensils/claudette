// Fixtures for the drawer tests, built from the real type definitions.
import type {
  LedgerFinding,
  LaneRun,
  ReviewLoop,
  ReviewRoundDetail,
  RoundReviewer,
  StoryEntry,
  TaskStory,
} from "../../../types/factory";
import { makeLaneRun } from "../overview/overviewFixtures";

export const LOOP: ReviewLoop = {
  auto_rounds: 3,
  then: "ask",
  blocking: ["P0", "P1"],
  rereview: "delta",
  stop_early: ["fix_outgrows_change"],
  fix: "same_session",
  applies_to: "every_task",
};

export function makeFinding(id: string, over: Partial<LedgerFinding> = {}): LedgerFinding {
  return {
    id,
    round_raised: 1,
    priority: "P1",
    path: "src/payments/webhook.ts",
    line: 88,
    scenario: "old secret accepted forever after rotation",
    raised_by: ["Codex"],
    dissent: [],
    on_fix_code: false,
    outcome: "open",
    ...over,
  };
}

export function makeReviewer(label: string, over: Partial<RoundReviewer> = {}): RoundReviewer {
  return { label, run_id: `run-${label}`, verdict: "approve", blocking: 0, ...over };
}

export function makeRound(round: number, over: Partial<ReviewRoundDetail> = {}): ReviewRoundDetail {
  return {
    round,
    counts: true,
    reviewers: [makeReviewer("Codex"), makeReviewer("Antigravity")],
    merged: { blocking: 0, nits: 0, dropped: 0 },
    findings: [],
    ledger: [],
    resolved: true,
    abandoned: false,
    loop_on: true,
    open_blocking: 0,
    ask_open: false,
    ...over,
  };
}

/** Round 3 of the review board: a blocker on the second round's fix, waiting on the owner. */
export function waitingRound(over: Partial<ReviewRoundDetail> = {}): ReviewRoundDetail {
  const f = makeFinding("F4", {
    round_raised: 3,
    line: 144,
    scenario: "the retry added in round 2 can accept a replayed request",
    on_fix_code: true,
  });
  return makeRound(3, {
    reviewers: [
      makeReviewer("Codex"),
      makeReviewer("Antigravity", { verdict: "changes_requested", blocking: 1 }),
    ],
    merged: { blocking: 1, nits: 0, dropped: 0 },
    findings: ["F4"],
    ledger: [f],
    finding_details: [{ id: "F4", priority: "P1", outcome: "open" }],
    open_blocking: 1,
    growth: { original_lines: 412, fix_lines: 188, blocking: 1, blocking_on_fix_code: 1, preexisting_p0: 0 },
    waiting: true,
    ask_open: true,
    ask_action_id: 41,
    options: ["run_round", "accept", "take_over"],
    run_round_offered: true,
    waiting_reason: { kind: "round_cap", rounds: 3 },
    rounds_counted: 3,
    rounds_allowed: 3,
    review_loop: LOOP,
    round_cost_usd: 1.2,
    lead_take: { event_id: 7, text: "one more round is fine" },
    ...over,
  });
}

export function makeStory(over: Partial<TaskStory> = {}): TaskStory {
  return {
    task_id: "t",
    factory_id: "f1",
    title: "Webhook signature check",
    stage: "in_review",
    risk: "risky",
    entries: [],
    truncated: false,
    right_now: [],
    next: { kind: "review", owner_asked: true, merge_after_approval: false, risky: true },
    cost_by_run: [],
    cost_usd: 0,
    acceptance: { met: 0, total: 0, indices: [] },
    acceptance_items: [],
    loop_rounds: [],
    ...over,
  };
}

export const decisionEntry = (id: number, seq: number, summary: string, reason: string | null = null, at = "2026-12-08T12:02:00Z"): StoryEntry => ({
  kind: "decision",
  event_id: id,
  seq,
  summary,
  reason,
  at,
});

export { makeLaneRun };
export type { LaneRun };
