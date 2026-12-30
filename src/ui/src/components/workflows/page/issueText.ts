// Why a definition cannot be used, in the reader's language.
import type { TFunction } from "i18next";
import {
  WORKFLOW_FORMAT_VERSION,
  type WorkflowDefinitionError,
} from "../../../types/workflowDefinitions";
import { nameOf, resultName } from "../map";
import { revealHidden } from "../../../utils/revealInvisible";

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

/** The fields a problem can be about, which have words of their own. */
export const FIELDS = ["title", "description", "max_rounds", "timeout_minutes"] as const;

export function issueText(
  t: TFunction<"workflows">,
  tMap: TFunction<"workflowMap">,
  err: WorkflowDefinitionError,
  /** What to call a step. */
  stepName: (id: string) => string = nameOf,
): string {
  const say = t as unknown as Loose;
  const known = (ISSUE_CODES as readonly string[]).includes(err.code);
  const name = (id: string | undefined) => (id ? stepName(id) : "-");
  const field = (id: string) =>
    (FIELDS as readonly string[]).includes(id) ? say(`issue.field.${id}`) : nameOf(id);
  const result = (id: string) =>
    id === "exhausted" ? tMap("result.exhausted") : id === "failed" ? tMap("result.fail") : resultName(tMap, id);
  let reason: string;
  if (!known) reason = say("issue.other");
  else {
    reason = say(err.code === "bad_text" && err.problem ? `issue.bad_text_${err.problem}` : `issue.${err.code}`, {
      ...err,
      found: revealHidden(err.found ?? "-"),
      expected: WORKFLOW_FORMAT_VERSION,
      start: err.start ? name(err.start) : "-",
      target: name(err.target),
      outcome: err.outcome ? result(err.outcome) : "-",
      field: err.field ? field(err.field) : "-",
      requires: name(err.requires),
      session: name(err.session),
      gate: name(err.gate),
      choose: revealHidden(err.choose ?? "-"),
      agent: err.agent ? nameOf(err.agent) : "-",
      steps: (err.steps ?? []).map((id) => stepName(id)).join(", "),
      agents: (err.agents ?? []).map(nameOf).join(", "),
    });
  }
  // What the reader of the file said is the only clue to where it broke.
  if (err.message) reason = say("issue.detail", { reason, detail: revealHidden(err.message) });
  // The `defaults` block reports itself as a step of that name.
  if (err.step === "defaults") return say("issue.in_defaults", { reason });
  return err.step ? say("issue.in_step", { step: stepName(err.step), reason }) : reason;
}
