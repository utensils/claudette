// Pure grouping of a task's runs into review rounds. A round with several
// reviewers is recorded in the factory's event log as `note` events
// (`src/factory/review_merge.rs`): the seal names the member run ids, and the
// group's resolution names its merge run or its outcome. Runs are joined to a
// round by those ids only. A round whose notes are not among the events the
// drawer has is not guessed at: its runs are listed one by one, as any other
// run.
import {
  REVIEW_GROUP_MERGING_NOTE,
  REVIEW_GROUP_NOTE,
  REVIEW_GROUP_RESOLVED_NOTE,
  REVIEW_MEMBER_UNPLANNED_NOTE,
  type FactoryEvent,
  type FactoryRun,
  type ReviewGroupOutcome,
  type ReviewTally,
} from "../../../types/factory";
import { findingAt, type FindingView } from "./reportModel";

export interface RoundMember {
  runId: string;
  /** `null` when the member never got a run (or its row is not loaded). */
  run: FactoryRun | null;
  /** The reviewer's label as findings name it (`raisedBy`), when recorded. */
  label: string | null;
  /** The tally's status; for a member with no run, why it did not start. */
  status: string | null;
  /** The recipe agent this run stood in for. */
  fallbackFrom: string | null;
  /** This member's report is the round's result (one valid report). */
  isResult: boolean;
}

/** The member finding a consolidated report's source id stands for. */
export interface SourceFinding {
  /** The reviewer's label. */
  label: string;
  finding: FindingView;
}

export type RoundState = "pending" | "merging" | ReviewGroupOutcome;

export interface ReviewRound {
  groupId: string;
  /** When the round was sealed. */
  sealedAt: string;
  state: RoundState;
  members: RoundMember[];
  /** The consolidating run; `null` unless the round reached a merge and its row is loaded. */
  mergeRun: FactoryRun | null;
  /** Why the round was not merged or did not start. */
  reason: string | null;
  /** How many reviewers handed in a report, when the round's notes say. */
  reported: number | null;
  /**
   * Member findings by the id a consolidated report names them with
   * (`<reviewer label>-<n>`), for the ids the merging note lists and whose
   * member report is loaded.
   */
  sources: Record<string, SourceFinding>;
}

export type HistoryEntry =
  | { kind: "run"; key: string; at: string; run: FactoryRun }
  | { kind: "round"; key: string; at: string; round: ReviewRound };

type Json = Record<string, unknown>;

const isObject = (v: unknown): v is Json => !!v && typeof v === "object" && !Array.isArray(v);
const str = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null);
const ids = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x !== "") : [];

function tallies(v: unknown): ReviewTally[] {
  if (!Array.isArray(v)) return [];
  const out: ReviewTally[] = [];
  for (const t of v) {
    if (!isObject(t)) continue;
    const run_id = str(t.run_id);
    if (!run_id) continue;
    out.push({
      run_id,
      label: str(t.label) ?? "",
      status: str(t.status) ?? "",
      verdict: str(t.verdict),
      blocking: typeof t.blocking === "number" ? t.blocking : null,
      fallback_from: str(t.fallback_from),
    });
  }
  return out;
}

/**
 * Resolve the merging note's stamped ids to member findings: `sources` is
 * `[{id, label}]`, `labels` is `[[label, run_id]]`, and id `<label>-<n>` is
 * finding `n` (from 1) of that run's report.
 */
function sourceFindings(note: Json | undefined, byId: Map<string, FactoryRun>): Record<string, SourceFinding> {
  const runOf = new Map<string, string>();
  for (const pair of Array.isArray(note?.labels) ? note.labels : []) {
    if (!Array.isArray(pair)) continue;
    const [label, runId] = [str(pair[0]), str(pair[1])];
    if (label && runId) runOf.set(label, runId);
  }
  const out: Record<string, SourceFinding> = {};
  for (const source of Array.isArray(note?.sources) ? note.sources : []) {
    if (!isObject(source)) continue;
    const [id, label] = [str(source.id), str(source.label)];
    if (!id || !label || !id.startsWith(`${label}-`)) continue;
    const n = Number(id.slice(label.length + 1));
    const finding = findingAt(byId.get(runOf.get(label) ?? "")?.report, n);
    if (finding) out[id] = { label, finding };
  }
  return out;
}

const OUTCOMES: readonly ReviewGroupOutcome[] = ["single", "failed", "merge_refused", "abandoned"];

function noteOf(event: FactoryEvent): { name: string; data: Json } | null {
  if (event.kind !== "note" || !isObject(event.data)) return null;
  const name = str(event.data.event);
  return name ? { name, data: event.data } : null;
}

