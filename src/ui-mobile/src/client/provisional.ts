import { arr, asRecord, num, str, type Json } from "./decode";

// PROVISIONAL: everything here is typed from issues #1184 (A1, inbox),
// #1185 (A2, changes), #1186 (A3, usage) and #1187 (A4, factories), whose
// server side has not merged. When one merges, change its names and wire
// shapes here (and its fixtures in ./mockHost.ts); nothing else in the
// client names them. Features listed here are gated like any other, so a
// host that lacks them (every host today) hides them.

// ---------- A1: inbox (#1184) ----------

export const INBOX_FEATURE = "inbox";
export const INBOX_METHOD = "inbox_feed";
/** The change event: carries no content; the client refetches. */
export const INBOX_CHANGED_EVENT = "inbox-changed";

/** A1's "no longer pending" error, which answering a gone item returns. */
export function isNoLongerPendingMessage(message: string): boolean {
  return /no longer pending/i.test(message);
}

interface ItemContext {
  /** Stable across refetches: kind, chat session and tool use. */
  id: string;
  workspaceId: string;
  workspaceName: string | null;
  repositoryName: string | null;
  chatSessionId: string;
  /** The id the answer RPC takes. */
  toolUseId: string;
  /** Unix ms, when the host says. */
  waitingSince: number | null;
}

export interface QuestionOption {
  label: string;
  description: string | null;
}

export interface AgentQuestion {
  question: string;
  header: string | null;
  options: QuestionOption[];
  multiSelect: boolean;
}

export type NeedsYouItem =
  | (ItemContext & { kind: "question"; questions: AgentQuestion[] })
  | (ItemContext & { kind: "plan"; planFile: string | null; stepCount: number | null })
  | (ItemContext & { kind: "permission"; toolName: string; target: string | null });

export type NeedsYouKind = NeedsYouItem["kind"];

export interface RunningItem {
  /** The chat session id. */
  id: string;
  workspaceId: string;
  workspaceName: string | null;
  chatSessionId: string;
  title: string | null;
  startedAt: number | null;
  latestTool: string | null;
  latestTarget: string | null;
}

export interface InboxFeed {
  needsYou: NeedsYouItem[];
  running: RunningItem[];
  summary: { running: number; needsYou: number; serverTime: number | null };
}

export function inboxItemId(kind: NeedsYouKind, chatSessionId: string, toolUseId: string): string {
  return `${kind}:${chatSessionId}:${toolUseId}`;
}

/** A time as Unix ms, from a number or an RFC 3339 string. */
function time(obj: Json, key: string): number | null {
  const n = num(obj, key);
  if (n !== null) return n;
  const s = str(obj, key);
  if (s === null) return null;
  const t = Date.parse(s);
  return Number.isNaN(t) ? null : t;
}

function decodeQuestion(raw: unknown): AgentQuestion | null {
  const q = asRecord(raw);
  const question = q && str(q, "question");
  if (!q || question === null) return null;
  const options: QuestionOption[] = [];
  for (const o of arr(q, "options")) {
    const opt = asRecord(o);
    const label = opt && str(opt, "label");
    if (opt && label !== null) options.push({ label, description: str(opt, "description") });
  }
  return {
    question,
    header: str(q, "header"),
    options,
    multiSelect: q.multi_select === true,
  };
}

function decodeNeedsYou(raw: unknown): NeedsYouItem | null {
  const o = asRecord(raw);
  if (!o) return null;
  const kind = str(o, "kind");
  const chatSessionId = str(o, "chat_session_id");
  const toolUseId = str(o, "tool_use_id");
  const workspaceId = str(o, "workspace_id");
  if (!chatSessionId || !toolUseId || !workspaceId) return null;
  const base = {
    workspaceId,
    workspaceName: str(o, "workspace_name"),
    repositoryName: str(o, "repository_name"),
    chatSessionId,
    toolUseId,
    waitingSince: time(o, "waiting_since"),
  };
  switch (kind) {
    case "question": {
      const questions = arr(o, "questions")
        .map(decodeQuestion)
        .filter((q): q is AgentQuestion => q !== null);
      return { ...base, id: inboxItemId(kind, chatSessionId, toolUseId), kind, questions };
    }
    case "plan":
      return {
        ...base,
        id: inboxItemId(kind, chatSessionId, toolUseId),
        kind,
        planFile: str(o, "plan_file"),
        stepCount: num(o, "step_count"),
      };
    case "permission":
      return {
        ...base,
        id: inboxItemId(kind, chatSessionId, toolUseId),
        kind,
        toolName: str(o, "tool_name") ?? "",
        target: str(o, "target"),
      };
    default:
      // A kind from a newer host: skipped, not an error.
      return null;
  }
}

