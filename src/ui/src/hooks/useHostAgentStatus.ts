import { useShallow } from "zustand/react/shallow";
import { useAppStore, type AppState, type ToolActivity } from "../stores/useAppStore";
import { subagentSessionKey, type SubagentRun } from "../types/subagent";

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

/** Keep the matching rows stable when an unrelated worker changes. Resumes
 * need the new attempt's status, result and timestamp together. */
export function useHostAgentRuns(
  activities: readonly Pick<ToolActivity, "toolUseId" | "agentTaskId">[],
  sessionId?: string,
): (SubagentRun | undefined)[] {
  return useAppStore(useShallow((s) => {
    const runs = hostRuns(s, sessionId);
    return activities.map(({ toolUseId, agentTaskId }) =>
      runs?.find((run) => run.tool_use_id === toolUseId) ??
      // A resume after restart can have only a native Claude task ID.
      (agentTaskId ? runs?.find((run) =>
        run.harness === "claude" && run.resume_tool_use_id && !run.tool_use_id && run.run_id === agentTaskId,
      ) : undefined),
    );
  }));
}
