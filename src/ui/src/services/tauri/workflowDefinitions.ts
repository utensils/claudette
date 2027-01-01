import { invoke } from "@tauri-apps/api/core";
import type {
  CommandApproval,
  ListedWorkflow,
  WorkflowDefinition,
  WorkflowDefinitionError,
  WorkflowList,
  WorkflowSource,
  WorkflowStartedFrom,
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

/** Saves what the owner typed. Its commands count as approved if `startedFrom` allows it. */
export function createWorkflowDefinition(
  definition: WorkflowDefinition,
  startedFrom: WorkflowStartedFrom | null,
): Promise<WorkflowDefinition> {
  return invoke("create_workflow_definition", { definition, startedFrom });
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

/** The commands a workflow runs as they are now, to show before approving them. */
export function getWorkflowCommands(
  source: WorkflowSource,
  id: string,
  repositoryId: string | null,
): Promise<CommandApproval> {
  return invoke("get_workflow_commands", { source, id, repositoryId });
}

/** Rejects with the code `commands_changed` unless the commands are still those `fingerprint` names. */
export function approveWorkflowCommands(
  source: WorkflowSource,
  id: string,
  repositoryId: string | null,
  fingerprint: string,
): Promise<CommandApproval> {
  return invoke("approve_workflow_commands", { source, id, repositoryId, fingerprint });
}

/** Does nothing when there is no approval. A run that has begun goes on. */
export function revokeWorkflowCommandsApproval(
  source: WorkflowSource,
  id: string,
  repositoryId: string | null,
): Promise<void> {
  return invoke("revoke_workflow_commands_approval", { source, id, repositoryId });
}
