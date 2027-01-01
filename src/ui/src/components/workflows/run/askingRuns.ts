import type { ActiveWorkflowRun } from "../../../types/workflowRuns";

/** Whether a workflow in the workspace waits for the owner's answer. */
export function runAsks(runs: readonly ActiveWorkflowRun[] | undefined, workspaceId: string): boolean {
  return !!runs?.some((r) => r.workspace_id === workspaceId && r.status === "needs_owner");
}
