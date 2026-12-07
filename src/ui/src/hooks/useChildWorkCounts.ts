import { selectActiveSessionId, useAppStore, type AppState } from "../stores/useAppStore";
import { subagentSessionKey } from "../types/subagent";

function activeChildKey(s: AppState): string | null {
  const sessionId = selectActiveSessionId(s);
  if (!sessionId) return null;
  const connectionId =
    s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId)?.remote_connection_id ?? null;
  return subagentSessionKey(connectionId, sessionId);
}

/** How many child runs and live child processes the selected chat has, so
 * the Agents tab is not empty even without a checklist. */
export function useChildWorkCounts(): { childRuns: number; childProcesses: number } {
  const childRuns = useAppStore((s) => {
    const key = activeChildKey(s);
    return key ? (s.childRuns[key]?.length ?? 0) : 0;
  });
  const childProcesses = useAppStore((s) => {
    const key = activeChildKey(s);
    return key ? (s.childProcesses[key]?.snapshot.processes.length ?? 0) : 0;
  });
  return { childRuns, childProcesses };
}
