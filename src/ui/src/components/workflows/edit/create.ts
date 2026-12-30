// New workflows and copies of old ones.
import {
  ASK_OWNER_TARGET,
  WORKFLOW_FORMAT_VERSION,
  type WorkflowDefinition,
} from "../../../types/workflowDefinitions";

/** The longest title a workflow may have (`text.rs`). */
export const MAX_TITLE_CHARS = 80;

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

/** A title for a copy of `base` that none of `taken` has. `say` words it, with
 *  a number from 2 on. */
export function copyTitle(
  base: string,
  taken: readonly string[],
  say: (title: string, n: number) => string,
): string {
  const used = new Set(taken.map((title) => title.trim().toLowerCase()));
  for (let n = 1; ; n += 1) {
    let stem = [...base];
    // Keep the whole within the limit by shortening what was copied.
    let title = say(stem.join(""), n);
    while ([...title].length > MAX_TITLE_CHARS && stem.length > 1) {
      stem = stem.slice(0, -1);
      title = say(stem.join("").trimEnd(), n);
    }
    if (!used.has(title.toLowerCase())) return title;
  }
}

/** Starter workflow definition for "New workflow". */
export function starterWorkflow(takenIds: readonly string[]): WorkflowDefinition {
  const taken = new Set(takenIds.map((id) => id.toLowerCase()));
  const id = taken.has("custom-review") ? uniqueWorkflowId("custom-review", takenIds) : "custom-review";
  return {
    version: WORKFLOW_FORMAT_VERSION,
    id,
    start: "review",
    defaults: { failed: { retry: 1, then: ASK_OWNER_TARGET } },
    steps: {
      review: {
        type: "agents",
        stage: "in_review",
        use: ["reviewer"],
        access: "read",
        report: "findings",
        wait: "all",
        combine: "findings",
        on: { clean: "done", blocking: "done" },
      },
      done: { type: "end", stage: "done" },
    },
  };
}
