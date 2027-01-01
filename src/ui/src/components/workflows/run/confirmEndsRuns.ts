// Sleeping or archiving a workspace, or closing a chat, stops the workflows in
// it. The owner is asked first.
import { ask } from "@tauri-apps/plugin-dialog";
import i18n from "../../../i18n";
import { listWorkflowRunsEndedBy } from "../../../services/tauri/workflowRuns";
import type { WorkflowRunEnding } from "../../../types/workflowRuns";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";

const ASK = {
  sleep: "ends.sleep",
  archive: "ends.archive",
  close_chat: "ends.close_chat",
} as const;

/** True to go on: nothing would be stopped, or the owner agreed to it. */
export async function confirmEndsWorkflowRuns(ending: WorkflowRunEnding): Promise<boolean> {
  try {
    const runs = await listWorkflowRunsEndedBy(ending);
    if (!runs?.length) return true;
    const names = runs
      .map((run) => revealHidden(run.title ?? readableName(run.workflow_id)))
      .join(", ");
    return await ask(i18n.t(`workflows:${ASK[ending.kind]}`, { names }), {
      title: i18n.t("workflows:ends.title"),
      kind: "warning",
      okLabel: i18n.t("workflows:ends.ok"),
      cancelLabel: i18n.t("common:cancel"),
    });
  } catch (err) {
    // Not knowing what would stop must not make a chat impossible to close.
    console.warn("Could not check for workflows that would stop:", err);
    return true;
  }
}
