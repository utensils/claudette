import type { TerminalTab } from "../../types/terminal";
import type { AgentStatusState } from "../../utils/agentStatusState";
import { isTerminalBackgroundTaskStatus } from "../../types/backgroundTaskStatus";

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
 *  list and keeps only the workspace's own tabs. No pid or exit code:
 *  neither is recorded. */
export function deriveAgentProcesses(
  bySession: Readonly<Record<string, readonly TerminalTab[]>>,
  workspaceId: string,
): AgentProcessRow[] {
  const rows: AgentProcessRow[] = [];
  for (const tabs of Object.values(bySession)) {
    for (const tab of tabs) {
      if (tab.workspace_id !== workspaceId) continue;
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

/** Compact elapsed time since `createdAt` (`45s`, `12m`, `3h 5m`, `2d`).
 *  Null when the timestamp doesn't parse. */
export function formatElapsedSince(createdAt: string, now: number): string | null {
  const start = Date.parse(createdAt);
  if (Number.isNaN(start)) return null;
  const seconds = Math.max(0, Math.floor((now - start) / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) {
    const rest = minutes % 60;
    return rest ? `${hours}h ${rest}m` : `${hours}h`;
  }
  return `${Math.floor(hours / 24)}d`;
}

/** The elapsed column for a process row: only a running process has a
 *  meaningful one. A finished row has no end time recorded, so counting
 *  from its start would keep growing after it stopped. */
export function processElapsed(row: AgentProcessRow, now: number): string | null {
  return row.status === "running" ? formatElapsedSince(row.createdAt, now) : null;
}

export interface TerminalTabOpener {
  setActiveTerminalTab: (workspaceId: string, tabId: number) => void;
  setTerminalPanelVisible: (visible: boolean) => void;
}

/** Clicking a process row: select its terminal tab and show the panel. */
export function openAgentProcess(
  store: TerminalTabOpener,
  workspaceId: string,
  tabId: number,
): void {
  store.setActiveTerminalTab(workspaceId, tabId);
  store.setTerminalPanelVisible(true);
}
