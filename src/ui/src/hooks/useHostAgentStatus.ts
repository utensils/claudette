import { useMemo } from "react";
import { useAppStore, type AppState } from "../stores/useAppStore";
import { subagentSessionKey } from "../types/subagent";

const SEPARATOR = "\u0000";

function hostRuns(state: AppState) {
  const workspace = state.workspaces.find((ws) => ws.id === state.selectedWorkspaceId);
  const sessionId = workspace ? state.selectedSessionIdByWorkspaceId[workspace.id] : undefined;
  if (!workspace || !sessionId) return undefined;
  return state.subagentRuns[subagentSessionKey(workspace.remote_connection_id ?? null, sessionId)];
}

/**
 * The host's last word on each Agent call's run (`subagent_runs.status`),
 * in the order given; null where the host has no run for it. After an app
 * restart the host marks runs whose process died `disconnected`, while the
 * activity saved with the turn still says `running`.
 */
export function useHostAgentStatuses(toolUseIds: readonly string[]): (string | null)[] {
  const joined = useAppStore((s) => {
    const runs = hostRuns(s);
    return toolUseIds
      .map((id) => runs?.find((run) => run.tool_use_id === id)?.status ?? "")
      .join(SEPARATOR);
  });
  // A stable array while the statuses are unchanged, for memo deps.
  return useMemo(() => joined.split(SEPARATOR).map((status) => status || null), [joined]);
}
