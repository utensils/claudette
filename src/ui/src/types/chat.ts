export type ChatRole = "User" | "Assistant" | "System";

export interface ChatMessage {
  id: string;
  workspace_id: string;
  chat_session_id: string;
  role: ChatRole;
  content: string;
  cost_usd: number | null;
  duration_ms: number | null;
  created_at: string;
  thinking: string | null;
  input_tokens: number | null;
  output_tokens: number | null;
  cache_read_tokens: number | null;
  cache_creation_tokens: number | null;
  /** Id of the scheduled task that injected this message (the scheduler fired
   *  it rather than the user typing it). `null`/absent for ordinary prompts;
   *  drives the "Scheduled" badge on the triggering user message. */
  scheduled_task_id?: string | null;
  /** Who sent it, when not the user at the machine that holds the chat
   *  (a paired device or a relay account). Absent for that user, and for
   *  every message from before attribution. */
  author?: MessageAuthor | null;
}

/** Who sent a message from another device (Rust `claudette::model::Author`). */
export type MessageAuthor =
  | { kind: "paired_device"; device_name: string }
  | {
      kind: "relay";
      account_id: string;
      /** The verified identity: the account's pinned device-log fingerprint. */
      account_fingerprint: string;
      device_id: string;
      /** From the account's verified device log. */
      device_name: string;
      /** What the relay calls the account. Unverified: never show it alone. */
      display_name?: string | null;
      own_account?: boolean;
    }
  /** An author kind this version does not know (Rust `Author::Other`). A
   *  newer host may also send kinds not listed here at all. */
  | { kind: "other" };

export type SessionStatus = "Active" | "Archived";
export type SessionAttentionKind = "Ask" | "Plan";
export type SessionAgentStatus = "Idle" | "Running" | "IdleWithBackground" | "Stopped";

/** A chat session (tab) within a workspace. Matches the Rust `ChatSession` struct. */
export interface ChatSession {
  id: string;
  workspace_id: string;
  session_id: string | null;
  name: string;
  name_edited: boolean;
  turn_count: number;
  sort_order: number;
  status: SessionStatus;
  created_at: string;
  archived_at: string | null;
  cli_invocation: string | null;
  agent_status: SessionAgentStatus;
  needs_attention: boolean;
  attention_kind: SessionAttentionKind | null;
}

/** A persisted attachment returned from the backend (base64-encoded). */
export interface ChatAttachment {
  id: string;
  message_id: string;
  filename: string;
  media_type: string;
  data_base64: string;
  text_content: string | null;
  width: number | null;
  height: number | null;
  size_bytes: number;
  /** Whether the user composed this attachment or the agent delivered it via
   *  `mcp__claudette__send_to_user`. Defaults to `"user"` for legacy rows. */
  origin?: "user" | "agent";
  /** For `origin === "agent"`: the MCP tool_use_id this delivery belongs to,
   *  if known. v1 leaves this null; reserved for future per-tool-call grouping. */
  tool_use_id?: string | null;
}

/** Payload of the `agent-attachment-created` Tauri event. The Rust bridge
 *  emits this whenever the agent calls `mcp__claudette__send_to_user`.
 *
 *  Both ids are needed: `workspace_id` lets the listener decide whether the
 *  event is for the active workspace at all, and `chat_session_id` is the
 *  key the chat-attachment store actually uses (a single workspace can host
 *  multiple chat sessions). Keying off `workspace_id` was a latent bug —
 *  rows landed in the wrong slice and never rendered. */
export interface AgentAttachmentEvent {
  workspace_id: string;
  chat_session_id: string;
  message_id: string;
  attachment: ChatAttachment & { caption?: string | null };
}

/** A finished-work conclusion the agent presented via the
 *  `mcp__claudette__present_conclusion` MCP tool. Persisted in the
 *  `agent_conclusions` table and rendered inline as a conclusion card.
 *
 *  Snake_case to match the rest of the chat domain (`ChatMessage`,
 *  `ChatAttachment`). `message_id` is the user message that triggered the turn
 *  (the FK anchor); like agent attachments it's re-routed to that turn's
 *  assistant message at render time. */
export interface AgentConclusion {
  id: string;
  chat_session_id: string;
  workspace_id: string;
  message_id: string | null;
  title: string | null;
  summary: string;
  artifacts: string[];
  created_at: string;
}

/** Payload of the `agent-conclusion-created` Tauri event — emitted whenever the
 *  agent calls `mcp__claudette__present_conclusion`. The payload IS the
 *  `AgentConclusion` itself (the Rust bridge emits the serialized row). */
export type AgentConclusionEvent = AgentConclusion;

/** Payload shape for sending attachment data to the backend. */
export interface AttachmentInput {
  filename: string;
  media_type: string;
  data_base64: string;
  text_content?: string;
}

/** Paginated history response from `load_chat_history_page`. */
export interface ChatHistoryPage {
  messages: ChatMessage[];
  attachments: ChatAttachment[];
  has_more: boolean;
  total_count: number;
}

/** Pagination state tracked per chat session in the store. */
export interface ChatPaginationState {
  /** Whether there are older messages not yet loaded. */
  hasMore: boolean;
  /** True while a "load older" request is in flight. */
  isLoadingMore: boolean;
  /** Total message count in the DB (used to compute `globalOffset`). */
  totalCount: number;
  /** The `id` of the oldest loaded message — cursor for the next page request. */
  oldestMessageId: string | null;
}

/** A staged attachment in the frontend before the message is sent. */
export interface PendingAttachment {
  id: string;
  filename: string;
  media_type: string;
  data_base64: string;
  preview_url: string; // blob: URL for thumbnail display
  size_bytes: number;
  text_content: string | null;
}

/** Slice-stored shape: same as `PendingAttachment` minus `preview_url`,
 * which is a transient blob URL regenerated on each component mount.
 * Storing the blob URL would survive a remount but the underlying Blob
 * is GC'd once the component drops its reference, leaving a dead URL —
 * regenerating from `data_base64` is the only safe pattern. The slice
 * is the source of truth so attachments survive when ChatPanel is
 * unmounted (e.g. when the user opens a file or diff and chat is
 * conditionally rendered out from `AppLayout`). */
export interface StoredAttachment {
  id: string;
  filename: string;
  media_type: string;
  data_base64: string;
  size_bytes: number;
  text_content: string | null;
}
