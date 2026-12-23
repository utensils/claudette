import type { AppState } from "../../../stores/useAppStore";
import type { BotPicture } from "../../../types/bots";
import type { ChatMessage } from "../../../types/chat";
import type { WorkflowRunAgent, WorkflowRunDetail } from "../../../types/workflowRuns";
import { storedTimeMs } from "../proposalPlacement";

export type BotRunState = "working" | "waiting" | "needs_you" | "done" | "failed" | "stopped";

/** The newest try of each bot of the present round, in the order the bots were
 *  called. A plugin may choose other bots when a step runs again. */
export function currentAgents(run: WorkflowRunDetail): WorkflowRunAgent[] {
  const visit = Math.max(0, ...run.agents.map((a) => a.visit));
  const newest = new Map<string, WorkflowRunAgent>();
  for (const agent of run.agents) {
    if (agent.visit !== visit) continue;
    const known = newest.get(agent.bot);
    if (!known || agent.attempt >= known.attempt) newest.set(agent.bot, agent);
  }
  return [...newest.values()];
}

/** Answers from rounds before the present one. They are kept to read: the step
 *  ran again, so they count for nothing. */
export function earlierAnswers(run: WorkflowRunDetail): WorkflowRunAgent[] {
  const round = Math.max(0, ...run.agents.map((a) => a.round));
  return run.agents.filter((a) => a.round < round && a.status === "finished");
}

/**
 * What one bot is doing. The run itself does not know about a bot's question:
 * the bot's own session waits for the answer, so `asking` says it. A run whose
 * bot failed still ends as "done", so the agent's status decides.
 */
export function agentRunState(
  agent: WorkflowRunAgent,
  run: WorkflowRunDetail,
  asking: ReadonlySet<string>,
): BotRunState {
  switch (agent.status) {
    case "finished":
      return "done";
    case "failed":
      return "failed";
    case "cancelled":
      return "stopped";
    default:
      if (run.ended_at !== null) return run.status === "failed" ? "failed" : "stopped";
      if (run.waiting_for !== null) return "waiting";
      return agent.chat_session_id !== null && asking.has(agent.chat_session_id)
        ? "needs_you"
        : "working";
  }
}

/** One state for the whole card: what needs the owner first, then what goes on. */
export function botRunState(run: WorkflowRunDetail, asking: ReadonlySet<string>): BotRunState {
  // The run itself asks, whatever its bots did.
  if (run.ended_at === null && run.status === "needs_owner") return "needs_you";
  const states = currentAgents(run).map((agent) => agentRunState(agent, run, asking));
  if (states.length === 0) {
    if (run.ended_at === null) return "working";
    return run.status === "failed" ? "failed" : "stopped";
  }
  // A plugin is choosing the bots for a new commit: those before are over.
  const over = ["done", "failed", "stopped"];
  if (run.ended_at === null && states.every((s) => over.includes(s))) return "working";
  for (const state of ["needs_you", "working", "waiting", "failed", "stopped"] as const) {
    if (states.includes(state)) return state;
  }
  return "done";
}

type AttentionState = Pick<
  AppState,
  "sessionsByWorkspace" | "agentQuestions" | "planApprovals" | "agentApprovals"
>;

/** Whether a session waits for the owner. */
export function sessionAsks(state: AttentionState, workspaceId: string, sessionId: string): boolean {
  return Boolean(
    state.agentQuestions[sessionId] ||
      state.planApprovals[sessionId] ||
      state.agentApprovals[sessionId] ||
      state.sessionsByWorkspace[workspaceId]?.find((s) => s.id === sessionId)?.needs_attention,
  );
}

export function botName(agent: WorkflowRunAgent): string {
  const name = agent.bot_config?.bot?.name;
  return typeof name === "string" && name.trim() !== "" ? name : agent.bot;
}

export function botPicture(agent: WorkflowRunAgent): BotPicture | null {
  return agent.bot_config?.bot?.picture ?? null;
}

/** Whether `sessionId` is a bot's own tab. Bots cannot call bots. */
export function isBotSession(
  runs: readonly WorkflowRunDetail[] | undefined,
  sessionId: string,
): boolean {
  return (runs ?? []).some((run) => run.agents.some((a) => a.chat_session_id === sessionId));
}

export interface BotRunPlacement {
  /** Runs from before the first message, when the chat has no older ones. */
  head: WorkflowRunDetail[];
  /** Runs to draw after the message with this id. */
  byMessage: Map<string, WorkflowRunDetail[]>;
}

/**
 * Where a chat's runs go: after the last message that is not newer. Runs from
 * before the loaded messages wait for the older page (`hasOlder`).
 */
export function placeBotRuns(
  messages: readonly ChatMessage[],
  runs: readonly WorkflowRunDetail[],
  hasOlder: boolean,
): BotRunPlacement {
  const placement: BotRunPlacement = { head: [], byMessage: new Map() };
  const times = messages.map((m) => storedTimeMs(m.created_at));
  for (const run of runs) {
    const started = storedTimeMs(run.created_at);
    let index = messages.length - 1;
    if (!Number.isNaN(started)) while (index >= 0 && times[index] > started) index -= 1;
    if (index < 0) {
      if (!hasOlder) placement.head.push(run);
      continue;
    }
    const id = messages[index].id;
    placement.byMessage.set(id, [...(placement.byMessage.get(id) ?? []), run]);
  }
  return placement;
}
