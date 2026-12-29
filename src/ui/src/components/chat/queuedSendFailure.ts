import type { QueuedMessage } from "../../stores/useAppStore";
import { useAppStore } from "../../stores/useAppStore";
import { isWorkspaceBusyError } from "./bots/workspaceTurn";
import { shouldRecordSendFailureInChat } from "./chatSendFailure";

/**
 * Whether the machine that runs the chat refused the call outright, because of
 * this device's role or what the chat is. Mirrors `AccessDenied`'s text in
 * `src/remote_access/mod.rs`: nothing ran and nothing was saved there.
 */
export function isRemoteRefusal(error: unknown): boolean {
  return String(error).startsWith("Forbidden: ");
}

/**
 * A message the queue sent on its own did not go through. Nobody pressed Send,
 * so the reason is shown above the composer. A refused message leaves the chat,
 * where it would look sent, and goes back to the front of the queue, held. After
 * any other failure it stays: the other side may have it.
 */
export function handleQueuedSendFailure(
  sessionId: string,
  message: QueuedMessage,
  messageId: string,
  error: unknown,
): void {
  const text = String(error);
  // Both are dealt with where the message is sent: in the chat, and by
  // returning the message to the queue.
  if (shouldRecordSendFailureInChat(text) || isWorkspaceBusyError(text)) return;
  const store = useAppStore.getState();
  if (isRemoteRefusal(text)) {
    store.setChatMessages(
      sessionId,
      (store.chatMessages[sessionId] ?? []).filter((m) => m.id !== messageId),
    );
    store.returnQueuedMessage(sessionId, message);
  }
  store.setBotSendError(sessionId, text);
}
