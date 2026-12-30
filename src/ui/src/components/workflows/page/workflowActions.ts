// Every action on a stored workflow that sends or exports a particular row.
// They take the whole listed row, so what each one sends is decided only here.
import { deleteWorkflowDefinition } from "../../../services/tauri";
import type { ExportSelection } from "../../../types/bundle";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import type { WorkflowEditing } from "../../settings/workflows/WorkflowEditor";
import { cloneWorkflow, uniqueWorkflowId } from "../../settings/workflows/workflowModel";

/** A new workflow that starts as `definition`. */
export function newEditing(definition: WorkflowDefinition): WorkflowEditing {
  return { originalId: null, definition };
}

/** An edit of the app workflow `listed`, continuing from `definition`. */
export function editingFor(listed: ListedWorkflow, definition: WorkflowDefinition): WorkflowEditing {
  return { originalId: listed.id, definition: cloneWorkflow(definition) };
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

export function exportSelection(
  chosen: readonly ListedWorkflow[],
  repositoryId: string | null,
): ExportSelection {
  return { workflow_ids: chosen.map((w) => w.id), repository_id: repositoryId };
}

export function deleteWorkflow(listed: ListedWorkflow): Promise<void> {
  return deleteWorkflowDefinition(listed.id);
}
