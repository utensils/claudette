import { useEffect, useRef, useState } from "react";
import { isBotMessage } from "../components/chat/bots/botMessage";
import { sendTakenBotMessage } from "../components/chat/bots/sendToBots";
import { editorBlocking } from "../components/chat/bots/workspaceTurn";
import { dispatchChatMessage } from "../components/chat/chatMessageDispatch";
import { shouldAutoDispatchQueuedMessage } from "../components/chat/queuedMessageEditing";
import { clearQueuedSendFailure, handleQueuedSendFailure } from "../components/chat/queuedSendFailure";
import { useAppStore } from "../stores/useAppStore";
import type { AppState } from "../stores/useAppStore";

export function sessionIsRunning(state: AppState, sessionId: string): boolean | null {
  for (const sessions of Object.values(state.sessionsByWorkspace)) {
    const session = sessions.find((candidate) => candidate.id === sessionId);
    if (session) return session.agent_status === "Running";
  }
  return null;
}

export function useQueuedMessageAutoDispatch() {
  const queuedMessages = useAppStore((s) => s.queuedMessages);
  const paused = useAppStore((s) => s.queuedMessageAutoDispatchPaused);
  const editing = useAppStore((s) => s.queuedMessageEditing);
  const steering = useAppStore((s) => s.queuedMessageSteering);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);
  const clearQueuedMessage = useAppStore((s) => s.clearQueuedMessage);
  const removeQueuedMessage = useAppStore((s) => s.removeQueuedMessage);
  // The end of an editing bot lets the messages that waited for it go.
  const workspaceEditors = useAppStore((s) => s.workspaceEditors);
  // Bots leave the session idle, so nothing else would send the next message.
  const [botsSent, setBotsSent] = useState(0);
  const autoDispatchQueuedIdsRef = useRef<Record<string, string>>({});

  useEffect(() => {
    const state = useAppStore.getState();
    for (const [sessionId, messages] of Object.entries(queuedMessages)) {
      const nextQueuedMessage = messages[0];
      const isRunning = sessionIsRunning(state, sessionId);
      if (isRunning === null) {
        clearQueuedMessage(sessionId);
        continue;
      }
      if (!shouldAutoDispatchQueuedMessage({
        isSteeringQueued: steering[sessionId] === true,
        isRunning,
        activeSessionId: sessionId,
        hasNextQueuedMessage: !!nextQueuedMessage,
        isEditingQueuedMessage: editing[sessionId] === true,
        isAutoDispatchPaused: paused[sessionId] === true,
        autoDispatchQueuedId: autoDispatchQueuedIdsRef.current[sessionId] ?? null,
      })) {
        continue;
      }

      const { id, content, mentionedFiles, attachments, answersRun, appSent } = nextQueuedMessage;
      // A message for bots may go: a bot that has to wait does so by itself.
      if (!isBotMessage(content) && editorBlocking(state, sessionId)) continue;
      autoDispatchQueuedIdsRef.current[sessionId] = id;
      removeQueuedMessage(sessionId, id);
      const forBots = isBotMessage(content);
      const messageId = crypto.randomUUID();
      queueMicrotask(() => {
        const sending = forBots
          ? sendTakenBotMessage(sessionId, nextQueuedMessage)
          : dispatchChatMessage({
              sessionId,
              content,
              mentionedFiles,
              attachments,
              messageId,
              answersRun,
              appSent,
            });
        sending.then(() => clearQueuedSendFailure(sessionId), (err) => {
          console.error("Queued message auto-dispatch failed:", err);
          handleQueuedSendFailure(sessionId, nextQueuedMessage, messageId, err);
        }).finally(() => {
          const { [sessionId]: _, ...rest } = autoDispatchQueuedIdsRef.current;
          autoDispatchQueuedIdsRef.current = rest;
          // Also after a refused message came back to the queue.
          setBotsSent((n) => n + 1);
        });
      });
    }
  }, [
    queuedMessages,
    paused,
    editing,
    steering,
    sessionsByWorkspace,
    botsSent,
    workspaceEditors,
    clearQueuedMessage,
    removeQueuedMessage,
  ]);
}
