import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ActiveWorkflowRun,
  PreflightWorkflowInput,
  StartBotRunInput,
  StartedWorkflow,
  StartWorkflowInput,
  WorkflowCommandOutput,
  WorkflowPreflight,
  WorkflowRunDetail,
  WorkflowRunEnding,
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

/** Everything that speaks against the start. Changes nothing. */
export function preflightWorkflowRun(input: PreflightWorkflowInput): Promise<WorkflowPreflight> {
  return invoke("preflight_workflow_run", { input });
}

/** Start a workflow in a workspace, after every check of `preflightWorkflowRun`. */
export function startWorkflowRun(input: StartWorkflowInput): Promise<StartedWorkflow> {
  return invoke("start_workflow_run", { input });
}

/** Every workflow that is not over, in any workspace, oldest first. */
export function listActiveWorkflowRuns(): Promise<ActiveWorkflowRun[]> {
  return invoke("list_active_workflow_runs");
}

/** The workflows that this would stop, to ask the owner first. */
export function listWorkflowRunsEndedBy(ending: WorkflowRunEnding): Promise<ActiveWorkflowRun[]> {
  return invoke("list_workflow_runs_ended_by", { ending });
}

/**
 * Answer the question a run asks, with one of its `answers`. Wakes a workspace
 * that sleeps. Only some answers take a comment.
 */
export function answerWorkflowRun(
  runId: string,
  actionId: string,
  answer: string,
  comment?: string,
): Promise<WorkflowRunDetail> {
  return invoke("answer_workflow_run", { runId, actionId, answer, comment });
}

export function getWorkflowRun(runId: string): Promise<WorkflowRunDetail> {
  return invoke("get_workflow_run", { runId });
}

/** Everything kept of what a command printed, for one with `more_output`. */
export function getWorkflowCommandOutput(
  runId: string,
  actionId: string,
): Promise<WorkflowCommandOutput> {
  return invoke("get_workflow_command_output", { runId, actionId });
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
