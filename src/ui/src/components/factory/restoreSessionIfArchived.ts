import {
  getChatSession,
  listChatSessions,
  restoreChatSession,
} from "../../services/tauri/chatSessions";
import { useAppStore } from "../../stores/useAppStore";

/**
 * If a Factory link (Overview, Board, Task Drawer, Tracks) opens a chat
 * session that was auto-archived when its review round resolved, restore it
 * transparently so its transcript is one click away.
 *
 * No-op when the session is already known to be active in the workspace's tab
 * list. Safe to fire-and-forget after synchronous workspace/session selection:
 * never throws, and only re-selects the restored session if the user is still
 * viewing its workspace.
 */
export async function restoreSessionIfArchived(
  workspaceId: string,
  sessionId: string,
): Promise<void> {
  const listed = useAppStore.getState().sessionsByWorkspace[workspaceId] ?? [];
  if (listed.some((s) => s.id === sessionId && s.status === "Active")) {
    return;
  }
  try {
    const found = await getChatSession(sessionId);
    if (!found || found.status !== "Archived") return;
    const restored = await restoreChatSession(found.id);
    if (!restored) return;
    const store = useAppStore.getState();
    try {
      const fresh = await listChatSessions(restored.workspace_id, false);
      if (Array.isArray(fresh) && fresh.some((s) => s.id === restored.id)) {
        store.setSessionsForWorkspace(restored.workspace_id, fresh);
      } else {
        upsertSession(restored);
      }
    } catch {
      upsertSession(restored);
    }
    if (useAppStore.getState().selectedWorkspaceId === restored.workspace_id) {
      useAppStore.getState().selectSession(restored.workspace_id, restored.id);
    }
  } catch {
    // Best-effort: workspace was already selected; missing/deleted session or
    // unmocked test IPC leaves the fallback tab intact.
  }
}

function upsertSession(session: Awaited<ReturnType<typeof restoreChatSession>>): void {
  const store = useAppStore.getState();
  const existing = store.sessionsByWorkspace[session.workspace_id] ?? [];
  if (existing.some((s) => s.id === session.id)) {
    store.updateChatSession(session.id, session);
  } else {
    store.addChatSession(session);
  }
}
