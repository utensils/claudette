import { selectActiveSessionId, useAppStore } from "../stores/useAppStore";
import { subagentSessionKey } from "../types/subagent";

/** True when the selected chat has live child processes or any child runs,
 * so the Tasks panel is not empty even without a checklist. */
export function useHasChildWork(): boolean {
  return useAppStore((s) => {
    const sessionId = selectActiveSessionId(s);
    if (!sessionId) return false;
    const connectionId =
      s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId)?.remote_connection_id ?? null;
    const key = subagentSessionKey(connectionId, sessionId);
    return (s.childProcesses[key]?.snapshot.processes.length ?? 0) > 0 || (s.childRuns[key]?.length ?? 0) > 0;
  });
}
