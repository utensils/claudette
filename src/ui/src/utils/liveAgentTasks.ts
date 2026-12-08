import type { AppState, ToolActivity } from "../stores/useAppStore";
import { findToolActivity } from "../stores/findToolActivity";
import { isTerminalBackgroundTaskStatus } from "../types/backgroundTaskStatus";
import type { SubagentRun } from "../types/subagent";
import { isLiveSubagentStatus } from "../hooks/mergeSubagentTaskRuns";
import { isBackgroundAgentLaunch } from "../components/chat/agentActivityDisplay";
import { hostEndedRun } from "../stores/slices/liveAgentTasksSlice";

/** Tools whose task is agent work. Background Bash is left out on purpose:
 *  a dev server can run for hours without anything being "busy". */
const AGENT_TASK_TOOLS = new Set(["Agent", "Task", "Workflow"]);

/** Whether an activity's agent work outlives its turn: a background Agent
 *  launch, or a Workflow (which always runs in the background). */
function outlivesTurn(activity: ToolActivity): boolean {
  return activity.toolName === "Workflow" || isBackgroundAgentLaunch(activity);
}

/**
 * Record a `task_started` / `task_progress` / `task_notification` event for
 * the live set. A notification always ends the task; so does any final
 * status.
 */
export function noteAgentTaskEvent(
  state: AppState,
  sessionId: string,
  toolUseId: string,
  subtype: string,
  status: string | null | undefined,
): void {
  // Every agent counts from its start: whether the CLI put it in the
  // background is only known once the launch result arrives, and a
  // foreground one overlaps a running turn anyway. The turn's end prunes
  // those (`pruneForegroundAgentTasks`).
  const activity = findToolActivity(state, sessionId, toolUseId);
  if (!activity || !AGENT_TASK_TOOLS.has(activity.toolName)) return;
  const live =
    subtype !== "task_notification" &&
    !isTerminalBackgroundTaskStatus(status) &&
    // A progress tick can trail a stop the host already recorded.
    !hostEndedTask(state, sessionId, toolUseId);
  state.setAgentTaskLive(sessionId, toolUseId, live);
}

function hostEndedTask(state: AppState, sessionId: string, toolUseId: string): boolean {
  return Object.values(state.subagentRuns).some((runs) =>
    runs.some(
      (run) => run.session_id === sessionId && run.tool_use_id === toolUseId && hostEndedRun(run.status),
    ),
  );
}

/** At the end of the parent's turn, drop the agents that ran in the
 *  foreground: they finished with the turn, and their final status may
 *  never arrive as a notification. */
export function pruneForegroundAgentTasks(state: AppState, sessionId: string): void {
  for (const toolUseId of state.liveAgentTasks[sessionId] ?? []) {
    const activity = findToolActivity(state, sessionId, toolUseId);
    if (!activity || !outlivesTurn(activity)) state.setAgentTaskLive(sessionId, toolUseId, false);
  }
}

/** Whether a chat session has live non-Claude native workers (Codex, ACP)
 *  recorded in `subagentRuns`. Claude workers use `liveAgentTasks` so
 *  foreground calls are pruned at turn end; Codex/ACP workers never emit
 *  Claude `task_*` events and live exclusively in `subagentRuns`. */
function sessionHasLiveNativeRuns(
  subagentRuns: Readonly<Record<string, readonly SubagentRun[]>> | undefined,
  sessionId: string,
): boolean {
  if (!subagentRuns) return false;
  for (const runs of Object.values(subagentRuns)) {
    for (const run of runs) {
      if (
        run.session_id === sessionId &&
        run.harness !== "claude" &&
        isLiveSubagentStatus(run.status)
      ) {
        return true;
      }
    }
  }
  return false;
}

/** Whether a chat session has background agents (Claude tasks or native
 *  Codex/ACP workers) still working. */
export function sessionHasLiveAgents(state: AppState, sessionId: string): boolean {
  return (
    (state.liveAgentTasks[sessionId]?.length ?? 0) > 0 ||
    sessionHasLiveNativeRuns(state.subagentRuns, sessionId)
  );
}

/** Whether any open session among `sessions` has background agents working. */
export function sessionsHaveLiveAgents(
  liveAgentTasks: Readonly<Record<string, readonly string[]>> | undefined,
  sessions: readonly { id?: string; status?: string }[] | undefined,
  subagentRuns?: Readonly<Record<string, readonly SubagentRun[]>>,
): boolean {
  if (!liveAgentTasks && !subagentRuns) return false;
  return (sessions ?? []).some(
    (session) =>
      session.id !== undefined &&
      session.status === "Active" &&
      ((liveAgentTasks?.[session.id]?.length ?? 0) > 0 ||
        sessionHasLiveNativeRuns(subagentRuns, session.id)),
  );
}

/** Whether any open session of a workspace has background agents working. */
export function workspaceHasLiveAgents(state: AppState, workspaceId: string): boolean {
  return sessionsHaveLiveAgents(
    state.liveAgentTasks,
    state.sessionsByWorkspace[workspaceId],
    state.subagentRuns,
  );
}
