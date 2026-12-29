import { useAppStore } from "../../../stores/useAppStore";
import { restoreSessionIfArchived } from "../restoreSessionIfArchived";

/** Select a run's workspace and, when known, its chat session (restoring it if archived). */
export function openRunSession(workspaceId: string, sessionId: string | null): void {
  const s = useAppStore.getState();
  s.selectWorkspace(workspaceId);
  if (sessionId) {
    s.selectSession(workspaceId, sessionId);
    void restoreSessionIfArchived(workspaceId, sessionId);
  }
}
