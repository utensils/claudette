import { useAppStore } from "../../../stores/useAppStore";
import { dispatchChatMessage } from "../chatMessageDispatch";

/** Give the chat's agent `content` as an ordinary message: now, or in the
 *  queue while it works. */
export async function sendAnswerToChat(sessionId: string, content: string): Promise<void> {
  const state = useAppStore.getState();
  const running = Object.values(state.sessionsByWorkspace)
    .flat()
    .some((s) => s.id === sessionId && s.agent_status === "Running");
  if (running) state.setQueuedMessage(sessionId, content);
  else await dispatchChatMessage({ sessionId, content });
}
