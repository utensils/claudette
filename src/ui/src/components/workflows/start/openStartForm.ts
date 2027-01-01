import i18n from "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowStartOpening } from "../../../stores/slices/workflowStartSlice";

export const START_MODAL = "startWorkflow";

export function openStartForm(opening: WorkflowStartOpening = {}): void {
  const store = useAppStore.getState();
  store.setUpWorkflowStart(opening);
  store.openModal(START_MODAL);
}

/** `/workflow`: run one in the chat it was typed in, with the rest of the line
 *  as the request. */
export function openStartFormFromChat(
  chat: {
    workspaceId: string | null;
    sessionId: string | null;
    addLocalMessage: (text: string) => void;
  },
  request: string,
): void {
  const { workspaceId, sessionId, addLocalMessage } = chat;
  const workspace = useAppStore.getState().workspaces.find((w) => w.id === workspaceId);
  if (!workspace || workspace.remote_connection_id) {
    addLocalMessage(i18n.t("workflows:start.local_only"));
    return;
  }
  openStartForm({
    repositoryId: workspace.repository_id,
    where: workspace.id,
    chat: sessionId ? { workspaceId: workspace.id, sessionId } : null,
    request: request.trim(),
  });
}
