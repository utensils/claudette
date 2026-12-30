import { arr, asRecord, num, str, type Json } from "./decode";

// The area contracts of A1 (inbox, #1184), A2 (changes, #1185) and A3
// (usage, #1186). A4's (factories, #1187) is in ./factories.ts. Features
// listed here are gated like any other, so a host that lacks them hides
// them.

// ---------- A1: inbox (#1184), the host's real contract ----------
// Method `get_inbox` (params `{}` or `{summary_only: true}`), a full
// snapshot to refetch on every connect, change event and answer failure.

export const INBOX_FEATURE = "inbox";
export const INBOX_METHOD = "get_inbox";
/** The change event, payload `{workspace_id}` only: the client refetches. */
export const INBOX_CHANGED_EVENT = "inbox-changed";

/**
 * Whether an answer RPC's error means the item is gone (answered from
 * another client, or its agent ended). Mirrors
 * `claudette::ops::inbox::is_no_longer_pending`.
 */
export function isNoLongerPendingMessage(message: string): boolean {
  return (
    message.startsWith("No pending permission request for tool_use_id ") ||
    message.startsWith("No pending MCP interaction for tool_use_id ") ||
    message === "Session not found" ||
    message === "Agent session is not active"
  );
}

interface ItemContext {
  /** The host's `<chat_session_id>:<tool_use_id>`, stable while it waits. */
  id: string;
  workspaceId: string;
  workspaceName: string | null;
  repositoryName: string | null;
  chatSessionId: string;
  chatSessionName: string | null;
  /** The id the answer RPC takes. */
  toolUseId: string;
  /** Unix ms, when the host says. */
  waitingSince: number | null;
}

export interface QuestionOption {
  label: string;
  description: string | null;
  /** The option's id and kind, when an ACP agent asks a permission as a question. Older hosts don't say. */
  optionId?: string;
  kind?: string;
}

export interface AgentQuestion {
  question: string;
  header: string | null;
  options: QuestionOption[];
  multiSelect: boolean;
  /** The agent can do without an answer (ACP elicitation fields the schema does not require). */
  optional: boolean;
}

/**
 * One of an ACP agent's permission options, as the host lists it on a
 * permission item (`permission_options`). Id and kind are as the agent
 * sent them; `allowOnceOptionId` decides which one Allow sends.
 */
export interface PermissionOption {
  optionId: string;
  /** `allow_once`, `allow_always`, `reject_once`, `reject_always`, a kind this phone does not know, or empty. */
  kind: string;
  /** Sent only when the user has to choose by name (`lastingOptions`); older hosts never send it. */
  name: string | null;
}

export type NeedsYouItem =
  | (ItemContext & { kind: "question"; questions: AgentQuestion[] })
  | (ItemContext & { kind: "plan"; planFile: string | null; stepCount: number | null })
  | (ItemContext & {
      kind: "permission";
      toolName: string;
      target: string | null;
      /** `null` for non-ACP agents and from older hosts. Empty: it can only be denied. */
      permissionOptions: PermissionOption[] | null;
    });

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

