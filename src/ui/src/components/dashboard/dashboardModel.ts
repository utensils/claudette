// Pure helpers behind the dashboard: status buckets, the needs-you queue,
// search, status filters and grouping. No React, no store access, so every
// rule is unit-tested in dashboardModel.test.ts.

import type { AgentStatus } from "../../types/workspace";
import type { SessionAttentionKind } from "../../types/chat";
import { agentStatusState, type AgentStatusState } from "../../utils/agentStatusState";
import { subagentSessionKey } from "../../types/subagent";
import { workspaceRowBadge } from "../sidebar/workspaceRowState";
import { runAsks } from "../workflows/run/askingRuns";
import type { ActiveWorkflowRun } from "../../types/workflowRuns";
import { readableName } from "../../utils/readableName";
import { revealHidden } from "../../utils/revealInvisible";
import { parseChatTimestamp } from "../../utils/parseChatTimestamp";

/** Status filter chips, left to right. `review` = done + plan. */
export const STATUS_FILTERS = ["all", "running", "needs-you", "review", "failed", "idle", "sleeping"] as const;
export type DashboardStatusFilter = (typeof STATUS_FILTERS)[number];
export type DashboardStatusBucket = Exclude<DashboardStatusFilter, "all">;

export const GROUP_BY_OPTIONS = ["project", "status", "none"] as const;
export type DashboardGroupBy = (typeof GROUP_BY_OPTIONS)[number];

/** Card and group order: whoever needs you first, idle last. */
export const STATUS_ORDER: readonly AgentStatusState[] = [
  "needs-you",
  "running",
  "plan",
  "done",
  "stopped",
  "idle",
  "sleeping",
];

/** Which chip a card's glyph state counts under. */
export function statusBucket(state: AgentStatusState): DashboardStatusBucket {
  switch (state) {
    case "needs-you":
      return "needs-you";
    case "plan":
    case "done":
      return "review";
    case "running":
      return "running";
    case "stopped":
      return "failed";
    case "idle":
      return "idle";
    case "sleeping":
      return "sleeping";
  }
}

export interface WorkspaceAttentionFlags {
  /** A session has a pending question or tool approval. */
  question: boolean;
  /** A session has a plan waiting for approval. */
  plan: boolean;
}

/** A workspace card's glyph state, with the same precedence as the sidebar. */
export function cardStatus(
  agentStatus: AgentStatus,
  flags: WorkspaceAttentionFlags,
  unreadCompletion: boolean,
  sleeping = false,
  backgroundAgents = false,
): AgentStatusState {
  return agentStatusState({
    agentStatus,
    sleeping,
    backgroundAgents,
    needsAttention: flags.question || flags.plan,
    attentionKind: flags.question ? "Ask" : flags.plan ? "Plan" : null,
    unreadCompletion,
  });
}

// --- Needs you ---------------------------------------------------------

export type NeedsYouKind = "question" | "approval" | "plan";

export interface NeedsYouItem {
  kind: NeedsYouKind;
  workspaceId: string;
  sessionId: string;
  /** The question text, or "" when the caller should fall back to a label. */
  summary: string;
}

/** The session fields the queue and the card glyph read. */
export interface NeedsYouSession {
  id: string;
  /** Written by the store (`syncSessionAttention` and the agent stream);
   *  the sidebar row and the session tab read the same two fields. */
  needs_attention?: boolean;
  attention_kind?: SessionAttentionKind | null;
}

export interface NeedsYouInput {
  /** Active workspaces in display order. `remote_connection_id` keys the
   *  sub-agent controls of a remote workspace's sessions. */
  workspaces: readonly { id: string; remote_connection_id?: string | null }[];
  sessionsByWorkspace: Record<string, readonly NeedsYouSession[] | undefined>;
  agentQuestions: Record<string, { questions: readonly { question: string }[] } | undefined>;
  agentApprovals: Record<string, unknown>;
  planApprovals: Record<string, { planContent?: string | null } | undefined>;
  /** Pending sub-agent approvals, keyed by `subagentSessionKey`. */
  subagentControls?: Record<string, readonly unknown[] | undefined>;
  /** Workflows at work: one that asks the owner is a question in its chat. */
  workflowRuns?: readonly ActiveWorkflowRun[];
}

