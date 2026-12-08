import { useMemo } from "react";
import { useAppStore, type AppState } from "../stores/useAppStore";
import { subagentSessionKey } from "../types/subagent";

const SEPARATOR = "\u0000";

function hostRuns(state: AppState, explicitSessionId?: string) {
  if (explicitSessionId) {
    for (const [workspaceId, sessions] of Object.entries(state.sessionsByWorkspace)) {
      if (sessions?.some((s) => s.id === explicitSessionId)) {
        const ws = state.workspaces.find((w) => w.id === workspaceId);
        return state.subagentRuns[
          subagentSessionKey(ws?.remote_connection_id ?? null, explicitSessionId)
        ];
      }
    }
    const localKey = subagentSessionKey(null, explicitSessionId);
    if (localKey in state.subagentRuns) return state.subagentRuns[localKey];
  }
  const workspace = state.workspaces.find((ws) => ws.id === state.selectedWorkspaceId);
  const sessionId = explicitSessionId ?? (workspace ? state.selectedSessionIdByWorkspaceId[workspace.id] : undefined);
  if (!sessionId) return undefined;
  return state.subagentRuns[subagentSessionKey(workspace?.remote_connection_id ?? null, sessionId)];
}

/**
 * The host's last word on each Agent call's run (`subagent_runs.status`),
 * in the order given; null where the host has no run for it. After an app
 * restart the host marks runs whose process died `disconnected`, while the
 * activity saved with the turn still says `running`.
 */
export function useHostAgentStatuses(
  toolUseIds: readonly string[],
  sessionId?: string,
): (string | null)[] {
  const count = toolUseIds.length;
  const joined = useAppStore((s) => {
    if (count === 0) return "";
    const runs = hostRuns(s, sessionId);
    return toolUseIds
      .map((id) => runs?.find((run) => run.tool_use_id === id)?.status ?? "")
      .join(SEPARATOR);
  });
  // A stable array while the statuses are unchanged, for memo deps.
  return useMemo(
    () => (count === 0 ? [] : joined.split(SEPARATOR).map((status) => status || null)),
    [count, joined],
  );
}
