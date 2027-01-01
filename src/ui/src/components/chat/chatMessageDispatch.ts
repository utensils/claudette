import { sendChatMessage, sendRemoteCommand } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import type { PermissionLevel } from "../../stores/useAppStore";
import type { AttachmentInput } from "../../types/chat";
import { parseBotMessage } from "./bots/botMessage";
import { startBots } from "./bots/sendToBots";
import { isWorkspaceBusyError, loadWorkspaceTurn } from "./bots/workspaceTurn";
import { shouldDisable1mContext } from "./chatHelpers";
import {
  buildSendFailureSystemMessage,
  shouldRecordSendFailureInChat,
} from "./chatSendFailure";
import {
  markChatTurnStarting,
  rollbackChatTurnStarting,
} from "./chatTurnLifecycle";
import { resolveUltrathinkEffort } from "./ultrathink";

interface DispatchChatMessageArgs {
  sessionId: string;
  content: string;
  mentionedFiles?: string[];
  attachments?: AttachmentInput[];
  messageId?: string;
  /** The bot run whose answer this is. It counts as sent once this succeeds. */
  answersRun?: string;
  /** The app sends this by itself, as a CI auto-fix that waited in the queue. */
  appSent?: boolean;
}

export interface DispatchChatMessageResult {
  workspaceId: string;
  messageId: string;
}

function resolveSessionWorkspace(sessionId: string) {
  const state = useAppStore.getState();
  for (const [workspaceId, sessions] of Object.entries(state.sessionsByWorkspace)) {
    const session = sessions.find((candidate) => candidate.id === sessionId);
    if (!session) continue;
    const workspace = state.workspaces.find((candidate) => candidate.id === workspaceId);
    if (!workspace) return null;
    return { workspaceId, workspace, session };
  }
  return null;
}

export async function dispatchChatMessage({
  sessionId,
  content,
  mentionedFiles,
  attachments,
  messageId = crypto.randomUUID(),
  answersRun,
  appSent,
}: DispatchChatMessageArgs): Promise<DispatchChatMessageResult | null> {
  const trimmed = content.trim();
  if (!trimmed && !attachments?.length) return null;

  const resolved = resolveSessionWorkspace(sessionId);
  if (!resolved) throw new Error(`Chat session ${sessionId} is not attached to a workspace`);

  const { workspaceId, workspace } = resolved;
  // A message with bots never goes further: below is the chat's own agent.
  const forBots = parseBotMessage(trimmed);
  if (forBots) return { workspaceId, messageId: await startBots(sessionId, forBots) };
  let state = useAppStore.getState();
  const permissionLevel: PermissionLevel = state.permissionLevel[sessionId] ?? "full";

  if (answersRun) state.setBotAnswerSent(sessionId, answersRun, "sending");
  markChatTurnStarting({
    sessionId,
    workspaceId,
    messageId,
    content: trimmed,
    attachments,
  });

  try {
    state = useAppStore.getState();
    const selectedModel = state.selectedModel[sessionId] || null;
    const selectedProvider = state.selectedModelProvider[sessionId] || null;
    const fastMode = state.fastMode[sessionId] || false;
    const thinkingEnabled = state.thinkingEnabled[sessionId] || false;
    const planMode = state.planMode[sessionId] || false;
    const effort = resolveUltrathinkEffort(trimmed, state.effortLevel[sessionId]);
    const chromeEnabled = state.chromeEnabled[sessionId] || false;
    const disable1mContext = shouldDisable1mContext(selectedModel);

    if (workspace.remote_connection_id) {
      await sendRemoteCommand(workspace.remote_connection_id, "send_chat_message", {
        chat_session_id: sessionId,
        message_id: messageId,
        content: trimmed,
        mentioned_files: mentionedFiles,
        attachments: attachments ?? null,
        permission_level: permissionLevel,
        model: selectedModel,
        backend_id: selectedProvider,
        fast_mode: fastMode,
        thinking_enabled: thinkingEnabled,
        plan_mode: planMode,
        effort: effort ?? null,
        chrome_enabled: chromeEnabled,
        disable_1m_context: disable1mContext,
      });
    } else {
      await sendChatMessage(
        sessionId,
        trimmed,
        mentionedFiles,
        permissionLevel,
        selectedModel ?? undefined,
        fastMode || undefined,
        thinkingEnabled || undefined,
        planMode || undefined,
        effort,
        chromeEnabled || undefined,
        disable1mContext || undefined,
        selectedProvider ?? undefined,
        attachments,
        messageId,
        appSent,
      );
    }
  } catch (e) {
    const errMsg = String(e);
    const current = useAppStore.getState();
    if (answersRun) current.setBotAnswerSent(sessionId, answersRun, null);
    rollbackChatTurnStarting(sessionId, workspaceId);
    if (isWorkspaceBusyError(errMsg)) {
      // A bot or a command has the workspace. Nothing was saved, so the message leaves the
      // chat and waits in the queue. Without a way to tell when the bot is
      // done, as in a remote workspace, the queue is held.
      const known = !workspace.remote_connection_id && (await loadWorkspaceTurn(workspaceId));
      const store = useAppStore.getState();
      store.setChatMessages(
        sessionId,
        (store.chatMessages[sessionId] ?? []).filter((m) => m.id !== messageId),
      );
      store.returnQueuedMessage(
        sessionId,
        {
          id: crypto.randomUUID(),
          content: trimmed,
          mentionedFiles,
          attachments,
          ...(answersRun === undefined ? {} : { answersRun }),
          ...(appSent ? { appSent } : {}),
        },
        !known,
      );
      if (known) return null;
      throw e;
    }
    if (shouldRecordSendFailureInChat(errMsg)) {
      current.addChatMessage(
        sessionId,
        buildSendFailureSystemMessage({
          error: errMsg,
          workspaceId,
          sessionId,
          id: crypto.randomUUID(),
          createdAt: new Date().toISOString(),
        }),
        { persisted: false },
      );
    }
    throw e;
  }

  if (answersRun) useAppStore.getState().setBotAnswerSent(sessionId, answersRun, "sent");
  return { workspaceId, messageId };
}
