// Every action on a stored workflow that sends or exports a particular row.
// They take the whole listed row, so what each one sends is decided only here.
import { deleteWorkflowDefinition } from "../../../services/tauri";
import type { ExportSelection } from "../../../types/bundle";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";
import { workflowRow } from "../../settings/bundle/exportRows";
import { copyTitle, uniqueWorkflowId } from "../edit/create";
import type { WorkflowEditing } from "../edit/WorkflowEditor";
import { rawDefinition, titleOf } from "./pageModel";

/** A new workflow that starts as `definition`. */
export function newEditing(definition: WorkflowDefinition): WorkflowEditing {
  return { originalId: null, revision: null, definition };
}

/**
 * A copy of `definition` under an id and a title that none of `rows` has.
 * `title` is what the original is called on screen, and `say` words the copy's.
 */
export function duplicateEditing(
  rows: readonly ListedWorkflow[],
  definition: WorkflowDefinition,
  title: string,
  say: (title: string, n: number) => string,
): WorkflowEditing {
  const copy = structuredClone(definition);
  copy.id = uniqueWorkflowId(definition.id, rows.map((w) => w.id));
  const taken = rows.map((w) => titleOf(rawDefinition(w), w));
  copy.title = copyTitle(title, taken, say);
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
