import type { AgentStatus } from "../types/workspace";
import type { SessionAgentStatus, SessionAttentionKind } from "../types/chat";
import type { SessionStatusKind } from "../components/shared/SessionStatusIcon";
import { isAgentBusy } from "./agentStatus";

/** The eight glyphs the `components/ui` AgentStatus primitive can draw. */
export type AgentStatusState =
  | "running"
  | "needs-you"
  | "plan"
  | "done"
  | "stopped"
  | "idle"
  | "waiting"
  | "sleeping";

export interface AgentStatusStateInput {
  /** Workspace `agent_status` or session `agent_status`. */
  agentStatus: AgentStatus | SessionAgentStatus | null | undefined;
  /** A session (or any session of a workspace) is waiting on the user. */
  needsAttention?: boolean;
  /** What it is waiting on. Anything but "Plan" reads as a question. */
  attentionKind?: SessionAttentionKind | null;
  /** The workspace finished a turn the user hasn't looked at yet
   *  (`unreadCompletions` in the notifications slice). */
  unreadCompletion?: boolean;
  /** The workspace is asleep: nothing runs for it in the background. */
  sleeping?: boolean;
  /** Background agents are still working after the parent's turn ended
   *  (`utils/liveAgentTasks.ts`). Reads as running; background Bash does
   *  not, so a long-lived dev server never makes a workspace look busy. */
  backgroundAgents?: boolean;
  /** The soonest upcoming scheduled run of this workspace
   *  (`nextRunAtByWorkspace` in `utils/workspaceNextRun.ts`), or none. It
   *  only replaces idle: every busier state, sleeping and stopped win. */
  nextRunAt?: string | null;
}

/**
 * Map the app's agent status to an AgentStatus glyph state.
 *
 * Precedence matches the sidebar row and dashboard card (and therefore
 * SessionStatusIcon's callers):
 *   needs attention (Ask → needs-you, Plan → plan)
 *   → unread completion, only while nothing is working → done
 *   → Running / Compacting, or background agents working → running
 *   → Stopped / { Error } → stopped
 *   → asleep (and not busy) → sleeping
 *   → a scheduled run is upcoming → waiting
 *   → Idle / IdleWithBackground / unknown → idle
 */
export function agentStatusState(input: AgentStatusStateInput): AgentStatusState {
  const { agentStatus, needsAttention, attentionKind, unreadCompletion, sleeping, backgroundAgents, nextRunAt } = input;
  if (needsAttention) {
    return attentionKind === "Plan" ? "plan" : "needs-you";
  }
  const busy = isAgentBusy(agentStatus) || !!backgroundAgents;
  // Sleep stops every agent, so a sleeping workspace is never busy; the
  // check keeps a stale flag from hiding a live run.
  if (sleeping && !busy) return "sleeping";
  if (unreadCompletion && !busy) return "done";
  if (busy) return "running";
  // `{ Error: string }` is the only non-string variant.
  if (agentStatus === "Stopped" || (agentStatus != null && typeof agentStatus === "object")) {
    return "stopped";
  }
  return nextRunAt ? "waiting" : "idle";
}

/** SessionStatusIcon's existing `status.kind` vocabulary → glyph state. */
export function agentStatusStateFromKind(kind: SessionStatusKind["kind"]): AgentStatusState {
  switch (kind) {
    case "running":
      return "running";
    case "ask":
      return "needs-you";
    case "plan":
      return "plan";
    case "unread":
      return "done";
    case "stopped":
      return "stopped";
    case "idle":
      return "idle";
  }
}
