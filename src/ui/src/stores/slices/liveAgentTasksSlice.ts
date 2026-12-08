import type { StateCreator } from "zustand";
import type { AppState } from "../useAppStore";
import { isTerminalBackgroundTaskStatus } from "../../types/backgroundTaskStatus";
import type { SubagentRun } from "../../types/subagent";

/** Whether the host has ended a run: a final status, or `disconnected`
 *  after its process died. Anything else (running, queued, unknown, none)
 *  leaves the task as the stream last reported it. */
export function hostEndedRun(status: string | null | undefined): boolean {
  return status?.toLowerCase() === "disconnected" || isTerminalBackgroundTaskStatus(status);
}

/** End the live tasks of runs the host has ended. The CLI reports nothing
 *  for some endings (Stop all, a lost process), so the host is the only
 *  witness. */
export function withHostEndedRuns(
  tasks: LiveAgentTasksSlice["liveAgentTasks"],
  runs: readonly SubagentRun[],
): LiveAgentTasksSlice["liveAgentTasks"] {
  let next = tasks;
  for (const run of runs) {
    if (run.tool_use_id && hostEndedRun(run.status)) {
      next = withAgentTaskLive(next, run.session_id, run.tool_use_id, false);
    }
  }
  return next;
}

export interface LiveAgentTasksSlice {
  /** Agent and Workflow tasks that reported a start and no end while this
   *  app has been running, by the launching `tool_use_id`, keyed by chat
   *  session id. Never persisted: a restart ends the CLI process and every
   *  task in it, so a saved "running" can never leave a workspace busy. */
  liveAgentTasks: Record<string, readonly string[]>;
  setAgentTaskLive: (sessionId: string, toolUseId: string, live: boolean) => void;
  clearLiveAgentTasks: (sessionId: string) => void;
}

export function withAgentTaskLive(
  tasks: LiveAgentTasksSlice["liveAgentTasks"],
  sessionId: string,
  toolUseId: string,
  live: boolean,
): LiveAgentTasksSlice["liveAgentTasks"] {
  const current = tasks[sessionId] ?? [];
  if (current.includes(toolUseId) === live) return tasks;
  const next = live ? [...current, toolUseId] : current.filter((id) => id !== toolUseId);
  if (next.length > 0) return { ...tasks, [sessionId]: next };
  const rest = { ...tasks };
  delete rest[sessionId];
  return rest;
}

export const createLiveAgentTasksSlice: StateCreator<AppState, [], [], LiveAgentTasksSlice> = (set) => ({
  liveAgentTasks: {},
  setAgentTaskLive: (sessionId, toolUseId, live) => set((state) => {
    const next = withAgentTaskLive(state.liveAgentTasks, sessionId, toolUseId, live);
    return next === state.liveAgentTasks ? state : { liveAgentTasks: next };
  }),
  clearLiveAgentTasks: (sessionId) => set((state) => {
    if (!(sessionId in state.liveAgentTasks)) return state;
    const rest = { ...state.liveAgentTasks };
    delete rest[sessionId];
    return { liveAgentTasks: rest };
  }),
});
