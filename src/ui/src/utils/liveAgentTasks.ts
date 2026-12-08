import type { AppState, ToolActivity } from "../stores/useAppStore";
import { findToolActivity } from "../stores/findToolActivity";
import { isTerminalBackgroundTaskStatus } from "../types/backgroundTaskStatus";
import { parseToolInput } from "./toolInput";

/** Whether an activity launched agent work that outlives its turn: an
 *  Agent call with `run_in_background`, or a Workflow (which always runs in
 *  the background). Foreground agents are left out: they end with their
 *  turn, and their final status may never arrive as a notification.
 *  Background Bash is left out too: a dev server can run for hours without
 *  anything being "busy". */
function isBackgroundAgentWork(activity: ToolActivity): boolean {
  if (activity.toolName === "Workflow") return true;
  if (activity.toolName !== "Agent" && activity.toolName !== "Task") return false;
  return parseToolInput(activity.inputJson)?.run_in_background === true;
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
  const activity = findToolActivity(state, sessionId, toolUseId);
  if (!activity || !isBackgroundAgentWork(activity)) return;
  const live = subtype !== "task_notification" && !isTerminalBackgroundTaskStatus(status);
  state.setAgentTaskLive(sessionId, toolUseId, live);
}

/** Whether a chat session has background agents still working. */
export function sessionHasLiveAgents(state: AppState, sessionId: string): boolean {
  return (state.liveAgentTasks[sessionId]?.length ?? 0) > 0;
}

/** Whether any open session among `sessions` has background agents working. */
export function sessionsHaveLiveAgents(
  liveAgentTasks: Readonly<Record<string, readonly string[]>> | undefined,
  sessions: readonly { id?: string; status?: string }[] | undefined,
): boolean {
  if (!liveAgentTasks) return false;
  return (sessions ?? []).some(
    (session) =>
      session.id !== undefined &&
      session.status === "Active" &&
      (liveAgentTasks[session.id]?.length ?? 0) > 0,
  );
}

/** Whether any open session of a workspace has background agents working. */
export function workspaceHasLiveAgents(state: AppState, workspaceId: string): boolean {
  return sessionsHaveLiveAgents(state.liveAgentTasks, state.sessionsByWorkspace[workspaceId]);
}
