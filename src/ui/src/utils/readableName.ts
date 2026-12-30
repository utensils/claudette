// The one rule for what people read where a workflow or step has no title.
// It lives only here: the Rust side names things by id.
import type { WorkflowDefinition, WorkflowStep } from "../types/workflowDefinitions";

/** `fix-findings` becomes "Fix findings". Empty for an id with no other characters than - and _. */
export function readableName(id: string): string {
  const [first = "", ...rest] = id.split(/[-_]+/).filter(Boolean).join(" ");
  return first.toUpperCase() + rest.join("");
}

export function workflowTitle(def: Pick<WorkflowDefinition, "id" | "title">): string {
  return def.title || readableName(def.id) || def.id;
}

/** `id` is the step's key in the workflow's `steps`. */
export function stepTitle(id: string, step: Pick<WorkflowStep, "title" | "type">): string {
  return step.title || readableName(id) || readableName(step.type);
}
