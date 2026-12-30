import type { ChatMessage, ChatSession, InitialData, Workspace } from "../types";
import { RpcFailure, toRpcError, type RpcError } from "./errors";
import type { FactoryMethods } from "./factories";
import type { ProvisionalMethods } from "./provisional";
import type { Transport } from "./transport";

// Typed methods over B1's generic `send_rpc` command. Param and result
// types mirror the hosts' handlers (`src-server/src/handler.rs` and the
// desktop's `ipc.rs`); results are the hosts' JSON, so optional fields are
// optional here and a screen must not assume a field a host may omit.

// ---------- Result types not already in ../types.ts ----------

/** `FileStatus`: a unit variant is a string, `Renamed` an object. */
export type FileStatus = "Added" | "Modified" | "Deleted" | { Renamed: { from: string } };

export interface DiffFile {
  path: string;
  status: FileStatus;
  additions?: number | null;
  deletions?: number | null;
}

export interface StagedDiffFiles {
  committed: DiffFile[];
  staged: DiffFile[];
  unstaged: DiffFile[];
  untracked: DiffFile[];
}

export interface DiffFilesResult {
  files: DiffFile[];
  merge_base: string;
  staged_files?: StagedDiffFiles | null;
}

export interface DiffLine {
  line_type: "Context" | "Added" | "Removed";
  content: string;
  old_line_number?: number | null;
  new_line_number?: number | null;
}

export interface DiffHunk {
  old_start: number;
  new_start: number;
  header: string;
  lines: DiffLine[];
}

export interface FileDiff {
  path: string;
  hunks: DiffHunk[];
  is_binary: boolean;
}

export type DiffLayer = "staged" | "unstaged" | "untracked" | "mixed";

/** `PendingAgentControl` in a snapshot. */
export interface PendingAgentControl {
  tool_use_id: string;
  tool_name: string;
  input: unknown;
  /** `"ask_user_question"`, `"exit_plan_mode"`, `"unknown"`, or a newer kind. */
  kind: string;
}

/** `ChatSnapshot` (`get_chat_snapshot`); attachments and turns are left untyped. */
export interface ChatSnapshot {
  session: ChatSession;
  messages: ChatMessage[];
  attachments?: unknown[];
  completed_turns?: unknown[];
  pending_controls?: PendingAgentControl[];
  has_more: boolean;
  total_count: number;
  /** The session's plan mode and model; absent from an older host or when unknown. Read with `hostSettingsOf`. */
  turn_settings?: unknown;
}

export interface SendChatMessageParams {
  chat_session_id: string;
  content: string;
  /** Always sent: the host stores the message under it, so a retry can't duplicate it. */
  message_id: string;
  permission_level?: string;
  model?: string;
  backend_id?: string;
  plan_mode?: boolean;
  effort?: string;
  thinking_enabled?: boolean;
  fast_mode?: boolean;
  mentioned_files?: string[];
}

// ---------- The method table ----------

type NoParams = Record<string, never>;

/** Every method the MVP sends, with its params and result. */
export interface BaseMethods {
  capabilities: { params: NoParams; result: unknown };
  load_initial_data: { params: NoParams; result: InitialData };
  list_chat_sessions: {
    params: { workspace_id: string; include_archived?: boolean };
    result: ChatSession[];
  };
  get_chat_session: { params: { chat_session_id: string }; result: ChatSession };
  create_chat_session: { params: { workspace_id: string }; result: ChatSession };
  load_chat_history: { params: { chat_session_id: string }; result: ChatMessage[] };
  get_chat_snapshot: {
    params: { chat_session_id: string; limit?: number; before_message_id?: string };
    result: ChatSnapshot;
  };
  send_chat_message: { params: SendChatMessageParams; result: unknown };
  stop_agent: { params: { chat_session_id: string }; result: unknown };
  submit_agent_answer: {
    params: {
      chat_session_id: string;
      tool_use_id: string;
      answers: Record<string, string>;
      annotations?: unknown;
      /** The option chosen, when an ACP agent asks a permission as a question. */
      option_id?: string;
    };
    result: unknown;
  };
  submit_plan_approval: {
    params: { chat_session_id: string; tool_use_id: string; approved: boolean; reason?: string };
    result: unknown;
  };
  submit_agent_approval: {
    params: { chat_session_id: string; tool_use_id: string; approved: boolean; reason?: string; option_id?: string };
    result: unknown;
  };
  load_diff_files: { params: { workspace_id: string }; result: DiffFilesResult };
  load_file_diff: {
    params: { worktree_path: string; file_path: string; merge_base: string; diff_layer?: DiffLayer };
    result: FileDiff;
  };
  load_commit_file_diff: {
    params: { worktree_path: string; commit_hash: string; file_path: string };
    result: FileDiff;
  };
  restore_workspace: { params: { workspace_id: string }; result: unknown };
  /** `repo_id` is the one spelling both hosts accept. */
  create_workspace: {
    params: { repo_id: string; name: string; preserve_name?: boolean };
    result: CreatedWorkspace;
  };
  archive_workspace: { params: { workspace_id: string; delete_branch?: boolean }; result: unknown };
}

/** `create_workspace`'s reply (both hosts). */
export interface CreatedWorkspace {
  workspace: Workspace;
  /** The chat session the workspace starts with: where the first message goes. */
  default_session_id: string | null;
  setup_result?: unknown;
}

export type RpcMethods = BaseMethods & ProvisionalMethods & FactoryMethods;
export type MethodName = keyof RpcMethods;
export type ParamsOf<M extends MethodName> = RpcMethods[M]["params"];
export type ResultOf<M extends MethodName> = RpcMethods[M]["result"];

export interface RpcClient {
  readonly connectionId: string;
  /** Send `method`. Rejects with `RpcFailure` (see `RpcError`). */
  call<M extends MethodName>(method: M, params: ParamsOf<M>): Promise<ResultOf<M>>;
}

export function createRpcClient(
  transport: Transport,
  connectionId: string,
  onError?: (method: string, error: RpcError) => void,
): RpcClient {
  return {
    connectionId,
    async call<M extends MethodName>(method: M, params: ParamsOf<M>): Promise<ResultOf<M>> {
      try {
        // The result is the host's JSON; its type is the method table's word for it.
        return (await transport.invoke("send_rpc", {
          connectionId,
          method,
          params,
        })) as ResultOf<M>;
      } catch (raw) {
        const error = toRpcError(raw);
        onError?.(method, error);
        throw new RpcFailure(error);
      }
    },
  };
}

/** A fresh id for `send_chat_message`'s `message_id`. */
export function newMessageId(): string {
  // `randomUUID` exists only in secure contexts; a dev build served over a
  // LAN address is not one.
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}
