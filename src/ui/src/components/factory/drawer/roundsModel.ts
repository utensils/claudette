// Pure view-models for the task drawer's review rounds table, its per-round
// ledger and the loop's ask card. They read `ReviewRoundDetail` (T24) only;
// a task without round records gets no table and keeps the run history the
// legacy `report/reviewRounds.ts` builds.
import type {
  FindingOutcome,
  LedgerFinding,
  LoopReason,
  ReviewLoopAnswer,
  ReviewRoundDetail,
  ReviewVerdict,
  RoundReviewer,
} from "../../../types/factory";
import { parseReport } from "../report/reportModel";
import type { FactoryAgentState } from "../shared/runAgentState";

export type ReviewerCell =
  | { kind: "none" }
  | { kind: "reading" }
  | { kind: "no_report" }
  | { kind: "approve" }
  | { kind: "blocking"; count: number; category: string | null }
  | { kind: "changes" };

/** What became of the findings a round raised. */
export interface MergedCell {
  blocking: number;
  /** The most reviewers that raised one finding, when any was raised by more than one. */
  sharedBy: number | null;
  /** How many findings were raised by more than one reviewer. */
  shared: number;
  /** Outcomes of the findings the round raised, other than open, with counts. */
  outcomes: { outcome: FindingOutcome; count: number }[];
  /** Every finding still open was written by an earlier fix: that fix's round. */
  onFixOfRound: number | null;
  /** The round has not been merged yet. */
  pending: boolean;
}

export interface LedgerRow {
  id: string;
  priority: string | null;
  location: string;
  scenario: string;
  raisedBy: string[];
  /** "who filed it lower or dropped it", one entry per dissenter. */
  dissent: { reviewer: string; priority: string | null; dropped: boolean; reason: string | null }[];
  outcome: FindingOutcome;
  /** The loop in force blocks on its priority; null when unknown (no loop, older build). */
  blocking: boolean | null;
  /** The round whose fix settled it (after that round), when fixed or declined. */
  addressedAfter: number | null;
  onFixCode: boolean;
  roundRaised: number;
  reason: string | null;
}

export interface RoundGrowth {
  originalLines: number;
  fixLines: number;
  onFixCode: number;
  blocking: number;
}

export interface RoundRow {
  round: number;
  state: FactoryAgentState;
  cells: ReviewerCell[];
  merged: MergedCell;
  ledger: LedgerRow[];
  growth: RoundGrowth | null;
  cost: number | null;
  abandoned: boolean;
  /** The lead's decision about this round's ask, if recorded. */
  leadTake: string | null;
}

export interface RoundsTable {
  /** One column per reviewer, in the order they first appear. */
  columns: string[];
  rows: RoundRow[];
}

function reviewerCell(r: RoundReviewer, resolved: boolean, live: LiveReport | null): ReviewerCell {
  if (!resolved && live) {
    if (live.blocking > 0) return { kind: "blocking", count: live.blocking, category: null };
    if (live.verdict === "approve") return { kind: "approve" };
    if (live.verdict === "changes_requested") return { kind: "changes" };
  }
  if (r.blocking > 0) {
    const cats = r.categories ?? [];
    return { kind: "blocking", count: r.blocking, category: cats.length === 1 ? cats[0] : null };
  }
  if (r.verdict === "approve") return { kind: "approve" };
  if (r.verdict === "changes_requested") return { kind: "changes" };
  return resolved ? { kind: "no_report" } : { kind: "reading" };
}

function location(f: Pick<LedgerFinding, "path" | "line">): string {
  return f.line != null ? `${f.path}:${f.line}` : f.path;
}

/** The ledger after a round, with outcomes from `finding_details` where it has them. */
export function ledgerRows(round: ReviewRoundDetail): LedgerRow[] {
  const details = new Map((round.finding_details ?? []).map((d) => [d.id, d]));
  return round.ledger.map((f) => {
    const d = details.get(f.id);
    return {
      id: f.id,
      priority: d?.priority ?? f.priority ?? null,
      location: location(f),
      scenario: f.scenario.replace(/\s+/g, " ").trim(),
      raisedBy: f.raised_by,
      dissent: f.dissent.map((x) => ({
        reviewer: x.reviewer,
        priority: x.priority ?? null,
        dropped: x.dropped,
        reason: x.reason ?? null,
      })),
      outcome: d?.outcome ?? f.outcome,
      blocking: d?.blocking ?? null,
      addressedAfter: d?.addressed_after_round ?? null,
      onFixCode: f.on_fix_code,
      roundRaised: f.round_raised,
      reason: f.reason ?? null,
    };
  });
}

