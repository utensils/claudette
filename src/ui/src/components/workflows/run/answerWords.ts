// What people read for the answers to a run's question. The chat card and the
// run page both use it, so a button says the same in both places.
import type { TFunction } from "i18next";
import type { WorkflowDefinition, WorkflowStep } from "../../../types/workflowDefinitions";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";

const KNOWN = ["approve", "revise", "request_changes", "one_more", "accept", "stop", "retry"] as const;
type Known = (typeof KNOWN)[number];

const isKnown = (answer: string): answer is Known => (KNOWN as readonly string[]).includes(answer);

/** The step an answer at the gate `stepId` leads to. Undefined at a question
 *  that is no gate's, such as after a failure. */
function target(
  definition: WorkflowDefinition | undefined,
  stepId: string | null,
  answer: string,
): WorkflowStep | undefined {
  const step = stepId === null ? undefined : definition?.steps[stepId];
  return step?.type === "gate" ? definition?.steps[step.on[answer] ?? ""] : undefined;
}

export interface AnswerHints {
  definition?: WorkflowDefinition;
  /** The run's `current_step`. */
  stepId?: string | null;
  /** The gate shows `missing` steps: `approve` then runs them, and approves nothing. */
  missing?: boolean;
}

/** An answer a workflow made up reads as its name does. */
export function answerWord(t: TFunction<"workflows">, answer: string, hints: AnswerHints = {}): string {
  if (answer === "approve" && hints.missing) return t("answers.run_missing");
  const next = target(hints.definition, hints.stepId ?? null, answer);
  if (answer === "approve" && next?.type === "scm" && next.action === "create_pull_request") {
    return t("answers.approve_and_open_pr");
  }
  // Nothing to call a plan where the step that does it again writes none.
  if (answer === "revise" && next && !(next.type === "agents" && next.report === "plan")) {
    return t("answers.request_changes");
  }
  if (isKnown(answer)) return t(`answers.${answer}`);
  return revealHidden(readableName(answer) || answer);
}

/** Answers that go on without anything to say about them. */
const PLAIN = new Set(["approve", "accept", "one_more", "retry", "stop"]);

/** Whether to ask what to change before sending: the answer has bots work again. */
export function answerNeedsText(
  definition: WorkflowDefinition | undefined,
  stepId: string | null,
  answer: string,
): boolean {
  return !PLAIN.has(answer) && target(definition, stepId, answer)?.type === "agents";
}
