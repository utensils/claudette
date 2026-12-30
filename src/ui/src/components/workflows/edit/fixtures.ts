import type { WorkflowDefinition } from "../../../types/workflowDefinitions";

/** A definition that sets every field of `src/workflow/format.rs`. */
export const everyField = (): WorkflowDefinition => ({
  version: 1,
  id: "mine",
  title: "My flow",
  description: "Plans, builds, checks.",
  start: "plan",
  defaults: { failed: { retry: 2, then: "ask_owner" } },
  steps: {
    plan: {
      type: "agents",
      title: "Plan",
      stage: "in_flight",
      use: ["planner"],
      access: "read",
      report: "plan",
      wait: "all",
      on: { ready: "build" },
    },
    build: {
      type: "agents",
      title: "Build",
      stage: "in_flight",
      use: ["implementer"],
      access: "write",
      report: "worker",
      wait: "all",
      on: { completed: "check", blocked: "ask_owner" },
    },
    check: {
      type: "command",
      title: "Check",
      stage: "in_flight",
      run: ["make", "check", "T=a b"],
      needs_approval: false,
      timeout_minutes: 30,
      on: { passed: "review", failed: "fix" },
    },
    review: {
      type: "agents",
      title: "Review",
      stage: "in_review",
      choose: "lua:review-router",
      access: "read",
      report: "findings",
      wait: "all",
      combine: "findings",
      on: { clean: "approve", blocking: "fix" },
    },
    fix: {
      type: "agents",
      title: "Fix",
      stage: "in_flight",
      use: ["implementer"],
      access: "write",
      wait: "all",
      session: "build",
      max_rounds: 3,
      exhausted: "stopped",
      on: { completed: "check" },
    },
    approve: {
      type: "gate",
      title: "Approve",
      stage: "awaiting_approval",
      requires: ["check", "review"],
      on: { approve: "open", request_changes: "fix" },
    },
    open: {
      type: "scm",
      title: "Open",
      stage: "awaiting_approval",
      action: "create_pull_request",
      needs_approval: true,
      on: { created: "done" },
    },
    done: { type: "end", title: "Done", stage: "done" },
    stopped: { type: "end", title: "Stopped", stage: "backlog" },
  },
});

/** The same, with a field at every level that no version of the editor knows. */
export function withUnknownFields(): WorkflowDefinition {
  const def = everyField() as WorkflowDefinition & Record<string, unknown>;
  def.later = { kept: true };
  (def.defaults as unknown as Record<string, unknown>).later = 1;
  (def.defaults.failed as unknown as Record<string, unknown>).later = 2;
  for (const step of Object.values(def.steps)) (step as unknown as Record<string, unknown>).later = 3;
  return def;
}