/** The host's item id, for a reply that lacks one. */
export function inboxItemId(chatSessionId: string, toolUseId: string): string {
  return `${chatSessionId}:${toolUseId}`;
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

/** A question option's id and kind, or nothing for an ordinary question. */
export function optionRef(optionId: string | null, kind: string | null): Pick<QuestionOption, "optionId" | "kind"> {
  return optionId === null ? {} : { optionId, kind: kind ?? "" };
}

function decodeQuestion(raw: unknown): AgentQuestion | null {
  const q = asRecord(raw);
  const question = q && str(q, "question");
  if (!q || question === null) return null;
  const options: QuestionOption[] = [];
  for (const o of arr(q, "options")) {
    const opt = asRecord(o);
    const label = opt && str(opt, "label");
    if (opt && label !== null) options.push({ label, description: str(opt, "description"), ...optionRef(str(opt, "option_id"), str(opt, "kind")) });
  }
  return {
    question,
    header: str(q, "header"),
    options,
    multiSelect: q.multi_select === true,
    optional: q.optional === true,
  };
}

function decodePermissionOption(raw: unknown): PermissionOption | null {
  const o = asRecord(raw);
  const optionId = o && str(o, "option_id");
  const kind = o && str(o, "kind");
  if (!o || !optionId || kind === null) return null;
  return { optionId, kind, name: str(o, "name") };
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
    id: str(o, "id") ?? inboxItemId(chatSessionId, toolUseId),
    workspaceId,
    workspaceName: str(o, "workspace_name"),
    repositoryName: str(o, "repository_name"),
    chatSessionId,
    chatSessionName: str(o, "chat_session_name"),
    toolUseId,
    waitingSince: time(o, "waiting_since"),
  };
  switch (kind) {
    case "question": {
      const questions = arr(o, "questions")
        .map(decodeQuestion)
        .filter((q): q is AgentQuestion => q !== null);
      return { ...base, kind, questions };
    }
    case "plan":
      return {
        ...base,
        kind,
        // Absent for callers scoped to part of the machine.
        planFile: str(o, "plan_file_path"),
        stepCount: num(o, "step_count"),
      };
    case "permission":
      return {
        ...base,
        kind,
        toolName: str(o, "tool_name") ?? "",
        target: str(o, "target"),
        permissionOptions: Array.isArray(o.permission_options)
          ? o.permission_options.map(decodePermissionOption).filter((p): p is PermissionOption => p !== null)
          : null,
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
  const tool = asRecord(o.latest_tool);
  return {
    id: chatSessionId,
    workspaceId,
    workspaceName: str(o, "workspace_name"),
    chatSessionId,
    title: str(o, "chat_session_name"),
    startedAt: time(o, "started_at"),
    latestTool: tool && str(tool, "name"),
    latestTarget: tool && str(tool, "target"),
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
// Not provisional: the contract of `src/model/capabilities/changes.rs` and
// `src/ops/changes.rs`. Commits and churn are served by both hosts; PR
// status and creating a PR by the desktop only.

export const CHANGES_FEATURE = {
  commits: "commit_list",
  churn: "workspace_churn",
  prStatus: "pr_status",
  createPr: "create_pr",
} as const;

export interface CommitSummary {
  hash: string;
  short_hash: string;
  subject: string;
  author: string;
  /** Committer date, RFC 3339. */
  date: string;
  additions: number;
  deletions: number;
  files_changed: number;
}

/** `list_workspace_commits`: newest first, at most `limit` (default 100, max 500). */
export interface WorkspaceCommits {
  merge_base: string;
  commits: CommitSummary[];
  /** More commits exist than `limit` allowed. */
  truncated: boolean;
}

/** `"pending"`, `"success"`, `"failure"`, `"cancelled"`, `"skipped"`, or a newer status. */
export type CheckStatus = string;

export interface PullRequest {
  number: number;
  title: string;
  /** `"open"`, `"draft"`, `"merged"`, `"closed"`, or a newer state. */
  state: string;
  url: string;
  author: string;
  branch: string;
  base: string;
  draft: boolean;
  ci_status: CheckStatus | null;
  merged_at?: string | null;
}

export interface CiCheck {
  name: string;
  status: CheckStatus;
  url: string | null;
  started_at: string | null;
}

/** `get_pr_status` (desktop only). */
export interface PrStatus {
  workspace_id: string;
  /** The SCM provider plugin; `null` when none matches the repository. */
  provider: string | null;
  pull_request: PullRequest | null;
  checks: CiCheck[];
  /** Overall status of `checks`, else the PR's own rollup. */
  ci_status: CheckStatus | null;
  /** The provider's last error; earlier data may still be shown. */
  error: string | null;
}

/** `create_pull_request` (desktop only, Operator). */
export interface CreatedPullRequest {
  /** `false`: the branch already had this open PR, and nothing was opened. */
  created: boolean;
  pull_request: PullRequest;
}

/** One row of `get_workspace_churn`: lines from the workspace's agent commits. */
export interface WorkspaceChurn {
  workspace_id: string;
  additions: number;
  deletions: number;
  commits: number;
}

// ---------- A3: usage (#1186) ----------
// Final: matches `claudette::model::capabilities::usage` and the hosts'
// `usage` handlers. Only the desktop serves plan limits, models and photos.

export const USAGE_FEATURE = {
  usageSummary: "usage_summary",
  planLimits: "plan_limits",
  modelList: "model_list",
  photoAttachments: "photo_attachments",
  /** `RangeUsage.by_model` (#1240); both hosts. */
  usageByModel: "usage_by_model",
} as const;

/** Same as `USAGE_FEATURE.usageByModel`. */
export const USAGE_BY_MODEL_FEATURE = USAGE_FEATURE.usageByModel;

/** One row of `RangeUsage.by_model`: a window's cost that went to one model. */
export interface ModelCost {
  /** The model id the desktop shows (`claude-opus-5-5`, or one this phone has never seen); `null` for cost with no model recorded. */
  model: string | null;
  cost_usd: number;
}

/** One window of `get_usage_summary` (local calendar days). */
export interface RangeUsage {
  cost_usd: number;
  sessions: number;
  /** 0 to 1. */
  success_rate: number;
  input_tokens: number;
  output_tokens: number;
  /** 0 to 1. */
  cache_hit_rate: number;
  /** Only from hosts advertising `usage_by_model`: `cost_usd` split by model, most expensive first; sums to `cost_usd`. */
  by_model?: ModelCost[];
}

export interface UsageSummary {
  today: RangeUsage;
  "30d": RangeUsage;
}

export interface PlanWindow {
  /** The desktop's bucket key (`session_5h`, `week_all`, `codex_primary`, ...). */
  key: string;
  label: string;
  /** 0 to 100; null for an unbounded readout such as a credit balance. */
  percent_used: number | null;
  /** Unix ms; null when the provider gave none. */
  resets_at_ms: number | null;
  /** The desktop's readout (`"24%"`, `"$4.20"`). */
  display: string;
  exhausted: boolean;
}

export interface ProviderPlanLimits {
  /** `"claude"`, `"codex"`, `"antigravity"`, or a newer provider. */
  provider: string;
  available: boolean;
  /**
   * When unavailable: `"not_loaded"` (the desktop has not read this
   * provider since it started; not proof of sign-out), `"not_signed_in"`
   * (the provider refused the sign-in) or `"fetch_failed"`.
   */
  reason: string | null;
  plan: string | null;
  windows: PlanWindow[];
  fetched_at_ms: number | null;
}

export interface PlanLimits {
  providers: ProviderPlanLimits[];
}

export interface ModelEntry {
  id: string;
  label: string;
  context_window_tokens: number;
}

/**
 * A backend a new chat can use. The built-in Claude Code backend
 * (`id: "anthropic"`) comes with `models: []`: its curated models and
 * per-model effort levels live client-side, in the desktop's TS registry
 * (`src/ui/src/components/chat/modelRegistry.ts`, `reasoningControls.ts`,
 * `modelCapabilities.ts`).
 */
export interface BackendEntry {
  id: string;
  label: string;
  kind: string;
  default_model: string | null;
  models: ModelEntry[];
  supports_thinking: boolean;
  supports_effort: boolean;
  supports_fast_mode: boolean;
  /** Which effort scale to show: `"claude"`, `"codex"` or `"antigravity"`. */
  reasoning: string;
}

/** Only the backends the desktop's provider switches currently allow. */
export interface ModelList {
  backends: BackendEntry[];
  default_backend_id: string;
}

/** Host limits for `send_chat_photos` (PNG, JPEG, GIF or WebP, by content). */
export const PHOTO_LIMITS = {
  maxBytesPerPhoto: 3_932_160,
  maxPhotos: 4,
  maxTotalBytes: 9 * 1024 * 1024,
} as const;

export interface SendChatPhotosParams {
  chat_session_id: string;
  content: string;
  /**
   * Required. A retry after a successful send is answered
   * `duplicate: true` and not sent again; after a failed send it really
   * sends; while the first is still in flight it fails with "still in
   * progress" and should be retried shortly.
   */
  message_id: string;
  /** Base64 image bytes; the host ignores any name or type sent with them. */
  photos: { data_base64: string }[];
  permission_level?: string;
  model?: string;
  backend_id?: string;
  plan_mode?: boolean;
  effort?: string;
  thinking_enabled?: boolean;
  fast_mode?: boolean;
  mentioned_files?: string[];
}

// ---------- Method table ----------

/** Params and results of the A1 to A3 area methods (A4's are `FactoryMethods`). */
export interface ProvisionalMethods {
  get_inbox: { params: { summary_only?: boolean }; result: unknown };
  list_workspace_commits: {
    params: { workspace_id: string; limit?: number };
    result: WorkspaceCommits;
  };
  get_pr_status: { params: { workspace_id: string }; result: PrStatus };
  create_pull_request: {
    params: { workspace_id: string; title: string; body: string; base: string; draft: boolean };
    result: CreatedPullRequest;
  };
  get_workspace_churn: { params: { workspace_ids: string[] }; result: WorkspaceChurn[] };
  get_usage_summary: { params: Record<string, never>; result: UsageSummary };
  get_plan_limits: { params: Record<string, never>; result: PlanLimits };
  list_models: { params: Record<string, never>; result: ModelList };
  send_chat_photos: {
    params: SendChatPhotosParams;
    result: { ok: true; duplicate?: boolean };
  };
}
