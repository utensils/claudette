import { invoke } from "@tauri-apps/api/core";
import type {
  ListedWorkflow,
  WorkflowDefinition,
  WorkflowDefinitionError,
  WorkflowList,
} from "../../types/workflowDefinitions";

export function listWorkflowDefinitions(
  repositoryId: string | null = null,
): Promise<WorkflowList> {
  return invoke("list_workflow_definitions", { repositoryId });
}

export function getWorkflowDefinition(
  id: string,
  repositoryId: string | null = null,
): Promise<ListedWorkflow> {
  return invoke("get_workflow_definition", { id, repositoryId });
}

export function validateWorkflowDefinition(
  definition: WorkflowDefinition,
): Promise<WorkflowDefinitionError[]> {
  return invoke("validate_workflow_definition", { definition });
}

export function createWorkflowDefinition(
  definition: WorkflowDefinition,
): Promise<WorkflowDefinition> {
  return invoke("create_workflow_definition", { definition });
}

/** The version to save over: the `revision` that was read, or whatever is stored by now. */
export type SaveOver = { baseRevision: string | null } | { overwrite: true };

/** Rejects with the code `workflow_changed` when the stored version is not `baseRevision`. */
export function updateWorkflowDefinition(
  originalId: string,
  definition: WorkflowDefinition,
  over: SaveOver,
): Promise<WorkflowDefinition> {
  return invoke("update_workflow_definition", { originalId, definition, ...over });
}

/** Rejects with the code `workflow_changed` when the stored version is not `baseRevision`. */
export function deleteWorkflowDefinition(id: string, baseRevision: string | null): Promise<void> {
  return invoke("delete_workflow_definition", { id, baseRevision });
}
