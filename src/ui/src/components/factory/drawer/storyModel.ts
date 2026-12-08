// Pure view-models for the task drawer's story: one row per entry of the
// backend's `TaskStory`, in the order it gave them (oldest first), plus the
// closing "Next: ..." line. The words live in the `factoryDetail` locale
// namespace; this file only picks keys and parameters.
import type { IconName } from "../../ui";
import type { NextStep, StoryEntry, StoryFinding, TaskStage } from "../../../types/factory";
import { runAgentState, type FactoryAgentState } from "../shared/runAgentState";

export type StoryGlyph = { kind: "state"; state: FactoryAgentState } | { kind: "icon"; icon: IconName };

export interface FindingLine {
  priority: string | null;
  /** `path:line`, or the path alone. */
  location: string;
  /** One line. */
  text: string;
  /** The loop in force does not block on it. */
  notBlocking?: true;
}

export type StoryParams = Record<string, string | number>;

export interface StoryRow {
  key: string;
  at: string;
  glyph: StoryGlyph;
  /** Key under `story.` in `factoryDetail`. */
  tkey: string;
  params: StoryParams;
  /** "D3" for a decision. */
  label: string | null;
  /** The lead's reason, or the owner's note, quoted under the line. */
  quote: string | null;
  findings: FindingLine[];
  /** A run row: the run whose report expands under it. */
  runId: string | null;
  /** Stages named by `params.from` / `params.to` need the app's stage words. */
  stages: { from: TaskStage | null; to: TaskStage | null } | null;
  /** A run row: "5 of 6 checks passed", "1 not verified". */
  checks: { passed: number; total: number; unverified: number } | null;
  /** A run row: who ran it. */
  agent: { backend: string | null; model: string | null } | null;
}

/** Findings shown inline under a review round before "and n more". */
export const STORY_FINDINGS_SHOWN = 6;

const oneLine = (text: string) => text.replace(/\s+/g, " ").trim();

export function findingLine(f: StoryFinding): FindingLine {
  return {
    priority: f.priority,
    location: f.line != null ? `${f.path}:${f.line}` : f.path,
    text: oneLine(f.scenario),
    ...(f.blocking === false ? { notBlocking: true as const } : {}),
  };
}

function blank(over: Partial<StoryRow> & Pick<StoryRow, "key" | "at" | "glyph" | "tkey">): StoryRow {
  return { params: {}, label: null, quote: null, findings: [], runId: null, stages: null, checks: null, agent: null, ...over };
}

/** Row for one story entry. */
export function storyRow(entry: StoryEntry, index: number): StoryRow {
  switch (entry.kind) {
    case "decision":
      return blank({
        key: `decision-${entry.event_id}`,
        at: entry.at,
        glyph: { kind: "icon", icon: "flag" },
        tkey: "decision",
        params: { summary: entry.summary },
        label: entry.seq != null ? `D${entry.seq}` : null,
        quote: entry.reason,
      });
    case "stage_changed":
      return blank({
        key: `stage-${entry.event_id}`,
        at: entry.at,
        glyph: { kind: "icon", icon: "chevron-right" },
        tkey: entry.from && entry.to ? "stage_from_to" : "stage_to",
        stages: { from: entry.from, to: entry.to },
      });
    case "run": {
      const state = runAgentState({ status: entry.status });
      const hasChecks = entry.checks_total > 0 || entry.unverified > 0;
      return blank({
        key: `run-${entry.run_id}`,
        at: entry.at,
        glyph: { kind: "state", state },
        tkey: `run_${entry.status}`,
        params: { fix: entry.fix_round ?? 0, role: entry.role_kind },
        runId: entry.run_id,
        agent: { backend: entry.backend_id, model: entry.model },
        checks: hasChecks
          ? { passed: entry.checks_passed, total: entry.checks_total, unverified: entry.unverified }
          : null,
      });
    }
    case "review_round": {
      const t = entry.tally;
      const running = entry.finished_at === null && t.reading > 0;
      let tkey: string;
      let state: FactoryAgentState;
      if (running) {
        tkey = "round_running";
        state = "running";
      } else if (t.verdict === "changes_requested") {
        tkey = "round_changes";
        state = "stopped";
      } else if (t.verdict === "approve") {
        tkey = "round_approve";
        state = "done";
      } else {
        tkey = "round_no_report";
        state = "stopped";
      }
      return blank({
        key: `round-${entry.round}-${index}`,
        at: entry.at,
        glyph: { kind: "state", state },
        tkey,
        params: { round: entry.round, reviewers: t.reviewers, blocking: t.open_blocking ?? t.blocking },
        findings: entry.findings.map(findingLine),
      });
    }
    case "owner_action":
      return blank({
        key: `action-${entry.event_id}`,
        at: entry.at,
        glyph: entry.done_at ? { kind: "state", state: "done" } : { kind: "state", state: "needs-you" },
        tkey: entry.done_at ? "owner_action_done" : "owner_action_open",
        params: { summary: entry.summary },
      });
    case "change_request":
      return blank({
        key: `change-${entry.event_id}`,
        at: entry.at,
        glyph: { kind: "icon", icon: "edit" },
        tkey: "change_request",
        quote: entry.note,
      });
    case "member_ask":
      return memberAskRow(entry);
  }
}

