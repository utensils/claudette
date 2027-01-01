// Starting a workflow from the form. It works on the store and not on the
// form's component, which can leave the screen half way: making a workspace
// may ask for its inputs first.
import i18n from "../../../i18n";
import { createWorkspaceOrchestrated } from "../../../hooks/useCreateWorkspace";
import { archiveChatSession, createChatSession } from "../../../services/tauri/chatSessions";
import { preflightWorkflowRun, startWorkflowRun } from "../../../services/tauri/workflowRuns";
import { NEW_WORKSPACE, type WorkflowStartForm } from "../../../stores/slices/workflowStartSlice";
import { useAppStore } from "../../../stores/useAppStore";
import type { ChatSession } from "../../../types/chat";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";
import type { StartWorkflowInput, WorkflowPreflight } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { loadActiveWorkflowRuns } from "../run/useActiveWorkflowRuns";
import { START_MODAL } from "./openStartForm";

/** The workflow as it was listed, with the owner's commands. */
const chosen = (form: WorkflowStartForm, listed: ListedWorkflow) => ({
  source: listed.source,
  workflow_id: listed.id,
  shown_revision: listed.shown_revision ?? "",
  commands: form.commands,
});

export function startInput(
  form: WorkflowStartForm,
  listed: ListedWorkflow,
  workspaceId: string,
  chatSessionId: string,
): StartWorkflowInput {
  return {
    ...chosen(form, listed),
    workspace_id: workspaceId,
    chat_session_id: chatSessionId,
    chat_message_id: null,
    request: form.request.trim() || null,
    quote: null,
  };
}

/** What speaks against starting as the form stands. For a workspace that is yet
 *  to be made, the repository is asked. Null when no repository is picked. */
export async function checkStart(
  form: WorkflowStartForm,
  listed: ListedWorkflow,
): Promise<WorkflowPreflight | null> {
  if (form.where === NEW_WORKSPACE) {
    if (!form.repositoryId) return null;
    return preflightWorkflowRun({ ...chosen(form, listed), repository_id: form.repositoryId });
  }
  const chat = form.chat?.workspaceId === form.where ? form.chat.sessionId : null;
  return preflightWorkflowRun({
    ...chosen(form, listed),
    workspace_id: form.where,
    chat_session_id: chat,
  });
}

const form = () => useAppStore.getState().workflowStart;
const update = (changes: Partial<WorkflowStartForm>) =>
  useAppStore.getState().updateWorkflowStart(changes);

/** Start what the form says. The form stays, with its text, unless it started. */
export async function startFromForm(listed: ListedWorkflow): Promise<void> {
  const from = form();
  if (!from || from.starting || !from.request.trim()) return;
  update({ starting: true, refused: null, error: null });
  let made: ChatSession | null = null;
  try {
    let workspaceId = from.where;
    let chatId = from.chat?.workspaceId === from.where ? from.chat.sessionId : null;

    if (workspaceId === NEW_WORKSPACE) {
      const check = await checkStart(from, listed);
      if (check?.problems.length) return refuse(check);
      const repositoryId = from.repositoryId;
      if (!repositoryId) return;
      const created = await createWorkspaceOrchestrated(repositoryId, {
        idempotencyKey: "workflow-start",
      });
      // Cancelled at the question for the workspace's inputs.
      if (!created) return;
      workspaceId = created.workspaceId;
      chatId = created.sessionId;
      update({
        where: workspaceId,
        chat: { workspaceId, sessionId: chatId },
        madeWorkspaceId: workspaceId,
      });
    } else if (!chatId) {
      // Ask before making a chat, so that a refusal leaves none behind.
      const check = await checkStart(from, listed);
      if (check?.problems.length) return refuse(check);
      made = await createChatSession(workspaceId);
      chatId = made.id;
    }

    // A workspace just made always has its chat.
    if (!chatId) return;
    const result = await startWorkflowRun(startInput(from, listed, workspaceId, chatId));
    if (result.result === "refused") {
      await dropChat(made);
      return refuse(result);
    }
    started(workspaceId, chatId, made);
  } catch (err) {
    await dropChat(made);
    update({ error: factoryErrorMessage(err) });
  } finally {
    update({ starting: false });
    showAgain();
  }
}

function refuse({ problems, approval, check_commands }: WorkflowPreflight): void {
  update({ refused: { problems, approval, check_commands } });
}

/** The chat made for a start that did not happen. */
async function dropChat(made: ChatSession | null): Promise<void> {
  if (!made) return;
  try {
    await archiveChatSession(made.id, false);
  } catch (err) {
    console.warn("Could not remove the chat made for a workflow:", err);
    useAppStore.getState().addToast(i18n.t("workflows:start.chat_left"));
  }
}

function started(workspaceId: string, chatId: string, made: ChatSession | null): void {
  const store = useAppStore.getState();
  if (made) store.addChatSession(made);
  store.discardWorkflowStart();
  if (store.activeModal === START_MODAL) store.closeModal();
  store.selectWorkspace(workspaceId);
  store.selectSession(workspaceId, chatId);
  store.closeWorkflows();
  void loadActiveWorkflowRuns();
}

/** Bring the form back if something else took its place, without covering a
 *  question that is still open. */
function showAgain(): void {
  const store = useAppStore.getState();
  if (!store.workflowStart || store.activeModal === START_MODAL) return;
  if (store.activeModal === null) store.openModal(START_MODAL);
  else store.addToast(notStarted(store.workflowStart.madeWorkspaceId));
}

function notStarted(made: string | null): string {
  const name = useAppStore.getState().workspaces.find((w) => w.id === made)?.name;
  return name
    ? i18n.t("workflows:start.not_started_in", { name: revealHidden(name) })
    : i18n.t("workflows:start.not_started");
}
