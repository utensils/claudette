import type { ChatSession } from "../../types";
import type { ActiveWorkflowRun } from "../../types/workflowRuns";
import { runAsks } from "../workflows/run/askingRuns";
import type { SubagentRun } from "../../types/subagent";
import type { AgentStatus, Workspace } from "../../types/workspace";
import { isAgentBusy } from "../../utils/agentStatus";
import { sessionsHaveLiveAgents } from "../../utils/liveAgentTasks";

/** The attention badge a sidebar row shows, in precedence order. */
export type WorkspaceRowBadge = "ask" | "plan" | "done" | null;

/**
 * Derive a workspace row's attention badge from its sessions.
 *
 * A pending question outranks a plan, which outranks an unread completion;
 * an unread completion only counts once the agent, and any background
 * agents it launched, have stopped working. A workflow that asks the owner
 * (`runAsks`) counts as a question.
 * Returns a primitive so a store selector built on it only re-renders the
 * row when the badge itself changes.
 */
export function workspaceRowBadge(
  sessions: readonly Pick<ChatSession, "needs_attention" | "attention_kind">[] | undefined,
  unreadCompletion: boolean,
  agentStatus: AgentStatus | undefined,
  backgroundAgents = false,
  runAsks = false,
): WorkspaceRowBadge {
  if (runAsks) return "ask";
  let hasPlan = false;
  for (const s of sessions ?? []) {
    if (!s.needs_attention) continue;
    if (s.attention_kind === "Plan") hasPlan = true;
    else return "ask";
  }
  if (hasPlan) return "plan";
  if (unreadCompletion && !isAgentBusy(agentStatus) && !backgroundAgents) return "done";
  return null;
}

export interface RepoAttention {
  /** Active workspaces in the repo with any attention badge. */
  count: number;
  /** At least one of them is waiting on a question. */
  ask: boolean;
}

/**
 * Count a repo's active workspaces that need the user (a question, a plan
 * or an unread completion). Encoded as a string by the caller's selector
 * so the repo header re-renders only when the count or the ask flag moves.
 */
export function repoAttention(
  repositoryId: string,
  workspaces: readonly Pick<Workspace, "id" | "repository_id" | "status" | "agent_status">[],
  sessionsByWorkspace: Record<
    string,
    readonly (Pick<ChatSession, "needs_attention" | "attention_kind"> &
      Partial<Pick<ChatSession, "id" | "status">>)[] | undefined
  >,
  unreadCompletions: ReadonlySet<string>,
  liveAgentTasks?: Readonly<Record<string, readonly string[]>>,
  subagentRuns?: Readonly<Record<string, readonly SubagentRun[]>>,
  workflowRuns?: readonly ActiveWorkflowRun[],
): RepoAttention {
  let count = 0;
  let ask = false;
  for (const ws of workspaces) {
    if (ws.repository_id !== repositoryId || ws.status !== "Active") continue;
    const sessions = sessionsByWorkspace[ws.id];
    const badge = workspaceRowBadge(
      sessions,
      unreadCompletions.has(ws.id),
      ws.agent_status,
      sessionsHaveLiveAgents(liveAgentTasks, sessions, subagentRuns),
      runAsks(workflowRuns, ws.id),
    );
    if (!badge) continue;
    count++;
    if (badge === "ask") ask = true;
  }
  return { count, ask };
}
