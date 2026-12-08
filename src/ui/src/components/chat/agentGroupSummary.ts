import type { ToolActivity } from "../../stores/useAppStore";
import { agentTaskState, isAgentRunningState } from "./agentActivityDisplay";
import { deriveSubagentRow } from "./subagentRowModel";
import type { TaskState } from "./TaskStateIcon";

export interface AgentGroupSummary {
  /** One state per agent, in launch order (the header's glyph strip). */
  states: TaskState[];
  counts: Map<TaskState, number>;
  running: number;
  /** Sum of the agents' reported tokens; null when none reported any. */
  tokens: number | null;
  /** The longest agent's elapsed time: the fan-out's wall clock. */
  elapsedMs: number | null;
  /** Task ids of running agents, for Stop all. */
  stoppableTaskIds: string[];
}

/** Totals for an "N agents" group (chat header) or a pane's agent list. */
export function summarizeAgentGroup(
  activities: readonly ToolActivity[],
  options: { live?: boolean; now: number },
): AgentGroupSummary {
  const states: TaskState[] = [];
  const counts = new Map<TaskState, number>();
  let tokens: number | null = null;
  let elapsedMs: number | null = null;
  const stoppableTaskIds: string[] = [];
  for (const activity of activities) {
    const state = agentTaskState(activity, options.live ?? false);
    states.push(state);
    counts.set(state, (counts.get(state) ?? 0) + 1);
    const row = deriveSubagentRow(activity, { live: options.live, now: options.now });
    if (row.tokens !== null) tokens = (tokens ?? 0) + row.tokens;
    if (row.elapsedMs !== null) elapsedMs = Math.max(elapsedMs ?? 0, row.elapsedMs);
    if (isAgentRunningState(state) && activity.agentTaskId) {
      stoppableTaskIds.push(activity.agentTaskId);
    }
  }
  return {
    states,
    counts,
    running: counts.get("progress") ?? 0,
    tokens,
    elapsedMs,
    stoppableTaskIds,
  };
}
