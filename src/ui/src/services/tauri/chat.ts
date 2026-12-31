import { invoke } from "@tauri-apps/api/core";
import type {
  AgentConclusion,
  AttachmentInput,
  ChatAttachment,
  ChatHistoryPage,
  ChatMessage,
} from "../../types";
import type { ConversationCheckpoint } from "../../types/checkpoint";
import { viaSession } from "./remoteRouting";

export function loadChatHistory(sessionId: string): Promise<ChatMessage[]> {
  return viaSession(sessionId, "load_chat_history", {}, () =>
    invoke("load_chat_history", { sessionId }),
  );
}

export function loadChatHistoryPage(
  sessionId: string,
  limit: number,
  beforeMessageId?: string,
): Promise<ChatHistoryPage> {
  return invoke("load_chat_history_page", {
    sessionId,
    limit,
    beforeMessageId: beforeMessageId ?? null,
  });
}

export function sendChatMessage(
  sessionId: string,
  content: string,
  mentionedFiles?: string[],
  permissionLevel?: string,
  model?: string,
  fastMode?: boolean,
  thinkingEnabled?: boolean,
  planMode?: boolean,
  effort?: string,
  chromeEnabled?: boolean,
  disable1mContext?: boolean,
  backendId?: string,
  attachments?: AttachmentInput[],
  messageId?: string,
  /** The app sends this by itself: it is not saved as the owner's words. */
  appSent?: boolean,
): Promise<void> {
  return invoke("send_chat_message", {
    sessionId,
    messageId: messageId ?? null,
    content,
    mentionedFiles: mentionedFiles ?? null,
    permissionLevel: permissionLevel ?? null,
    model: model ?? null,
    fastMode: fastMode ?? null,
    thinkingEnabled: thinkingEnabled ?? null,
    planMode: planMode ?? null,
    effort: effort ?? null,
    chromeEnabled: chromeEnabled ?? null,
    disable1mContext: disable1mContext ?? null,
    backendId: backendId ?? null,
    attachments: attachments ?? null,
    appSent: appSent ?? null,
  });
}

export function steerQueuedChatMessage(
  sessionId: string,
  content: string,
  mentionedFiles?: string[],
  attachments?: AttachmentInput[],
  messageId?: string,
  appSent?: boolean,
): Promise<ConversationCheckpoint | null> {
  return viaSession(
    sessionId,
    "steer_queued_chat_message",
    {
      message_id: messageId ?? null,
      content,
      mentioned_files: mentionedFiles ?? null,
      attachments: attachments ?? null,
    },
    () =>
      invoke("steer_queued_chat_message", {
        sessionId,
        messageId: messageId ?? null,
        content,
        mentionedFiles: mentionedFiles ?? null,
        attachments: attachments ?? null,
        appSent: appSent ?? null,
      }),
  );
}

export function loadAttachmentsForSession(
  sessionId: string,
): Promise<ChatAttachment[]> {
  return invoke("load_attachments_for_session", { sessionId });
}

export function loadAttachmentData(
  attachmentId: string,
): Promise<string> {
  return invoke("load_attachment_data", { attachmentId });
}

/** Load every conclusion the agent presented in a session (oldest first),
 *  persisted via the `present_conclusion` MCP tool. */
export function loadAgentConclusionsForSession(
  sessionId: string,
): Promise<AgentConclusion[]> {
  return invoke("load_agent_conclusions_for_session", { sessionId });
}

export function readFileAsBase64(path: string): Promise<ChatAttachment> {
  return invoke("read_file_as_base64", { path });
}

export function stopAgent(sessionId: string): Promise<void> {
  return viaSession(sessionId, "stop_agent", {}, () =>
    invoke("stop_agent", { sessionId }),
  );
}

export function resetAgentSession(sessionId: string): Promise<void> {
  return viaSession(sessionId, "reset_agent_session", {}, () =>
    invoke("reset_agent_session", { sessionId }),
  );
}

/**
 * Queue a cross-harness migration so the next user turn carries the
 * prior conversation as a synthetic prelude. Used when the model the
 * user just picked routes through a different runtime harness than
 * the current session's (e.g. Anthropic Claude Code -> Codex
 * app-server, or Codex -> Pi SDK).
 *
 * The persisted chat_messages rows are untouched — the UI keeps
 * showing every prior turn. Internally the Rust side:
 *   1. Builds a prelude from chat_messages
 *   2. Mints a fresh session_id + zero turn_count
 *   3. Stashes the prelude on the in-memory AgentSessionState
 *
 * On the next `send_chat_message`, the prelude is prepended to the
 * user's content *before* the spawn so the new harness sees the full
 * prior context as the leading text of its turn 1. The user sees
 * their own message in chat, unchanged.
 *
 * Falling back to `resetAgentSession` is the right choice when this
 * call fails: the migration would have started a fresh conversation
 * anyway, just without the prior context surfaced to the new
 * harness.
 */
export function prepareCrossHarnessMigration(sessionId: string): Promise<void> {
  // A standalone server can't stage a prelude and rejects the method; the
  // caller then falls back to `resetAgentSession`.
  return viaSession(sessionId, "prepare_cross_harness_migration", {}, () =>
    invoke("prepare_cross_harness_migration", { sessionId }),
  );
}

export function clearAttention(sessionId: string): Promise<void> {
  return viaSession(sessionId, "clear_attention", {}, () =>
    invoke("clear_attention", { sessionId }),
  );
}

/**
 * Send the user's answers for a pending AskUserQuestion tool_use, keyed by
 * question text. The Rust side layers them onto the tool's original input as
 * `updatedInput.answers` and writes a `control_response` to the CLI.
 */
export function submitAgentAnswer(
  sessionId: string,
  toolUseId: string,
  answers: Record<string, string>,
  connectionId?: string | null,
  optionId?: string,
): Promise<void> {
  return viaSession(
    sessionId,
    "submit_agent_answer",
    { tool_use_id: toolUseId, answers, annotations: null, ...(optionId ? { option_id: optionId } : {}) },
    () =>
      invoke("submit_agent_answer", {
        sessionId,
        toolUseId,
        answers,
        annotations: null,
        ...(optionId ? { optionId } : {}),
      }),
    connectionId,
  );
}

/**
 * Approve or reject a pending ExitPlanMode tool_use. On approve the CLI
 * runs the tool's `call()` and emits the normal "Plan approved" tool_result.
 */
export function submitPlanApproval(
  sessionId: string,
  toolUseId: string,
  approved: boolean,
  reason?: string,
): Promise<void> {
  return viaSession(
    sessionId,
    "submit_plan_approval",
    { tool_use_id: toolUseId, approved, reason: reason ?? null },
    () =>
      invoke("submit_plan_approval", {
        sessionId,
        toolUseId,
        approved,
        reason: reason ?? null,
      }),
  );
}

/**
 * Approve or reject a pending generic agent approval. The Rust side uses the
 * same approval resolver as plan approval so Codex app-server approvals and
 * Claude ExitPlanMode keep identical validation and response behavior.
 */
export function submitAgentApproval(
  sessionId: string,
  toolUseId: string,
  approved: boolean,
  reason?: string,
  connectionId?: string | null,
  optionId?: string,
): Promise<void> {
  return viaSession(
    sessionId,
    "submit_agent_approval",
    {
      tool_use_id: toolUseId,
      approved,
      reason: reason ?? null,
      ...(optionId ? { option_id: optionId } : {}),
    },
    () =>
      invoke("submit_agent_approval", {
        sessionId,
        toolUseId,
        approved,
        reason: reason ?? null,
        ...(optionId ? { optionId } : {}),
      }),
    connectionId,
  );
}