const ASK_DECISIONS = new Set(["allow_once", "refuse", "answer"]);
const ASK_ESCALATIONS = new Set(["ask_owner", "timeout", "lead_unavailable"]);

/** The row for a member's ask routed to the lead: raised, decided, escalated or withdrawn. */
function memberAskRow(entry: Extract<StoryEntry, { kind: "member_ask" }>): StoryRow {
  const key = `ask-${entry.event_id}`;
  const params = { subject: entry.subject };
  const decision = entry.decision ?? "";
  switch (entry.phase) {
    case "raised":
      return blank({
        key,
        at: entry.at,
        glyph: { kind: "icon", icon: "chat" },
        tkey: entry.ask_kind === "command" ? "ask_raised_command" : "ask_raised_question",
        params,
      });
    case "decided":
      return blank({
        key,
        at: entry.at,
        glyph: { kind: "icon", icon: "flag" },
        tkey: ASK_DECISIONS.has(decision) ? `ask_decided_${decision}` : "ask_decided",
        params,
        quote: entry.reason ?? null,
      });
    case "escalated": {
      // `owner` and `refused` are the outcomes this version knows; a withdrawn
      // ask reads as withdrawn, and any other value gets the generic line.
      if (entry.outcome === "withdrawn") {
        return blank({ key, at: entry.at, glyph: { kind: "icon", icon: "close" }, tkey: "ask_withdrawn", params });
      }
      if (entry.outcome !== "owner" && entry.outcome !== "refused") {
        return blank({
          key,
          at: entry.at,
          glyph: { kind: "icon", icon: "chat" },
          tkey: "ask_generic",
          params,
          quote: entry.reason ?? null,
        });
      }
      const outcome = entry.outcome;
      return blank({
        key,
        at: entry.at,
        glyph: outcome === "owner" ? { kind: "state", state: "needs-you" } : { kind: "icon", icon: "stop" },
        tkey: ASK_ESCALATIONS.has(decision) ? `ask_escalated_${outcome}_${decision}` : `ask_escalated_${outcome}`,
        params,
        quote: entry.reason ?? null,
      });
    }
    case "withdrawn":
      return blank({
        key,
        at: entry.at,
        glyph: { kind: "icon", icon: "close" },
        tkey: "ask_withdrawn",
        params,
      });
    default:
      // A phase from a newer backend: a generic line, never a raw key.
      return blank({ key, at: entry.at, glyph: { kind: "icon", icon: "chat" }, tkey: "ask_generic", params });
  }
}

/** The rows of a story, oldest first. */
export function storyRows(entries: readonly StoryEntry[]): StoryRow[] {
  return entries.map(storyRow);
}

/** The key under `next.` for "Next: ...". Only an approval says anything about the owner. */
export function nextKey(next: NextStep): string {
  if (next.kind === "approve" && next.merge_after_approval) return "approve_merge";
  return next.kind;
}
