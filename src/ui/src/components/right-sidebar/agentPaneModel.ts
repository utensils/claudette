import type { CompletedTurn, ToolActivity } from "../../stores/useAppStore";
import type { SubagentTaskRun } from "../../hooks/useTaskTracker";
import { agentTaskState, isAgentRunningState } from "../chat/agentActivityDisplay";
import { isLiveSubagentStatus } from "../../hooks/mergeSubagentTaskRuns";
import type { SubagentRow } from "../chat/subagentRowModel";
import { agentActionText } from "../../utils/agentLatestAction";

function isAgentActivity(activity: ToolActivity): boolean {
  return activity.toolName === "Agent" || activity.toolName === "Task";
}

/** The tracked status of each run, by the Agent call that launched it. */
export function runStatusByToolUse(
  runs: readonly { id: string; status?: string; agent?: { status: string; toolUseId?: string } }[],
): Map<string, string> {
  const statuses = new Map<string, string>();
  for (const run of runs) {
    const status = run.agent?.status ?? run.status;
    if (status) statuses.set(run.agent?.toolUseId ?? run.id, status);
  }
  return statuses;
}

/**
 * Whether an Agent activity is still working. The activity's own status
 * stops changing when its process dies (an app restart), so a tracked run
 * that the host has since marked finished or `disconnected` wins.
 */
function activityRunning(
  activity: ToolActivity,
  live: boolean,
  runStatus: ReadonlyMap<string, string>,
): boolean {
  const status = runStatus.get(activity.toolUseId);
  if (status === "needs_approval") return true;
  if (status && !isLiveSubagentStatus(status)) return false;
  return isAgentRunningState(agentTaskState(activity, live));
}

/**
 * The agents the parent is waiting on: every Agent call of the newest launch
 * (the live lane, else a completed turn) that still has one running. Finished
 * siblings stay in the group so its totals read "3 running · 1 done"; once
 * the last one finishes the group is gone and its runs live in history.
 */
export function liveAgentGroup(
  liveActivities: readonly ToolActivity[],
  completedTurns: readonly CompletedTurn[],
  runStatus: ReadonlyMap<string, string> = new Map(),
): { activities: ToolActivity[]; live: boolean } {
  const live = liveActivities.filter(isAgentActivity);
  if (live.some((a) => activityRunning(a, true, runStatus))) {
    return { activities: live, live: true };
  }
  for (let i = completedTurns.length - 1; i >= 0; i--) {
    const agents = completedTurns[i].activities.filter(isAgentActivity);
    if (agents.some((a) => activityRunning(a, false, runStatus))) {
      return { activities: agents, live: false };
    }
  }
  return { activities: [], live: false };
}

export interface AgentPaneItem {
  key: string;
  /** The Claude Agent activity, when the run came from one. */
  activity: ToolActivity | null;
  /** The tracked run (tasks, report, linked session), when there is one. */
  run: SubagentTaskRun | null;
}

/** One item per agent: the live group's activities joined to their runs,
 *  then any live run with no activity here (Codex and ACP workers). */
export function agentPaneItems(
  group: readonly ToolActivity[],
  runs: readonly SubagentTaskRun[],
): AgentPaneItem[] {
  const byToolUse = new Map<string, SubagentTaskRun>();
  for (const run of runs) {
    const toolUseId = run.agent?.toolUseId ?? run.id;
    byToolUse.set(toolUseId, run);
  }
  const used = new Set<SubagentTaskRun>();
  const items: AgentPaneItem[] = group.map((activity) => {
    const run = byToolUse.get(activity.toolUseId) ?? null;
    if (run) used.add(run);
    return { key: activity.toolUseId, activity, run };
  });
  for (const run of runs) {
    if (!used.has(run)) items.push({ key: run.id, activity: null, run });
  }
  return items;
}

/** Whether an item is still working. */
export function agentPaneItemRunning(
  item: AgentPaneItem,
  live: boolean,
  runStatus: ReadonlyMap<string, string> = new Map(),
): boolean {
  if (item.activity) {
    const statuses = item.run
      ? new Map([...runStatus, ...runStatusByToolUse([item.run])])
      : runStatus;
    return activityRunning(item.activity, live, statuses);
  }
  return isLiveSubagentStatus(item.run?.agent?.status ?? item.run?.status);
}

/**
 * The one line saying what an agent is doing. While it runs, the newest
 * report wins: the run's summary (updated on every task event), then the
 * CLI's progress text, then the latest tool call. Once it is done, the
 * first line of its result.
 */
export function agentPaneAction(
  row: SubagentRow | null,
  run: SubagentTaskRun | null,
  running: boolean,
): string | null {
  const summary = run?.agent?.summary || null;
  if (!row) return summary;
  const latest = row.latest ? agentActionText(row.latest) : null;
  if (running) return summary ?? row.progressText ?? latest ?? row.resultLine;
  return row.resultLine ?? summary ?? row.progressText ?? latest;
}
