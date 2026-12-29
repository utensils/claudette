import { invoke } from "@tauri-apps/api/core";
import type { ChatSession } from "../../types";
import {
  remoteConnectionForWorkspace,
  viaSession,
  viaWorkspace,
} from "./remoteRouting";

export function listChatSessions(
  workspaceId: string,
  includeArchived: boolean = false,
): Promise<ChatSession[]> {
  return viaWorkspace(
    workspaceId,
    "list_chat_sessions",
    { include_archived: includeArchived },
    () => invoke("list_chat_sessions", { workspaceId, includeArchived }),
  );
}

export function getChatSession(sessionId: string): Promise<ChatSession> {
  return viaSession(sessionId, "get_chat_session", {}, () =>
    invoke("get_chat_session", { sessionId }),
  );
}

export function createChatSession(workspaceId: string): Promise<ChatSession> {
  return viaWorkspace(workspaceId, "create_chat_session", {}, () =>
    invoke("create_chat_session", { workspaceId }),
  );
}

export function renameChatSession(
  sessionId: string,
  name: string,
): Promise<void> {
  return viaSession(sessionId, "rename_chat_session", { name }, () =>
    invoke("rename_chat_session", { sessionId, name }),
  );
}

export function setSessionCliInvocation(
  chatSessionId: string,
  invocation: string,
): Promise<void> {
  return invoke("set_session_cli_invocation", {
    chatSessionId,
    invocation,
  });
}

/**
 * Reassign chat-session sort_order to match the supplied id sequence.
 * Used by the unified workspace-tab drag-reorder; only sessions persist —
 * file/diff tabs reorder in volatile frontend state.
 */
export function reorderChatSessions(
  workspaceId: string,
  sessionIds: string[],
): Promise<void> {
  // Tab order is only persisted for local sessions; a remote workspace's
  // reorder stays in this window's store.
  if (remoteConnectionForWorkspace(workspaceId)) return Promise.resolve();
  return invoke("reorder_chat_sessions", { workspaceId, sessionIds });
}

/**
 * Restore a previously archived chat session — flips status back to active
 * and clears `archived_at` so the session reappears in the workspace's
 * tab list. The frontend should add the returned row back to the store.
 */
export function restoreChatSession(
  sessionId: string,
): Promise<ChatSession> {
  return invoke("restore_chat_session", { sessionId });
}

/**
 * Archive a chat session. By default, when this was the workspace's last
 * active session, the backend auto-creates a fresh "New chat" replacement
 * and returns it (so the frontend can select the new tab). Pass
 * `autoReplace: false` to opt out — the workspace becomes session-less and
 * the frontend can render its empty-tabs view. Returns the auto-created
 * session in the auto-replace path; `null` otherwise.
 */
export function archiveChatSession(
  sessionId: string,
  autoReplace: boolean = true,
): Promise<ChatSession | null> {
  return viaSession(
    sessionId,
    "archive_chat_session",
    { autoReplace },
    () => invoke("archive_chat_session", { sessionId, autoReplace }),
  );
}

/**
 * Tell the Rust backend which chat session tab is currently focused so
 * background cleanup (such as auto-archiving resolved factory review tabs)
 * never closes the tab the user is actively viewing.
 */
export function setSelectedChatSession(
  sessionId: string | null,
): Promise<void> {
  return invoke("set_selected_chat_session", { sessionId });
}
