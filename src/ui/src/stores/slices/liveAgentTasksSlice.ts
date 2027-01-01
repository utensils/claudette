import type { StateCreator } from "zustand";
import type { AppState } from "../useAppStore";
import { isTerminalBackgroundTaskStatus, type BackgroundTask, type BackgroundTaskEvent } from "../../types/backgroundTaskStatus";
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
  agentBackgroundTasksBySessionId: Record<string, BackgroundTask[]>;
  updateBackgroundTask: (event: BackgroundTaskEvent) => void;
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
  agentBackgroundTasksBySessionId: {},
  updateBackgroundTask: (event) => set((state) => {
    const id = event.chat_session_id;
    const bySession = state.agentBackgroundTasksBySessionId;
    const tasks = bySession[id] ?? [];
    // Bash announces a tool-use id first, then binds it to the CLI task id.
    const matches = (task: BackgroundTask) =>
      task.task_id === event.task_id || task.task_id === event.tool_use_id;
    const previous = tasks.find(matches);
    if (!previous && isTerminalBackgroundTaskStatus(event.status)) return state;
    const task = {
      ...event,
      command: event.command ?? previous?.command ?? null,
      summary: event.summary ?? previous?.summary ?? null,
      created_at: previous?.created_at ?? new Date().toISOString(),
    };
    return {
      agentBackgroundTasksBySessionId: {
        ...bySession,
        [id]: [...tasks.filter((t) => !matches(t)), task],
      },
    };
  }),
  liveAgentTasks: {},
  setAgentTaskLive: (sessionId, toolUseId, live) => set((state) => {
    const next = withAgentTaskLive(state.liveAgentTasks, sessionId, toolUseId, live);
    return next === state.liveAgentTasks ? state : { liveAgentTasks: next };
  }),
  clearLiveAgentTasks: (sessionId) => set((state) => {
    if (!(sessionId in state.liveAgentTasks) && !(sessionId in state.agentBackgroundTasksBySessionId)) return state;
    const background = { ...state.agentBackgroundTasksBySessionId };
    delete background[sessionId];
    const rest = { ...state.liveAgentTasks };
    delete rest[sessionId];
    return { liveAgentTasks: rest, agentBackgroundTasksBySessionId: background };
  }),
});
