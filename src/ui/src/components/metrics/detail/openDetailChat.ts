import { getChatSession, restoreChatSession } from "../../../services/tauri/chatSessions";
import { useAppStore } from "../../../stores/useAppStore";
import type { ChatSession } from "../../../types";

/**
 * Open the conversation a detail row points at. The metric detail query can
 * resolve a row to an archived chat (when the session has no active chat),
 * and the chat surface only lists active chats: selecting an archived id
 * leaves the user on another chat or the empty-tabs view. So an archived
 * chat is restored first, through the same `restore_chat_session` flow as
 * the empty-tabs "Resume", and the store holds the active row before the
 * workspace and chat are selected.
 *
 * Shared by every dashboard detail modal. Resolves `false` when the chat
 * can't be found or restored; the workspace is then selected on its own.
 */
export async function openDetailChat(workspaceId: string, chatSessionId: string): Promise<boolean> {
  let session: ChatSession;
  try {
    const found = await getChatSession(chatSessionId);
    session = found.status === "Archived" ? await restoreChatSession(found.id) : found;
  } catch (err) {
    console.error("[metric detail] couldn't open chat", chatSessionId, err);
    useAppStore.getState().selectWorkspace(workspaceId);
    return false;
  }

  const store = useAppStore.getState();
  const listed = (store.sessionsByWorkspace[session.workspace_id] ?? []).some((s) => s.id === session.id);
  // Already listed (as archived, or stale): take the restored row. Not yet
  // listed: add it, so the chat surface has it whether or not the
  // workspace's own list has loaded; the next load lists it as active.
  if (listed) store.updateChatSession(session.id, session);
  else store.addChatSession(session);
  store.selectWorkspace(session.workspace_id);
  useAppStore.getState().selectSession(session.workspace_id, session.id);
  return true;
}