/** The review rounds of `taskId` that `events` record, oldest first. */
export function reviewRounds(
  runs: readonly FactoryRun[],
  events: readonly FactoryEvent[],
  taskId: string,
): ReviewRound[] {
  const byId = new Map(runs.map((r) => [r.id, r]));
  const sealed = new Map<string, { at: string; members: string[] }>();
  const resolution = new Map<string, Json & { name: string }>();
  const unplanned = new Map<string, { label: string | null; reason: string | null }>();

  for (const event of events) {
    const note = noteOf(event);
    if (!note) continue;
    if (note.name === REVIEW_MEMBER_UNPLANNED_NOTE && event.run_id) {
      unplanned.set(event.run_id, { label: str(note.data.label), reason: str(note.data.reason) });
      continue;
    }
    if (event.task_id !== taskId) continue;
    const groupId = str(note.data.group_id) ?? event.run_id;
    if (!groupId) continue;
    if (note.name === REVIEW_GROUP_NOTE) {
      sealed.set(groupId, { at: event.created_at, members: ids(note.data.members) });
    } else if (note.name === REVIEW_GROUP_MERGING_NOTE || note.name === REVIEW_GROUP_RESOLVED_NOTE) {
      // A group resolves once; should both notes exist, the merge is what ran.
      if (resolution.get(groupId)?.name !== REVIEW_GROUP_MERGING_NOTE) {
        resolution.set(groupId, { ...note.data, name: note.name });
      }
    }
  }

  const rounds: ReviewRound[] = [];
  const groupIds = new Set([...sealed.keys(), ...resolution.keys()]);
  for (const groupId of groupIds) {
    const seal = sealed.get(groupId);
    const end = resolution.get(groupId);
    // The resolving notes repeat the members, so a round whose seal fell out
    // of the loaded events is still whole.
    const memberIds = seal?.members.length ? seal.members : ids(end?.members);
    if (memberIds.length === 0) continue;
    const tallyOf = new Map(tallies(end?.tallies).map((t) => [t.run_id, t]));

    let state: RoundState = "pending";
    let mergeRun: FactoryRun | null = null;
    let resultRunId: string | null = null;
    if (end?.name === REVIEW_GROUP_MERGING_NOTE) {
      state = "merging";
      mergeRun = byId.get(str(end.merge_run_id) ?? "") ?? null;
    } else if (end) {
      const outcome = str(end.outcome) as ReviewGroupOutcome | null;
      state = outcome && OUTCOMES.includes(outcome) ? outcome : "failed";
      resultRunId = state === "single" ? str(end.result_run_id) : null;
    }

    const members = memberIds.map((runId): RoundMember => {
      const tally = tallyOf.get(runId);
      const never = unplanned.get(runId);
      const run = byId.get(runId) ?? null;
      return {
        runId,
        run,
        label: tally?.label || never?.label || null,
        status: run ? null : (never?.reason ?? tally?.status ?? null),
        fallbackFrom: tally?.fallback_from ?? null,
        isResult: runId === resultRunId,
      };
    });
    const reported = end ? [...tallyOf.values()].filter((t) => t.verdict != null).length : null;
    const firstRun = members
      .map((m) => m.run?.created_at)
      .filter((at): at is string => !!at)
      .sort()[0];
    rounds.push({
      groupId,
      sealedAt: seal?.at ?? firstRun ?? "",
      state,
      members,
      mergeRun,
      reason: str(end?.reason),
      reported,
      sources: end?.name === REVIEW_GROUP_MERGING_NOTE ? sourceFindings(end, byId) : {},
    });
  }
  return rounds.sort((a, b) => a.sealedAt.localeCompare(b.sealedAt));
}

/**
 * A task's run history, oldest first: each review round as one entry holding
 * its member runs and consolidated result, every other run on its own.
 */
export function taskHistory(
  runs: readonly FactoryRun[],
  events: readonly FactoryEvent[],
  taskId: string,
): HistoryEntry[] {
  const rounds = reviewRounds(runs, events, taskId);
  const grouped = new Set<string>();
  for (const round of rounds) {
    for (const m of round.members) if (m.run) grouped.add(m.run.id);
    if (round.mergeRun) grouped.add(round.mergeRun.id);
  }
  const entries: HistoryEntry[] = [
    ...runs
      .filter((r) => r.task_id === taskId && !grouped.has(r.id))
      .map((run): HistoryEntry => ({ kind: "run", key: run.id, at: run.created_at, run })),
    ...rounds.map((round): HistoryEntry => ({ kind: "round", key: round.groupId, at: round.sealedAt, round })),
  ];
  return entries.sort((a, b) => a.at.localeCompare(b.at));
}
