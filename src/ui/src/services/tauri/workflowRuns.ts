import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  StartBotRunInput,
  WorkflowRunDetail,
  WorkflowRunUpdated,
  WorkspaceEditor,
  WorkspaceTurnChanged,
} from "../../types/workflowRuns";

// Runs live on this machine, so none of these are routed to a paired server.
// All reject with `{ code, message }`.

/**
 * Start bots about one message. A rejection means nothing was saved; once it
 * resolves the bots are on their way, whatever a later read says.
 */
export function startBotRun(input: StartBotRunInput): Promise<{ run_id: string }> {
  return invoke("start_bot_run", { input });
}

export function stopWorkflowRun(runId: string): Promise<WorkflowRunDetail> {
  return invoke("stop_workflow_run", { runId });
}

/** Answer the question a run asks: `retry` or `stop`. */
export function answerWorkflowRun(
  runId: string,
  actionId: string,
  answer: string,
): Promise<WorkflowRunDetail> {
  return invoke("answer_workflow_run", { runId, actionId, answer });
}

export function getWorkflowRun(runId: string): Promise<WorkflowRunDetail> {
  return invoke("get_workflow_run", { runId });
}

export function listWorkflowRuns(workspaceId: string): Promise<WorkflowRunDetail[]> {
  return invoke("list_workflow_runs", { workspaceId });
}

export function onWorkflowRunUpdated(
  handler: (update: WorkflowRunUpdated) => void,
): Promise<UnlistenFn> {
  return listen<WorkflowRunUpdated>("workflow-run-updated", (event) => handler(event.payload));
}

export function getWorkspaceTurn(workspaceId: string): Promise<WorkspaceEditor | null> {
  return invoke("get_workspace_turn", { workspaceId });
}

export function onWorkspaceTurnChanged(
  handler: (change: WorkspaceTurnChanged) => void,
): Promise<UnlistenFn> {
  return listen<WorkspaceTurnChanged>("workspace-turn-changed", (event) => handler(event.payload));
}
