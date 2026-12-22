import { useAppStore, type AppState } from "../../stores/useAppStore";
import { makeChatMessage } from "../../utils/chatMessage";
import type { AttachmentInput } from "../../types/chat";
import type { TerminalTab } from "../../types/terminal";

interface MarkChatTurnStartingArgs {
  sessionId: string;
  workspaceId: string;
  messageId: string;
  content: string;
  attachments?: AttachmentInput[];
  startedAt?: number;
}

export function addPersistedUserMessageToStore(
  sessionId: string,
  workspaceId: string,
  messageId: string,
  content: string,
  attachments?: AttachmentInput[],
) {
  const store = useAppStore.getState();
  // This window sent it: it reads as "you" even where the host records
  // this device as the author, or (an older host) records nothing.
  store.markSentHere(messageId);
  store.addChatMessage(
    sessionId,
    makeChatMessage({
      id: messageId,
      workspaceId,
      sessionId,
      role: "User",
      content,
    }),
  );

  if (!attachments?.length) return;
  const optimisticAttachments = attachments.map((attachment) => ({
    id: crypto.randomUUID(),
    message_id: messageId,
    filename: attachment.filename,
    media_type: attachment.media_type,
    data_base64: attachment.data_base64,
    text_content: attachment.text_content ?? null,
    width: null,
    height: null,
    size_bytes: Math.ceil(attachment.data_base64.length * 0.75),
  }));
  useAppStore.getState().addChatAttachments(sessionId, optimisticAttachments);
}

function hasRunningActiveSession(state: AppState, workspaceId: string): boolean {
  return (state.sessionsByWorkspace[workspaceId] ?? []).some(
    (session) =>
      session.status === "Active" && session.agent_status === "Running",
  );
}

/** Whether an agent task tab is a background task still in flight. The
 *  shared Claudette terminal also reports the agent's foreground commands,
 *  unbound (no `agent_task_id`); those never mean "running in the
 *  background", and the Agents tab's process list skips them too. */
export function isRunningBackgroundTask(tab: TerminalTab): boolean {
  if (!tab.agent_task_id) return false;
  const status = (tab.task_status ?? "").toLowerCase();
  return status === "starting" || status === "running";
}

function hasActiveBackgroundTask(state: AppState, workspaceId: string): boolean {
  const activeSessionIds = new Set(
    (state.sessionsByWorkspace[workspaceId] ?? [])
      .filter((session) => session.status === "Active")
      .map((session) => session.id),
  );
  return Object.entries(state.agentBackgroundTasksBySessionId).some(
    ([sessionId, tabs]) =>
      activeSessionIds.has(sessionId) &&
      tabs.some(isRunningBackgroundTask),
  );
}

export function syncWorkspaceTurnStatus(workspaceId: string) {
  const state = useAppStore.getState();
  state.updateWorkspace(workspaceId, {
    agent_status: hasRunningActiveSession(state, workspaceId)
      ? "Running"
      : hasActiveBackgroundTask(state, workspaceId)
        ? "IdleWithBackground"
        : "Idle",
  });
}

export function clearPromptStartTimeIfWorkspaceIdle(workspaceId: string) {
  const state = useAppStore.getState();
  if (!hasRunningActiveSession(state, workspaceId)) {
    state.clearPromptStartTime(workspaceId);
  }
}

export function markChatTurnStarting({
  sessionId,
  workspaceId,
  messageId,
  content,
  attachments,
  startedAt = Date.now(),
}: MarkChatTurnStartingArgs) {
  const state = useAppStore.getState();
  state.setQueuedMessageAutoDispatchPaused(sessionId, false);
  state.clearAgentQuestion(sessionId);
  state.clearPlanApproval(sessionId);
  state.clearAgentApproval(sessionId);
  state.finishTypewriterDrain(sessionId);
  addPersistedUserMessageToStore(
    sessionId,
    workspaceId,
    messageId,
    content,
    attachments,
  );
  state.updateWorkspace(workspaceId, { agent_status: "Running" });
  state.setPromptStartTime(workspaceId, startedAt);
  state.updateChatSession(sessionId, { agent_status: "Running" });
  state.clearUnreadCompletion(workspaceId);
}

export function rollbackChatTurnStarting(sessionId: string, workspaceId: string) {
  const state = useAppStore.getState();
  state.updateChatSession(sessionId, { agent_status: "Idle" });
  syncWorkspaceTurnStatus(workspaceId);
  clearPromptStartTimeIfWorkspaceIdle(workspaceId);
}
