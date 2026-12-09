import type { AgentStatusState } from "../../../utils/agentStatusState";
import type { FactoryStatus, RunStatus, RunSummary, TaskStage, TaskSummary } from "../../../types/factory";

/** The glyph states the factory screens draw (`plan` is not used here). */
export type FactoryAgentState = Exclude<AgentStatusState, "plan">;

/**
 * A run's glyph. A run waiting on a person is needs-you; a queued or running
 * run is running, including a silent one (the stall is shown beside the
 * glyph, not by changing it); a completed run is done; a failed, stopped or
 * timed-out one is stopped.
 */
export function runAgentState(run: Pick<RunSummary, "status">): FactoryAgentState {
  return statusState(run.status);
}

function statusState(status: RunStatus): FactoryAgentState {
  switch (status) {
    case "needs_attention":
      return "needs-you";
    case "queued":
    case "running":
      return "running";
    case "completed":
      return "done";
    case "failed":
    case "stopped":
    case "timed_out":
      return "stopped";
  }
}

/**
 * A task's glyph. Most urgent first: a run waiting on a person, or an
 * approval with a pending action, is needs-you; blocked is stopped; done is
 * done; a running run is running; everything else (backlog, or a stage with
 * nothing running) is idle. Optional fields may be absent from an older
 * backend.
 */
export function taskAgentState(
  task: Pick<TaskSummary, "blocked"> & Partial<Pick<TaskSummary, "pending_approval_action_id">>,
  stage: TaskStage,
  runs: readonly Pick<RunSummary, "status">[] = [],
): FactoryAgentState {
  if (runs.some((r) => r.status === "needs_attention")) return "needs-you";
  if (stage === "awaiting_approval" && task.pending_approval_action_id != null) return "needs-you";
  if (task.blocked) return "stopped";
  if (stage === "done") return "done";
  if (runs.some((r) => r.status === "running" || r.status === "queued")) return "running";
  return "idle";
}

/** The lead's glyph: held (the owner stopped it, or the budget did) is sleeping, else its run's state. */
export function leadAgentState(
  lead: { held?: boolean; run?: Pick<RunSummary, "status"> | null },
): FactoryAgentState {
  if (lead.held) return "sleeping";
  return lead.run ? runAgentState(lead.run) : "idle";
}

/** A factory's glyph: paused is sleeping; otherwise needs-you if anything waits on the owner, running if any run is, else idle (done once completed). */
export function factoryAgentState(
  status: FactoryStatus,
  runs: readonly Pick<RunSummary, "status">[] = [],
): FactoryAgentState {
  if (status === "paused") return "sleeping";
  if (status === "completed" || status === "archived") return "done";
  if (runs.some((r) => r.status === "needs_attention")) return "needs-you";
  if (runs.some((r) => r.status === "running" || r.status === "queued")) return "running";
  return "idle";
}
