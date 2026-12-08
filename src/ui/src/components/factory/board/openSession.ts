import { useAppStore } from "../../../stores/useAppStore";

/** Select a run's workspace and, when known, its chat session. */
export function openRunSession(workspaceId: string, sessionId: string | null): void {
  const s = useAppStore.getState();
  s.selectWorkspace(workspaceId);
  if (sessionId) s.selectSession(workspaceId, sessionId);
}
