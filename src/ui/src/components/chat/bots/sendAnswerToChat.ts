import type { AppState } from "../../../stores/useAppStore";
import { useAppStore } from "../../../stores/useAppStore";
import { dispatchChatMessage } from "../chatMessageDispatch";
import { editorBlocking } from "./workspaceTurn";

/** Give the chat's agent `content`, the answer of a run, as an ordinary
 *  message: now, or in the queue while it works or a bot edits files. */
export async function sendAnswerToChat(
  sessionId: string,
  runId: string,
  content: string,
): Promise<void> {
  const state = useAppStore.getState();
  const running = Object.values(state.sessionsByWorkspace)
    .flat()
    .some((s) => s.id === sessionId && s.agent_status === "Running");
  if (!running && !editorBlocking(state, sessionId)) {
    await dispatchChatMessage({ sessionId, content, answersRun: runId });
    return;
  }
  // As in the composer: it has to go out when the bot is done, also after an
  // earlier Stop paused the queue.
  if (!running) state.setQueuedMessageAutoDispatchPaused(sessionId, false);
  state.setQueuedMessage(sessionId, content, undefined, undefined, runId);
}

/** Whether a run's answer went to the chat's agent, is on its way, or waits in
 *  the queue. Taken off the queue unsent, it can be sent again. */
export function botAnswerUsed(
  state: Pick<AppState, "botAnswersSent" | "queuedMessages">,
  sessionId: string,
  runId: string,
): boolean {
  return (
    state.botAnswersSent[sessionId]?.[runId] !== undefined ||
    (state.queuedMessages[sessionId] ?? []).some((m) => m.answersRun === runId)
  );
}
