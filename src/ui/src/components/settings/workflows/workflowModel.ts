// Pure helpers for viewing and editing multi-step workflow definitions.
import {
  ASK_OWNER_TARGET,
  WORKFLOW_FORMAT_VERSION,
  type WorkflowDefinition,
  type WorkflowDefinitionError,
  type WorkflowStep,
} from "../../../types/workflowDefinitions";

export const STEP_TYPES = ["agents", "gate", "command", "scm", "end"] as const;
export type StepType = (typeof STEP_TYPES)[number];

/** Order step names starting from `def.start` via BFS, then any remaining steps alphabetically. */
export function orderedStepNames(def: WorkflowDefinition): string[] {
  const names = Object.keys(def.steps);
  const visited = new Set<string>();
  const ordered: string[] = [];
  const queue: string[] = [];

  if (def.start && def.steps[def.start]) {
    queue.push(def.start);
    visited.add(def.start);
  }

  while (queue.length > 0) {
    const current = queue.shift();
    if (!current) break;
    ordered.push(current);
    const step = def.steps[current];
    if (!step) continue;
    const targets: string[] = [];
    if ("on" in step && step.on) {
      targets.push(...Object.values(step.on));
    }
    if (step.type === "agents" && step.exhausted) {
      targets.push(step.exhausted);
    }
    for (const target of targets) {
      if (target && target !== ASK_OWNER_TARGET && def.steps[target] && !visited.has(target)) {
        visited.add(target);
        queue.push(target);
      }
    }
  }

  const remaining = names.filter((n) => !visited.has(n)).sort();
  return [...ordered, ...remaining];
}

/** Generate a unique workflow id from `base` avoiding `taken` (case-insensitive). */
export function uniqueWorkflowId(base: string, taken: readonly string[]): string {
  const lower = new Set(taken.map((id) => id.trim().toLowerCase()));
  const root =
    base
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9._-]+/g, "-")
      .replace(/^[^a-z0-9]+/, "") || "workflow";
  const copy = `${root}-copy`;
  if (!lower.has(copy)) return copy;
  for (let n = 2; ; n += 1) {
    const candidate = `${copy}-${n}`;
    if (!lower.has(candidate)) return candidate;
  }
}

/** Starter workflow definition for "New workflow". */
export function starterWorkflow(takenIds: readonly string[]): WorkflowDefinition {
  const id = uniqueWorkflowId("custom-review", takenIds).replace(/-copy$/, "");
  const finalId = takenIds.some((t) => t.toLowerCase() === id.toLowerCase())
    ? uniqueWorkflowId("custom-review", takenIds)
    : id;
  return {
    version: WORKFLOW_FORMAT_VERSION,
    id: finalId,
    start: "review",
    defaults: {
      failed: {
        retry: 1,
        then: ASK_OWNER_TARGET,
      },
    },
    steps: {
      review: {
        type: "agents",
        stage: "in_review",
        use: ["reviewer"],
        access: "read",
        report: "findings",
        wait: "all",
        combine: "findings",
        on: {
          clean: "done",
          blocking: "done",
        },
      },
      done: {
        type: "end",
        stage: "done",
      },
    },
  };
}

/** Build a new blank step of `type`. */
export function defaultStepForType(type: StepType): WorkflowStep {
  switch (type) {
    case "agents":
      return {
        type: "agents",
        stage: "in_flight",
        use: ["reviewer"],
        access: "read",
        report: "text",
        wait: "all",
        on: { answered: "done" },
      };
    case "gate":
      return {
        type: "gate",
        stage: "awaiting_approval",
        on: { approve: "done" },
      };
    case "command":
      return {
        type: "command",
        stage: "in_flight",
        run: ["make", "check"],
        needs_approval: false,
        on: { passed: "done", failed: ASK_OWNER_TARGET },
      };
    case "scm":
      return {
        type: "scm",
        stage: "awaiting_approval",
        action: "create_pull_request",
        needs_approval: true,
        on: { created: "done" },
      };
    case "end":
      return {
        type: "end",
        stage: "done",
      };
  }
}

