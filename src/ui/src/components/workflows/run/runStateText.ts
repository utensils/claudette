/** The words for how a run and its steps stand, shared by the run page, the
 *  chat card and the lists. Namespace `workflowRun`. */
import type { TFunction } from "i18next";
import type { ActiveWorkflowRun, WorkflowRunDetail, WorkflowStepStatus } from "../../../types/workflowRuns";
import type { AgentStatusState } from "../../ui";

export type RunPhase =
  | "starting"
  | "working"
  /** Its turn in the workspace has not come. */
  | "waiting"
  | "needs_you"
  | "done"
  | "stopped"
  | "failed";

/** A run as any list or screen has it. An `ActiveWorkflowRun` fits, and so
 *  does a `WorkflowRunDetail`, which also says where an ended run got to. */
export type RunLike = Pick<ActiveWorkflowRun, "status" | "waiting_for"> &
  Partial<Pick<WorkflowRunDetail, "workflow" | "history">>;

/** The workflow ended itself at an end that is not "done", such as after the
 *  owner chose to stop. */
function endedShort(run: RunLike): boolean {
  const last = run.history?.[run.history.length - 1];
  const step = last && run.workflow?.definition.steps[last.step];
  return step?.type === "end" && step.stage !== "done";
}

export function runPhase(run: RunLike): RunPhase {
  switch (run.status) {
    case "pending":
      return "starting";
    case "running":
      return run.waiting_for === null ? "working" : "waiting";
    case "needs_owner":
      return "needs_you";
    case "done":
      return endedShort(run) ? "stopped" : "done";
    default:
      return run.status;
  }
}

export const RUN_PHASE_GLYPH: Record<RunPhase, AgentStatusState> = {
  starting: "running",
  working: "running",
  waiting: "idle",
  needs_you: "needs-you",
  done: "done",
  stopped: "stopped",
  failed: "stopped",
};

/** "Working", "Waiting for you", and so on. */
export function runPhaseName(t: TFunction<"workflowRun">, phase: RunPhase): string {
  return t(`phase.${phase}`);
}

/** "Done", "Found problems", "Not reached", and so on. */
export function stepStatusName(t: TFunction<"workflowRun">, status: WorkflowStepStatus): string {
  return t(`step.${status}`);
}
