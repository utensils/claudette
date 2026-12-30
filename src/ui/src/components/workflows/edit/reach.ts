// Which steps can run before a gate, and what an approval there rests on.
// Mirrors `before`, `reach` and `targets` in `src/workflow/graph.rs`.
import {
  ASK_OWNER_TARGET,
  type WorkflowDefinition,
  type WorkflowStep,
} from "../../../types/workflowDefinitions";
import { stepOf } from "./ops";

function targets(def: WorkflowDefinition, id: string): string[] {
  const step = stepOf(def, id);
  if (!step || step.type === "end") return [];
  const found = Object.values(step.on ?? {});
  if (step.type === "agents" && step.max_rounds != null) found.push(step.exhausted ?? ASK_OWNER_TARGET);
  if (step.type !== "gate") found.push(def.defaults?.failed?.then ?? ASK_OWNER_TARGET);
  return found.filter((to) => stepOf(def, to));
}

/** `from` and every step reachable from it, going no further than `gate`. */
function reach(def: WorkflowDefinition, from: readonly string[], gate: string): Set<string> {
  const found = new Set(from);
  // A set grows while it is walked, and the walk takes in what was added.
  for (const id of found) {
    if (id !== gate) for (const to of targets(def, id)) found.add(to);
  }
  return found;
}

/** The steps that can run on the way from the start to `gate`, earliest first. */
export function stepsBefore(def: WorkflowDefinition, gate: string): string[] {
  const start = stepOf(def, def.start) ? [def.start] : [];
  return [...reach(def, start, gate)].filter((id) => id !== gate && reach(def, targets(def, id), gate).has(gate));
}

/** A check or a review: its result can help a person approve. */
const isEvidence = (step: WorkflowStep) =>
  (step.type === "command" && step.needs_approval === false) ||
  (step.type === "agents" && step.report === "findings");

/** What `gate` rests on when it lists nothing. */
export const evidenceBefore = (def: WorkflowDefinition, gate: string): string[] =>
  stepsBefore(def, gate).filter((id) => isEvidence(def.steps[id]));
