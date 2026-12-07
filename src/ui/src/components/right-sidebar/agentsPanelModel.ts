import type { TerminalTab } from "../../types/terminal";
import type { AgentStatusState } from "../../utils/agentStatusState";
import { isTerminalBackgroundTaskStatus } from "../../types/backgroundTaskStatus";
import { formatElapsedCompact } from "../../utils/format";
import type { WorkspaceTaskHistoryResult } from "../../hooks/useWorkspaceTaskHistory";

/** Sub-agent run status (`SubagentRun.status` / `AgentDetails.status`) →
 *  the AgentStatus glyph. Unknown or missing statuses read as idle. */
export function subagentStatusState(status: string | null | undefined): AgentStatusState {
  switch (status) {
    case "starting":
    case "delegated":
    case "running":
      return "running";
    case "needs_approval":
      return "needs-you";
    case "completed":
      return "done";
    case "failed":
    case "error":
    case "stopped":
    case "killed":
    case "disconnected":
      return "stopped";
    default:
      return "idle";
  }
}

export interface AgentProcessRow {
  /** Terminal tab id: clicking the row opens this tab. */
  tabId: number;
  command: string;
  status: AgentStatusState;
  /** Raw task status for the label (`running`, `completed`, ...). */
  statusText: string | null;
  createdAt: string;
  summary: string | null;
}

/** Agent-started background processes for one workspace, newest first.
 *  The store keys them by chat session; this flattens every session's
 *  list and keeps only the workspace's own tabs. Only tabs bound to a
 *  background task (`agent_task_id`) count: the shared Claudette terminal
 *  also reports every quick foreground command, which would make the row
 *  flash between running and done. No pid or exit code: neither is
 *  recorded. */
export function deriveAgentProcesses(
  bySession: Readonly<Record<string, readonly TerminalTab[]>>,
  workspaceId: string,
): AgentProcessRow[] {
  const rows: AgentProcessRow[] = [];
  for (const tabs of Object.values(bySession)) {
    for (const tab of tabs) {
      if (tab.workspace_id !== workspaceId || !tab.agent_task_id) continue;
      const status = tab.task_status ?? null;
      rows.push({
        tabId: tab.id,
        command: tab.title,
        status: processStatusState(status),
        statusText: status,
        createdAt: tab.created_at,
        summary: tab.task_summary ?? null,
      });
    }
  }
  rows.sort((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt) || b.tabId - a.tabId);
  return rows;
}

function processStatusState(status: string | null): AgentStatusState {
  if (!status) return "running";
  if (status === "completed") return "done";
  if (isTerminalBackgroundTaskStatus(status)) return "stopped";
  return "running";
}

/** Compact elapsed time since `createdAt` (`45s`, `12m`, `3h 5m`), in the
 *  shared compact format. Null when the timestamp doesn't parse. */
export function formatElapsedSince(createdAt: string, now: number): string | null {
  const start = Date.parse(createdAt);
  if (Number.isNaN(start)) return null;
  return formatElapsedCompact((now - start) / 1000);
}

/** The elapsed column for a process row: only a running process has a
 *  meaningful one. A finished row has no end time recorded, so counting
 *  from its start would keep growing after it stopped. */
export function processElapsed(row: AgentProcessRow, now: number): string | null {
  return row.status === "running" ? formatElapsedSince(row.createdAt, now) : null;
}

export interface TerminalTabOpener {
  selectTerminalTab: (workspaceId: string, tabId: number) => void;
}

/** Clicking a process row: put its terminal tab in the workspace tab strip
 *  (the Claudette terminal is hidden there until revealed) and select it. */
export function openAgentProcess(
  store: TerminalTabOpener,
  workspaceId: string,
  tabId: number,
): void {
  store.selectTerminalTab(workspaceId, tabId);
}

/** The task-history fields the Agents tab's empty-state rule reads. */
export type TaskListContents = Pick<
  WorkspaceTaskHistoryResult,
  "current" | "sessions" | "siblings" | "subagents" | "loading"
>;

/** Whether the task list has nothing to show (no current tasks, sub-agents,
 *  sibling lanes or history). Mirrors TaskList's own empty rule. */
export function taskListIsEmpty(history: TaskListContents): boolean {
  return (
    history.current.tasks.length === 0 &&
    history.sessions.length === 0 &&
    history.siblings.length === 0 &&
    history.subagents.length === 0
  );
}

/** Rows the Agents tab lists outside the task history: background
 *  processes, launched agents (child runs) and the chat's live process
 *  snapshot. */
export interface AgentsTabWorkCounts {
  backgroundProcesses: number;
  childRuns: number;
  childProcesses: number;
}

/** The Agents tab shows its empty line ("No agents or processes yet") only
 *  when nothing at all is listed: no tasks, sub-agents, sibling lanes or
 *  history, and none of the other rows. Every source counts, so a chat with
 *  only a launched agent or a running process never reads as empty. */
export function agentsTabIsEmpty(history: TaskListContents, work: AgentsTabWorkCounts): boolean {
  return (
    work.backgroundProcesses === 0 &&
    work.childRuns === 0 &&
    work.childProcesses === 0 &&
    taskListIsEmpty(history)
  );
}

/** The status line under the Agents tab's sections: "Loading…" while the
 *  task history is still loading and has nothing yet (even with process or
 *  launched-agent rows above it, since history may still arrive); the
 *  empty line only when the whole tab is empty; otherwise none. */
export function agentsTabStatusLine(
  history: TaskListContents,
  work: AgentsTabWorkCounts,
): "loading" | "empty" | null {
  if (history.loading && taskListIsEmpty(history)) return "loading";
  return agentsTabIsEmpty(history, work) ? "empty" : null;
}