function decodeRunning(raw: unknown): RunningItem | null {
  const o = asRecord(raw);
  const chatSessionId = o && str(o, "chat_session_id");
  const workspaceId = o && str(o, "workspace_id");
  if (!o || !chatSessionId || !workspaceId) return null;
  return {
    id: chatSessionId,
    workspaceId,
    workspaceName: str(o, "workspace_name"),
    chatSessionId,
    title: str(o, "title"),
    startedAt: time(o, "started_at"),
    latestTool: str(o, "latest_tool"),
    latestTarget: str(o, "latest_target"),
  };
}

function uniqueById<T extends { id: string }>(items: T[]): T[] {
  const seen = new Set<string>();
  return items.filter((i) => !seen.has(i.id) && (seen.add(i.id), true));
}

/** Read A1's feed. `null` when the reply is not a feed at all. */
export function decodeInboxFeed(raw: unknown): InboxFeed | null {
  const o = asRecord(raw);
  if (!o || !Array.isArray(o.needs_you) || !Array.isArray(o.running)) return null;
  const needsYou = uniqueById(
    o.needs_you.map(decodeNeedsYou).filter((i): i is NeedsYouItem => i !== null),
  );
  const running = uniqueById(
    o.running.map(decodeRunning).filter((i): i is RunningItem => i !== null),
  );
  const summary = asRecord(o.summary);
  return {
    needsYou,
    running,
    summary: {
      running: (summary && num(summary, "running")) ?? running.length,
      needsYou: (summary && num(summary, "needs_you")) ?? needsYou.length,
      serverTime: summary ? time(summary, "server_time") : null,
    },
  };
}

// ---------- A2: changes (#1185) ----------

export const CHANGES_FEATURE = {
  commits: "commits",
  checks: "checks",
  createPr: "create_pr",
  churn: "churn",
} as const;

export interface CommitSummary {
  hash: string;
  subject: string;
  author: string;
  date: string;
  additions?: number | null;
  deletions?: number | null;
}

/** `"pending"`, `"success"`, `"failure"`, `"neutral"`, or a newer status. */
export type CheckStatus = string;

export interface WorkspaceChecks {
  pr: { number: number; url: string; state: string } | null;
  overall: CheckStatus | null;
  checks: { name: string; status: CheckStatus; url?: string | null }[];
}

export interface WorkspaceChurn {
  workspace_id: string;
  additions: number;
  deletions: number;
}

// ---------- A3: usage (#1186) ----------

export const USAGE_FEATURE = {
  usage: "usage",
  planLimits: "plan_limits",
  models: "models",
  photoAttachments: "photo_attachments",
} as const;

export type UsageRange = "today" | "30d";

export interface UsageSummary {
  cost_usd: number;
  sessions: number;
  success_rate: number | null;
  tokens: number;
  by_model: { model: string; cost_usd: number }[];
}

export interface PlanLimitWindow {
  provider: string;
  name: string;
  percent_used: number | null;
  resets_at: string | null;
  /** Set when the provider is signed out or unreachable. */
  unavailable?: string | null;
}

export interface ModelOption {
  backend_id: string;
  model: string;
  display_name: string;
  efforts?: string[];
}

// ---------- A4: factories (#1187) ----------

/** Reserved in Rust (`factories::FACTORIES`); no host advertises it yet. */
export const FACTORIES_FEATURE = "factories";
/** The desktop's existing factory event; A4 decides whether it reaches the phone. */
export const FACTORY_UPDATED_EVENT = "factory-updated";

// ---------- Method table ----------

/** Params and results of the provisional methods. Names are guesses until each area merges. */
export interface ProvisionalMethods {
  inbox_feed: { params: Record<string, never>; result: unknown };
  list_workspace_commits: { params: { workspace_id: string }; result: CommitSummary[] };
  get_workspace_checks: { params: { workspace_id: string }; result: WorkspaceChecks };
  create_pull_request: {
    params: { workspace_id: string; title: string; body: string; base: string; draft: boolean };
    result: { number: number; url: string };
  };
  get_workspace_churn_batch: { params: { workspace_ids: string[] }; result: WorkspaceChurn[] };
  get_usage_summary: { params: { range: UsageRange }; result: UsageSummary };
  get_plan_limits: { params: Record<string, never>; result: PlanLimitWindow[] };
  list_models: { params: Record<string, never>; result: ModelOption[] };
  // A4 pins these from the desktop's existing IPC methods; until its
  // mapping table lands they are untyped.
  factory_portfolio: { params: Record<string, unknown>; result: unknown };
  factory_overview: { params: Record<string, unknown>; result: unknown };
  factory_runs: { params: Record<string, unknown>; result: unknown };
  factory_owner_action_complete: { params: Record<string, unknown>; result: unknown };
  factory_review_loop_answer: { params: Record<string, unknown>; result: unknown };
}