function mergedCell(round: ReviewRoundDetail, ledger: readonly LedgerRow[]): MergedCell {
  const ids = new Set(round.findings);
  const raised = ledger.filter((f) => ids.has(f.id) || f.roundRaised === round.round);
  const sharedCounts = raised.map((f) => f.raisedBy.length).filter((n) => n > 1);
  const counts = new Map<FindingOutcome, number>();
  for (const f of raised) if (f.outcome !== "open") counts.set(f.outcome, (counts.get(f.outcome) ?? 0) + 1);
  const open = raised.filter((f) => f.outcome === "open");
  const onFix = open.length > 0 && open.every((f) => f.onFixCode);
  // A finding the loop in force does not block on is not a blocker, however the merge counted it.
  const notBlocking = ledger.filter((f) => ids.has(f.id) && f.blocking === false).length;
  return {
    blocking: Math.max(0, round.merged.blocking - notBlocking),
    sharedBy: sharedCounts.length > 0 ? Math.max(...sharedCounts) : null,
    shared: sharedCounts.length,
    outcomes: [...counts].map(([outcome, count]) => ({ outcome, count })),
    // A finding raised in round n on fix code was written by round n-1's fix.
    onFixOfRound: onFix ? Math.max(1, round.round - 1) : null,
    pending: !round.resolved,
  };
}

function rowState(round: ReviewRoundDetail): FactoryAgentState {
  if (round.abandoned) return "stopped";
  if (!round.resolved) return "running";
  if (round.waiting) return "needs-you";
  return "done";
}

/** What a reviewer's own run says, for a round whose record is not written yet. */
export interface LiveReport {
  verdict: ReviewVerdict | null;
  blocking: number;
}

/**
 * The reviewers of a round still in flight carry only a label and a run id:
 * the verdicts land when the round resolves. A finished member's report is on
 * its run, so the cells and lines of a live round read it from there.
 */
export function liveReport(report: unknown): LiveReport | null {
  const view = parseReport(report);
  return view && view.kind === "review" ? { verdict: view.verdict, blocking: view.blocking.length } : null;
}

/** The table for a task's rounds; `null` when there are no records, so the legacy rendering stays. */
export function roundsTable(
  rounds: readonly ReviewRoundDetail[],
  /** Reports of the run ids of reviewers still out, by run id. */
  live: ReadonlyMap<string, LiveReport> = new Map(),
): RoundsTable | null {
  if (rounds.length === 0) return null;
  const columns: string[] = [];
  for (const r of rounds) for (const rv of r.reviewers) if (!columns.includes(rv.label)) columns.push(rv.label);
  const rows = rounds.map<RoundRow>((round) => {
    const ledger = ledgerRows(round);
    return {
      round: round.round,
      state: rowState(round),
      cells: columns.map((label) => {
        const rv = round.reviewers.find((x) => x.label === label);
        return rv ? reviewerCell(rv, round.resolved, rv.run_id ? (live.get(rv.run_id) ?? null) : null) : { kind: "none" };
      }),
      merged: mergedCell(round, ledger),
      ledger,
      growth: round.growth
        ? {
            originalLines: round.growth.original_lines,
            fixLines: round.growth.fix_lines,
            onFixCode: round.growth.blocking_on_fix_code,
            blocking: round.growth.blocking,
          }
        : null,
      cost: round.round_cost_usd ?? null,
      abandoned: round.abandoned,
      leadTake: round.lead_take?.text ?? null,
    };
  });
  return { columns, rows };
}

/** The round the loop waits on the owner for, if any (the newest). */
export function waitingRound(rounds: readonly ReviewRoundDetail[]): ReviewRoundDetail | null {
  for (let i = rounds.length - 1; i >= 0; i--) if (rounds[i].waiting) return rounds[i];
  return null;
}

/** The newest round whose reviewers are still out. */
export function runningRound(rounds: readonly ReviewRoundDetail[]): ReviewRoundDetail | null {
  for (let i = rounds.length - 1; i >= 0; i--) if (!rounds[i].resolved && !rounds[i].abandoned) return rounds[i];
  return null;
}

export interface AskModel {
  round: number;
  rounds: number;
  blockingLeft: number;
  open: LedgerRow[];
  numbers: { original: number; fixes: number; onFixCode: number; blocking: number; cost: number } | null;
  leadTake: string | null;
  /** The answers offered, in the card's order. */
  options: ReviewLoopAnswer[];
  /** The round the primary button runs. */
  nextRound: number;
  reason: LoopReason | null;
}

const ANSWER_ORDER: readonly ReviewLoopAnswer[] = ["run_round", "accept", "take_over"];

/** What the ask card shows for a waiting round; it offers only the answers the backend listed. */
export function askModel(waiting: ReviewRoundDetail, rounds: readonly ReviewRoundDetail[]): AskModel {
  const ledger = ledgerRows(waiting);
  const options = ANSWER_ORDER.filter(
    (a) => (waiting.options ?? []).includes(a) && (a !== "run_round" || waiting.run_round_offered !== false),
  );
  const cost = rounds.reduce((sum, r) => sum + (r.round_cost_usd ?? 0), 0);
  const counted = waiting.rounds_counted ?? waiting.round;
  const g = waiting.growth;
  return {
    round: waiting.round,
    rounds: counted,
    blockingLeft: waiting.open_blocking,
    open: ledger.filter((f) => f.outcome === "open"),
    numbers: g
      ? {
          original: g.original_lines,
          fixes: g.fix_lines,
          onFixCode: g.blocking_on_fix_code,
          blocking: g.blocking,
          cost,
        }
      : null,
    leadTake: waiting.lead_take?.text ?? null,
    options,
    nextRound: counted + 1,
    reason: waiting.waiting_reason ?? null,
  };
}