/** First meaningful line of a markdown plan, without heading or list marks. */
export function planSummary(content: string | null | undefined): string {
  for (const raw of (content ?? "").split("\n")) {
    const line = raw.replace(/^\s*(#{1,6}\s+|[-*+]\s+|\d+\.\s+)/, "").trim();
    if (line) return line.length > 160 ? `${line.slice(0, 157)}...` : line;
  }
  return "";
}

/**
 * One row per pending question, tool approval and plan approval in an
 * active workspace, in workspace order. A session whose sub-agent waits
 * for approval gets one approval row (the store counts it as needing you
 * too), merged with the session's own tool approval: the queue keys rows
 * by kind and session, and its action opens that session either way.
 */
export function deriveNeedsYou(input: NeedsYouInput): NeedsYouItem[] {
  const items: NeedsYouItem[] = [];
  for (const ws of input.workspaces) {
    for (const session of input.sessionsByWorkspace[ws.id] ?? []) {
      const q = input.agentQuestions[session.id];
      if (q) {
        items.push({
          kind: "question",
          workspaceId: ws.id,
          sessionId: session.id,
          summary: q.questions[0]?.question ?? "",
        });
      }
      const key = subagentSessionKey(ws.remote_connection_id ?? null, session.id);
      // A resolved control leaves an empty list behind, so test the length.
      const childWaiting = (input.subagentControls?.[key]?.length ?? 0) > 0;
      if (input.agentApprovals[session.id] || childWaiting) {
        items.push({ kind: "approval", workspaceId: ws.id, sessionId: session.id, summary: "" });
      }
      const plan = input.planApprovals[session.id];
      if (plan) {
        items.push({
          kind: "plan",
          workspaceId: ws.id,
          sessionId: session.id,
          summary: planSummary(plan.planContent),
        });
      }
    }
    for (const run of input.workflowRuns ?? []) {
      const sessionId = run.chat_session_id;
      if (run.workspace_id !== ws.id || run.status !== "needs_owner" || !sessionId) continue;
      if (items.some((i) => i.kind === "question" && i.sessionId === sessionId)) continue;
      const summary = revealHidden(run.title ?? readableName(run.workflow_id));
      items.push({ kind: "question", workspaceId: ws.id, sessionId, summary });
    }
  }
  return items;
}

/**
 * Per-workspace attention flags for the card glyph. Read from the sessions'
 * `needs_attention` / `attention_kind` through the sidebar row's own
 * `workspaceRowBadge`, so a card always shows what its sidebar row shows:
 * a session holding both a plan and a question reads as its stored kind
 * (Plan), a question in any session outranks a plan in another, and a
 * sub-agent waiting for approval counts because the store folds pending
 * sub-agent controls into `needs_attention`.
 */
export function attentionFlagsByWorkspace(input: NeedsYouInput): Map<string, WorkspaceAttentionFlags> {
  const flags = new Map<string, WorkspaceAttentionFlags>();
  for (const ws of input.workspaces) {
    const sessions = (input.sessionsByWorkspace[ws.id] ?? []).map((s) => ({
      needs_attention: s.needs_attention ?? false,
      attention_kind: s.attention_kind ?? null,
    }));
    // Unread completions and busy state are the card's own concern.
    const asks = runAsks(input.workflowRuns, ws.id);
    const badge = workspaceRowBadge(sessions, false, undefined, false, asks);
    if (badge === "ask") flags.set(ws.id, { question: true, plan: false });
    else if (badge === "plan") flags.set(ws.id, { question: false, plan: true });
  }
  return flags;
}

// --- Filtering and grouping -------------------------------------------

export interface DashboardEntry {
  id: string;
  name: string;
  branch: string;
  repoId: string;
  repoName: string;
  status: AgentStatusState;
  /** ISO timestamp of the last activity, for ordering inside a group. */
  lastUsed: string;
}

export function matchesQuery(entry: DashboardEntry, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return (
    entry.name.toLowerCase().includes(q) ||
    entry.branch.toLowerCase().includes(q) ||
    entry.repoName.toLowerCase().includes(q)
  );
}

export function matchesStatus(entry: DashboardEntry, filter: DashboardStatusFilter): boolean {
  return filter === "all" || statusBucket(entry.status) === filter;
}

/** Chip counts over the search results (before the status filter). */
export function statusFilterCounts(
  entries: readonly DashboardEntry[],
  query: string,
): Record<DashboardStatusFilter, number> {
  const counts: Record<DashboardStatusFilter, number> = {
    all: 0,
    running: 0,
    "needs-you": 0,
    review: 0,
    failed: 0,
    idle: 0,
    sleeping: 0,
  };
  for (const entry of entries) {
    if (!matchesQuery(entry, query)) continue;
    counts.all++;
    counts[statusBucket(entry.status)]++;
  }
  return counts;
}

/**
 * The header's live counts, taken from the same buckets as the status
 * chips so "3 agents running, 1 needs you" always matches the Running and
 * Needs you chips. A busy workspace that is also asking counts as needing
 * you, not as running; a plan waiting for review counts under To review.
 */
export function liveCounts(entries: readonly DashboardEntry[]): { running: number; needYou: number } {
  const counts = statusFilterCounts(entries, "");
  return { running: counts.running, needYou: counts["needs-you"] };
}

/**
 * The header mascot's pose (Mascot board): working while any agent runs,
 * done when nothing runs but work is waiting for review, idle otherwise.
 * Needs-you is shown by the needs-you panel's own mascot, not here.
 */
export function dashboardMascotPose(
  entries: readonly DashboardEntry[],
): "working" | "done" | "idle" {
  const counts = statusFilterCounts(entries, "");
  if (counts.running > 0) return "working";
  if (counts.review > 0) return "done";
  return "idle";
}

export function filterEntries(
  entries: readonly DashboardEntry[],
  query: string,
  status: DashboardStatusFilter,
): DashboardEntry[] {
  return entries.filter((e) => matchesQuery(e, query) && matchesStatus(e, status));
}

function byStatusThenRecent(a: DashboardEntry, b: DashboardEntry): number {
  const sa = STATUS_ORDER.indexOf(a.status);
  const sb = STATUS_ORDER.indexOf(b.status);
  if (sa !== sb) return sa - sb;
  return b.lastUsed.localeCompare(a.lastUsed);
}

export interface DashboardGroup {
  /** Stable key: repo id, glyph state, or "all". */
  key: string;
  /** Repo name for project groups; glyph state for status groups; "" for none. */
  title: string;
  entries: DashboardEntry[];
  /** Per-status counts inside the group, in STATUS_ORDER, zeros dropped. */
  summary: { status: AgentStatusState; count: number }[];
}

function summarize(entries: readonly DashboardEntry[]): DashboardGroup["summary"] {
  return STATUS_ORDER.map((status) => ({
    status,
    count: entries.filter((e) => e.status === status).length,
  })).filter((s) => s.count > 0);
}

/**
 * Group filtered entries. Project groups follow `repoOrder` (the sidebar's
 * repo order); status groups follow STATUS_ORDER; `none` is one untitled
 * group. Cards inside a group sort by status, then most recent first.
 */
export function groupEntries(
  entries: readonly DashboardEntry[],
  groupBy: DashboardGroupBy,
  repoOrder: readonly string[] = [],
): DashboardGroup[] {
  if (groupBy === "none") {
    if (entries.length === 0) return [];
    const sorted = [...entries].sort(byStatusThenRecent);
    return [{ key: "all", title: "", entries: sorted, summary: summarize(sorted) }];
  }
  const buckets = new Map<string, DashboardEntry[]>();
  for (const entry of entries) {
    const key = groupBy === "project" ? entry.repoId : entry.status;
    const list = buckets.get(key);
    if (list) list.push(entry);
    else buckets.set(key, [entry]);
  }
  const rank = (key: string): number => {
    const order: readonly string[] = groupBy === "project" ? repoOrder : STATUS_ORDER;
    const i = order.indexOf(key);
    return i === -1 ? Number.MAX_SAFE_INTEGER : i;
  };
  return [...buckets.entries()]
    .sort(([a], [b]) => rank(a) - rank(b) || a.localeCompare(b))
    .map(([key, list]) => {
      const sorted = list.sort(byStatusThenRecent);
      return {
        key,
        title: groupBy === "project" ? sorted[0].repoName : key,
        entries: sorted,
        summary: summarize(sorted),
      };
    });
}

/**
 * Whether a group starts folded. The Sleeping status group does: nothing in
 * it runs, so it waits at the bottom until asked for. For it, an entry in
 * `collapsed` means the user opened it; for every other group it means the
 * user folded it. Either way the header toggles the same key.
 */
export function isGroupOpen(
  groupBy: DashboardGroupBy,
  groupKey: string,
  collapsed: Readonly<Record<string, true>>,
): boolean {
  const toggled = collapsed[`${groupBy}:${groupKey}`] === true;
  const foldedByDefault = groupBy === "status" && groupKey === "sleeping";
  return foldedByDefault ? toggled : !toggled;
}

/**
 * Whole days since the least recently used entry was last used, for the
 * Sleeping group's "oldest 31d". Null when no entry has a readable time.
 */
export function oldestAgeDays(entries: readonly DashboardEntry[], nowMs: number): number | null {
  let oldest = Number.POSITIVE_INFINITY;
  for (const entry of entries) {
    const t = parseChatTimestamp(entry.lastUsed);
    if (Number.isFinite(t) && t < oldest) oldest = t;
  }
  if (!Number.isFinite(oldest)) return null;
  return Math.max(0, Math.floor((nowMs - oldest) / 86_400_000));
}

/** Sum of the known costs in a group; null when none are known. */
export function groupCost(
  entries: readonly { id: string }[],
  costs: Record<string, number> | null,
): number | null {
  if (!costs) return null;
  let total = 0;
  let known = false;
  for (const e of entries) {
    const c = costs[e.id];
    if (c == null) continue;
    total += c;
    known = true;
  }
  return known ? total : null;
}

/** Index of the heatmap cell for today: week 0 (the last 7 days) on today's weekday. */
export function isTodayCell(cell: { week: number; dow: number }, now: Date = new Date()): boolean {
  return cell.week === 0 && cell.dow === now.getDay();
}

/**
 * The bucket holding the median session of a turns histogram, or -1 when
 * the histogram is empty. Buckets only, so it names a range, not a value.
 */
export function medianBucket(buckets: readonly number[]): number {
  const total = buckets.reduce((a, b) => a + b, 0);
  if (total === 0) return -1;
  const half = total / 2;
  let seen = 0;
  for (let i = 0; i < buckets.length; i++) {
    seen += buckets[i];
    if (seen >= half) return i;
  }
  return buckets.length - 1;
}
