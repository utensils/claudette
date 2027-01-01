import type { CompletedTurn, ToolActivity } from "../../stores/useAppStore";
import type { SubagentTaskRun } from "../../hooks/useTaskTracker";
import {
  agentTaskState,
  isAgentRunningState,
  withHostAgentStatus,
} from "../chat/agentActivityDisplay";
import { isLiveSubagentStatus } from "../../hooks/mergeSubagentTaskRuns";
import type { SubagentRow } from "../chat/subagentRowModel";
import { agentActionText } from "../../utils/agentLatestAction";

function isAgentActivity(activity: ToolActivity): boolean {
  return activity.toolName === "Agent" || activity.toolName === "Task";
}

/** The tracked status of each run, by the Agent call that launched it. */
export function runStatusByToolUse(
  runs: readonly { id: string; status?: string; agent?: { status: string; toolUseId?: string; resumed?: boolean } }[],
): Map<string, string> {
  const statuses = new Map<string, string>();
  for (const run of runs) {
    const status = run.agent?.resumed && run.agent.status === "running"
      ? "resumed" : run.agent?.status ?? run.status;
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
  if (status === "needs_approval" || status === "resumed") return true;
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

/** The host-tracked status for a pane item, preferring its live run over
 *  the archived map so a resumed run isn't masked by an older entry. */
export function agentPaneItemHostStatus(
  item: AgentPaneItem,
  runStatus: ReadonlyMap<string, string> = new Map(),
): string | undefined {
  return (
    item.run?.agent?.status ??
    item.run?.status ??
    (item.activity ? runStatus.get(item.activity.toolUseId) : undefined)
  );
}

/** Resolve an item's activity with any host status override applied so a
 *  disconnected or stopped sibling stops reading as running. */
export function agentPaneEffectiveActivity(
  item: AgentPaneItem,
  runStatus: ReadonlyMap<string, string> = new Map(),
): ToolActivity | null {
  if (!item.activity) return null;
  const agent = item.run?.agent;
  return withHostAgentStatus(item.activity, agentPaneItemHostStatus(item, runStatus), agent?.resumed ? agent : undefined);
}

export interface AgentPaneTotals {
  running: number;
  done: number;
  failed: number;
  stopped: number;
  tokens: number | null;
}

/** Aggregate per-state counts and reported tokens for the pane header so
 *  failed or stopped workers are never miscounted as done. */
export function agentPaneTotals(
  items: readonly AgentPaneItem[],
  live: boolean,
  runStatus: ReadonlyMap<string, string> = new Map(),
): AgentPaneTotals {
  let running = 0;
  let done = 0;
  let failed = 0;
  let stopped = 0;
  let tokens: number | null = null;
  for (const item of items) {
    const value = item.activity?.agentTotalTokens;
    if (typeof value === "number") tokens = (tokens ?? 0) + value;
    if (agentPaneItemRunning(item, live, runStatus)) {
      running += 1;
      continue;
    }
    const hostStatus = agentPaneItemHostStatus(item, runStatus)?.toLowerCase();
    const effective = agentPaneEffectiveActivity(item, runStatus);
    const state = effective ? agentTaskState(effective, live) : null;
    if (state === "error" || hostStatus === "failed" || hostStatus === "error") {
      failed += 1;
    } else if (
      state === "stopped" ||
      hostStatus === "stopped" ||
      hostStatus === "killed" ||
      hostStatus === "disconnected"
    ) {
      stopped += 1;
    } else {
      done += 1;
    }
  }
  return { running, done, failed, stopped, tokens };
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
