// Every action on a stored workflow that sends or exports a particular row.
// They take the whole listed row, so what each one sends is decided only here.
import { deleteWorkflowDefinition } from "../../../services/tauri";
import type { ExportSelection } from "../../../types/bundle";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import { workflowRow } from "../../settings/bundle/exportRows";
import type { WorkflowEditing } from "../../settings/workflows/WorkflowEditor";
import { cloneWorkflow, uniqueWorkflowId } from "../../settings/workflows/workflowModel";

/** A new workflow that starts as `definition`. */
export function newEditing(definition: WorkflowDefinition): WorkflowEditing {
  return { originalId: null, revision: null, definition };
}

/** A copy of `definition` under an id that none of `rows` has. */
export function duplicateEditing(
  rows: readonly ListedWorkflow[],
  definition: WorkflowDefinition,
): WorkflowEditing {
  const copy = cloneWorkflow(definition);
  copy.id = uniqueWorkflowId(definition.id, rows.map((w) => w.id));
  return newEditing(copy);
}

/** `chosen` are rows of `all`, the list as it was read. */
export function exportSelection(
  all: ListedWorkflow[],
  chosen: readonly ListedWorkflow[],
  repositoryId: string | null,
): ExportSelection {
  return { workflows: chosen.map((w) => workflowRow(all, w)), repository_id: repositoryId };
}

/** Deletes only the version that was listed; rejects with `workflow_changed` otherwise. */
export function deleteWorkflow(listed: ListedWorkflow): Promise<void> {
  return deleteWorkflowDefinition(listed.id, listed.revision ?? null);
}
