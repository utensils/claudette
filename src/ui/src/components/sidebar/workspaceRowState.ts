import type { ChatSession } from "../../types";
import type { AgentStatus } from "../../types/workspace";
import { isAgentBusy } from "../../utils/agentStatus";

/** The attention badge a sidebar row shows, in precedence order. */
export type WorkspaceRowBadge = "ask" | "plan" | "done" | null;

/**
 * Derive a workspace row's attention badge from its sessions.
 *
 * A pending question outranks a plan, which outranks an unread completion;
 * an unread completion only counts once the agent has stopped working.
 * Returns a primitive so a store selector built on it only re-renders the
 * row when the badge itself changes.
 */
export function workspaceRowBadge(
  sessions: readonly Pick<ChatSession, "needs_attention" | "attention_kind">[] | undefined,
  unreadCompletion: boolean,
  agentStatus: AgentStatus | undefined,
): WorkspaceRowBadge {
  let hasPlan = false;
  for (const s of sessions ?? []) {
    if (!s.needs_attention) continue;
    if (s.attention_kind === "Plan") hasPlan = true;
    else return "ask";
  }
  if (hasPlan) return "plan";
  if (unreadCompletion && !isAgentBusy(agentStatus)) return "done";
  return null;
}