/** Short human-readable summary of a single step's action. */
export function stepSummary(step: WorkflowStep): string {
  switch (step.type) {
    case "agents":
      if (step.choose) return `choose ${step.choose}`;
      return (step.use ?? []).length > 0
        ? `bots: ${(step.use ?? []).map((b) => `@${b}`).join(", ")}`
        : "no bots";
    case "gate":
      return step.requires && step.requires.length > 0
        ? `requires: ${step.requires.join(", ")}`
        : "human gate";
    case "command":
      return step.run.length > 0 ? step.run.join(" ") : "(no command)";
    case "scm":
      return step.action || "(no action)";
    case "end":
      return `end (${step.stage})`;
  }
}

/** Format a backend `WorkflowDefinitionError` into readable text. */
export function formatWorkflowError(err: WorkflowDefinitionError): string {
  if (err.message) return err.message;
  const prefix = err.step ? `Step "${err.step}": ` : "";
  switch (err.code) {
    case "unknown_version":
      return `Unsupported version ${err.found ?? "none"} (expected ${WORKFLOW_FORMAT_VERSION})`;
    case "missing_start":
      return `Start step "${err.start ?? ""}" does not exist`;
    case "unknown_step_type":
      return `${prefix}unknown step type ${err.found ?? "none"}`;
    case "unknown_target":
      return `${prefix}outcome "${err.outcome ?? ""}" points to unknown step "${err.target ?? ""}"`;
    case "unknown_outcome":
      return `${prefix}unknown outcome "${err.outcome ?? ""}"`;
    case "unlimited_loop":
      return `Unlimited loop across steps: ${(err.steps ?? []).join(" -> ")}`;
    case "no_way_to_end":
      return `${prefix}no path reaches an end step`;
    case "write_step_with_several_agents":
      return `${prefix}write step cannot run multiple bots (${(err.agents ?? []).join(", ")})`;
    case "no_agents":
      return `${prefix}specify at least one bot in "use" or a plugin in "choose"`;
    case "duplicate_agent":
      return `${prefix}duplicate bot "${err.agent ?? ""}"`;
    case "use_and_choose":
      return `${prefix}cannot set both "use" and "choose"`;
    case "bad_choose":
      return `${prefix}"choose" must be formatted as "lua:<plugin>" (got "${err.choose ?? ""}")`;
    case "combine_without_findings":
      return `${prefix}"combine: findings" requires report "findings"`;
    case "unknown_session":
      return `${prefix}session "${err.session ?? ""}" must name an agents step`;
    case "exhausted_without_limit":
      return `${prefix}"exhausted" requires "max_rounds"`;
    case "limit_out_of_range":
      return `${prefix}${err.field ?? "limit"} (${err.value ?? ""}) must be between ${err.min ?? 0} and ${err.max ?? 0}`;
    case "bad_text": {
      const field = `${prefix}${err.field ?? "text"}`;
      if (err.problem === "blank") return `${field} is empty; leave it out instead`;
      if (err.problem === "too_long") return `${field} is longer than ${err.max ?? 0} characters`;
      return `${field} must be one line of plain text`;
    }
    case "nothing_to_run":
      return `${prefix}command or SCM action cannot be empty`;
    case "no_approve_outcome":
      return `${prefix}commit approval gate must include an "approve" outcome`;
    case "needs_approval_before_gate":
      return `${prefix}requires approval before passing an approval gate`;
    case "requirement_needs_approval":
      return `${prefix}required step "${err.requires ?? ""}" cannot itself need approval`;
    case "unknown_requirement":
      return `${prefix}unknown requirement "${err.requires ?? ""}"`;
    case "requirement_not_before":
      return `${prefix}required step "${err.requires ?? ""}" cannot run before this gate`;
    default:
      return `${prefix}${err.code.replace(/_/g, " ")}`;
  }
}

export function cloneWorkflow(def: WorkflowDefinition): WorkflowDefinition {
  return JSON.parse(JSON.stringify(def)) as WorkflowDefinition;
}
