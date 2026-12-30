// Why a definition cannot be used, in the reader's language.
import type { TFunction } from "i18next";
import {
  WORKFLOW_FORMAT_VERSION,
  type WorkflowDefinitionError,
} from "../../../types/workflowDefinitions";

/** The codes `DefinitionError` in `src/workflow/error.rs` sends that have their own words. */
export const ISSUE_CODES = [
  "malformed",
  "unknown_version",
  "missing_start",
  "unknown_step_type",
  "unknown_target",
  "unknown_outcome",
  "unlimited_loop",
  "no_way_to_end",
  "write_step_with_several_agents",
  "no_agents",
  "duplicate_agent",
  "use_and_choose",
  "bad_choose",
  "combine_without_findings",
  "unknown_session",
  "exhausted_without_limit",
  "limit_out_of_range",
  "bad_text",
  "nothing_to_run",
  "no_approve_outcome",
  "needs_approval_before_gate",
  "requirement_needs_approval",
  "unknown_requirement",
  "requirement_not_before",
  "requirement_always_stale",
  "approval_always_stale",
  "never_finishes",
  "empty_requires",
  "reserved_name",
] as const;

type Loose = (key: string, options?: Record<string, unknown>) => string;

export function issueText(t: TFunction<"workflows">, err: WorkflowDefinitionError): string {
  const say = t as unknown as Loose;
  const known = (ISSUE_CODES as readonly string[]).includes(err.code);
  let reason: string;
  if (!known) reason = err.message ?? say("issue.other", { code: err.code });
  else if (err.code === "bad_text" && err.problem) reason = say(`issue.bad_text_${err.problem}`, { ...err });
  else {
    reason = say(`issue.${err.code}`, {
      ...err,
      found: err.found ?? "-",
      expected: WORKFLOW_FORMAT_VERSION,
      steps: (err.steps ?? []).join(", "),
      agents: (err.agents ?? []).join(", "),
    });
    // What the reader of the file said is the only clue to where it broke.
    if (err.message) reason = say("issue.detail", { reason, detail: err.message });
  }
  return err.step ? say("issue.in_step", { step: err.step, reason }) : reason;
}
