import { useEffect } from "react";
import { getWorkspaceTurn, onWorkspaceTurnChanged } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { AppState } from "../../../stores/useAppStore";
import type { WorkspaceEditor } from "../../../types/workflowRuns";
import { isBotSession } from "./botRunModel";

/** Mirrors `WORKSPACE_BUSY` in `src/workflow/workspace_turn.rs`. */
export function isWorkspaceBusyError(error: unknown): boolean {
  return String(error).includes("workspace_busy:");
}

type TurnState = Pick<AppState, "sessionsByWorkspace" | "workspaceEditors" | "workflowRuns">;

/**
 * The bot that edits files in the session's workspace, when messages to the
 * session's agent have to wait for it. The backend decides; this only saves a
 * message from being refused, and says why it waits.
 */
export function editorBlocking(state: TurnState, sessionId: string): WorkspaceEditor | null {
  for (const [workspaceId, sessions] of Object.entries(state.sessionsByWorkspace)) {
    if (!sessions.some((s) => s.id === sessionId)) continue;
    const editor = state.workspaceEditors[workspaceId];
    if (!editor || editor.session_id === sessionId) return null;
    if (!isBotSession(state.workflowRuns[workspaceId], sessionId)) return editor;
    // A bot that cannot edit works beside it.
    const own = state.workflowRuns[workspaceId]
      ?.flatMap((run) => run.agents)
      .find((agent) => agent.chat_session_id === sessionId);
    const access = own?.bot_config?.bot?.permission;
    return access === "standard" || access === "full" ? editor : null;
  }
  return null;
}

/** The name of that bot, or null when messages to the agent need not wait. */
export function useEditingBot(sessionId: string | null): string | null {
  return useAppStore((s) => (sessionId === null ? null : (editorBlocking(s, sessionId)?.bot ?? null)));
}

const asked: Record<string, number> = {};

/** Read whose turn it is. False when it could not be read. */
export async function loadWorkspaceTurn(workspaceId: string): Promise<boolean> {
  const mine = (asked[workspaceId] = (asked[workspaceId] ?? 0) + 1);
  try {
    const editor = await getWorkspaceTurn(workspaceId);
    // A later read knows better than this one.
    if (asked[workspaceId] === mine) {
      useAppStore.getState().setWorkspaceEditor(workspaceId, editor ?? null);
    }
    return true;
  } catch (err) {
    console.warn("Could not read whose turn it is:", err);
    return false;
  }
}

/** Keeps `workspaceEditors` current for the whole window. Call it once. */
export function useWorkspaceTurns() {
  const selected = useAppStore((s) => s.selectedWorkspaceId);
  const remote = useAppStore((s) =>
    Boolean(s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.remote_connection_id),
  );
  useEffect(() => {
    const listening = Promise.resolve()
      .then(() => onWorkspaceTurnChanged(({ workspace_id }) => void loadWorkspaceTurn(workspace_id)))
      .catch((err: unknown) => {
        console.warn("Could not listen for turns:", err);
        return () => {};
      });
    return () => void listening.then((stop) => stop());
  }, []);
  // A window that was loaded again missed the event.
  useEffect(() => {
    if (selected && !remote) void loadWorkspaceTurn(selected);
  }, [selected, remote]);
}
