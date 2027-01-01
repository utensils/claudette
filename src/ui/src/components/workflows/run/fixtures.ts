import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import type {
  WorkflowRunDetail,
  WorkflowStepState,
  WorkflowStepStatus,
  WorkflowStepVisit,
  WorkflowVisitCommand,
} from "../../../types/workflowRuns";
import { run, runAgent } from "../../chat/bots/fixtures";

export const AT = "2026-12-22T10:00:00.000Z";
export const LATER = "2026-12-22T10:04:00.000Z";

/** Plan, approve it, build, check, fix up to three times, approve, open a PR. */
export const DEFINITION: WorkflowDefinition = {
  version: 1,
  id: "mine",
  title: "Ship it",
  start: "plan",
  defaults: { failed: { retry: 1, then: "ask_owner" } },
  steps: {
    plan: { type: "agents", title: "Plan", stage: "in_flight", use: ["planner"], report: "plan", on: { ready: "approve_plan" } },
    approve_plan: { type: "gate", title: "Approve the plan", stage: "in_flight", on: { approve: "build", revise: "plan" } },
    build: { type: "agents", title: "Build it", stage: "in_flight", use: ["builder"], access: "write", on: { completed: "checks" } },
    checks: { type: "command", title: "Run checks", stage: "in_flight", run: ["make", "check"], needs_approval: false, on: { passed: "approve", failed: "fix" } },
    fix: { type: "agents", title: "Fix the problems", stage: "in_flight", use: ["builder"], access: "write", max_rounds: 3, exhausted: "ask_rounds", on: { completed: "checks" } },
    ask_rounds: { type: "gate", title: "Decide how to go on", stage: "in_review", on: { one_more: "fix", accept: "approve", stop: "stopped" } },
    approve: { type: "gate", title: "Approve the change", stage: "awaiting_approval", on: { approve: "open_pr", request_changes: "fix" } },
    open_pr: { type: "scm", title: "Open a pull request", stage: "awaiting_approval", action: "create_pull_request", needs_approval: true, on: { created: "done" } },
    done: { type: "end", title: "Done", stage: "done" },
    stopped: { type: "end", title: "Stopped", stage: "backlog" },
  },
};

export function visit(n: number, step: string, over: Partial<WorkflowStepVisit> = {}): WorkflowStepVisit {
  return {
    visit: n,
    step,
    kind: "step",
    round: 1,
    status: "done",
    outcome: null,
    commit: null,
    started_at: AT,
    finished_at: LATER,
    problem: null,
    shown: null,
    command: null,
    pull_request: null,
    next: null,
    counted: true,
    combined: null,
    ...over,
  };
}

export function stepState(step: string, status: WorkflowStepStatus, over: Partial<WorkflowStepState> = {}): WorkflowStepState {
  return {
    step,
    status,
    round: status === "not_reached" ? 0 : 1,
    outcome: null,
    commit: null,
    started_at: null,
    finished_at: null,
    rounds: null,
    ...over,
  };
}

/** Every step of the definition, reached ones taken from `over`. */
export function stepStates(over: Record<string, Partial<WorkflowStepState> & { status: WorkflowStepStatus }>): WorkflowStepState[] {
  return Object.keys(DEFINITION.steps).map((id) =>
    stepState(id, over[id]?.status ?? "not_reached", over[id]),
  );
}

export const PLAN = "Write the file, then <img src=x onerror=alert(1)> test it.";

/** A run at the gate that approves its plan. */
export function atPlanGate(over: Partial<WorkflowRunDetail> = {}): WorkflowRunDetail {
  return run({
    status: "needs_owner",
    message: "Add a CSV export.",
    workflow: { source: "app", id: "mine", title: "Ship it", definition: DEFINITION },
    current_step: "approve_plan",
    agents: [
      runAgent("planner", { step: "plan", status: "finished", report: { plan: PLAN }, finished_at: LATER }),
    ],
    question: { action_id: "2/approve_plan/gate/1", answers: ["approve", "revise"], problem: null },
    steps: stepStates({ plan: { status: "done" }, approve_plan: { status: "needs_owner" } }),
    asks_before_push: true,
    history: [
      visit(1, "plan", { outcome: "ready", next: "approve_plan" }),
      visit(2, "approve_plan", {
        status: "needs_owner",
        finished_at: null,
        shown: { plan: PLAN, results: [], missing: [] },
      }),
    ],
    ...over,
  });
}

/** What a command step's visit says of its command. By default it failed. */
export function command(over: Partial<WorkflowVisitCommand> = {}): WorkflowVisitCommand {
  return {
    outcome: { type: "failed", exit_code: 2 },
    output: { text: "1 test failed", dropped_bytes: 0 },
    duration_ms: 65_000,
    still_running: false,
    changed_files: null,
    changed_branch: null,
    more_output: false,
    action_id: "3/checks/run/1",
    ...over,
  };
}
