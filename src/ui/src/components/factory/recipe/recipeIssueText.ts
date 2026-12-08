import type { TFunction } from "i18next";
import { MAX_AUTO_ROUNDS } from "../../../types/factory";
import type { RecipeIssue } from "../../../types/factory";
import type { PromptProblem } from "../../../types/factoryRecipe";

/**
 * One localized line for a validation issue; an unknown kind still reads
 * sensibly. The review-loop issues read from the `factoryLoop` namespace
 * (`tLoop`); a caller that has none gets the generic "has a problem" line for them.
 */
export function recipeIssueText(
  issue: RecipeIssue,
  t: TFunction<"factory">,
  tLoop?: TFunction<"factoryLoop">,
): string {
  if (!tLoop && isLoopIssue(issue)) {
    return t("create.issue_unknown", { issue: issue.issue });
  }
  return textFor(issue, t, tLoop as TFunction<"factoryLoop">);
}

const LOOP_ISSUES = new Set<string>([
  "review_loop_on_non_review_role",
  "auto_rounds_out_of_range",
  "empty_blocking",
  "unknown_loop_value",
  "reviewer_prompt_on_non_review_role",
  "prompt_on_fallback_or_merge_agent",
  "unknown_reviewer_builtin",
  "unknown_reviewer_skill",
  "unknown_reviewer_command",
  "unknown_key",
  "review_overrides_recipe",
  "fix_without_loop",
  "unknown_agent_name",
  "command_without_agent",
  "nothing_understood",
  "command_prompt_not_native",
]);

const isLoopIssue = (issue: RecipeIssue) => LOOP_ISSUES.has(issue.issue);

function textFor(issue: RecipeIssue, t: TFunction<"factory">, tLoop: TFunction<"factoryLoop">): string {
  switch (issue.issue) {
    case "duplicate_role_id":
      return t("create.issue_duplicate_role_id", { role: issue.role });
    case "no_lead_role":
      return t("create.issue_no_lead_role");
    case "lead_command_over_ceiling":
      return t("create.issue_lead_command_over_ceiling", {
        index: issue.index + 1,
        command: issue.command,
        why: issue.why,
      });
    case "no_agents":
      return t("create.issue_no_agents", { role: issue.role });
    case "multiple_agents_on_non_review_role":
      return t("create.issue_multiple_agents_on_non_review_role", {
        role: issue.role,
        count: issue.count,
      });
    case "missing_merge":
      return t("create.issue_missing_merge", { role: issue.role });
    case "unknown_permission":
      return t("create.issue_unknown_permission", {
        role: issue.role,
        permission: issue.permission,
      });
    case "lead_permission_not_full":
      return t("create.issue_lead_permission_not_full", { role: issue.role });
    case "unknown_builtin":
      return t("create.issue_unknown_builtin", { role: issue.role, name: issue.name });
    case "zero_timeout":
      return t("create.issue_zero_timeout", { role: issue.role });
    case "review_loop_on_non_review_role":
      return tLoop("issue.review_loop_on_non_review_role", { role: issue.role });
    case "auto_rounds_out_of_range":
      return tLoop("issue.auto_rounds_out_of_range", {
        role: issue.role,
        value: issue.value,
        max: MAX_AUTO_ROUNDS,
      });
    case "empty_blocking":
      return tLoop("issue.empty_blocking", { role: issue.role });
    case "unknown_loop_value":
      return tLoop("issue.unknown_loop_value", {
        role: issue.role,
        field: issue.field,
        value: issue.value,
      });
    case "reviewer_prompt_on_non_review_role":
      return tLoop("issue.reviewer_prompt_on_non_review_role", { role: issue.role });
    case "prompt_on_fallback_or_merge_agent":
      return tLoop("issue.prompt_on_fallback_or_merge_agent", { role: issue.role });
    case "unknown_reviewer_builtin":
      return tLoop("issue.unknown_reviewer_builtin", {
        role: issue.role,
        n: issue.reviewer + 1,
        name: issue.name,
      });
    case "unknown_reviewer_skill":
      return tLoop("issue.unknown_reviewer_skill", {
        role: issue.role,
        n: issue.reviewer + 1,
        name: issue.name,
      });
    case "unknown_reviewer_command":
      return tLoop("issue.unknown_reviewer_command", {
        role: issue.role,
        n: issue.reviewer + 1,
        name: issue.name,
      });
    case "unknown_key":
      return tLoop("issue.unknown_key", { path: issue.path, key: issue.key });
    case "review_overrides_recipe":
      return tLoop("issue.review_overrides_recipe", { fields: issue.fields.join(", ") });
    case "fix_without_loop":
      return tLoop("issue.fix_without_loop");
    case "unknown_agent_name":
      return tLoop("issue.unknown_agent_name", { name: issue.name });
    case "command_without_agent":
      return tLoop("issue.command_without_agent", { name: issue.name });
    case "nothing_understood":
      return tLoop("issue.nothing_understood");
    case "command_prompt_not_native":
      return issue.reviewer === undefined
        ? tLoop("issue.command_prompt_not_native_merge", { role: issue.role, name: issue.name })
        : tLoop("issue.command_prompt_not_native", {
            role: issue.role,
            n: issue.reviewer + 1,
            name: issue.name,
          });
    default:
      return t("create.issue_unknown", {
        issue: String((issue as { issue?: unknown }).issue ?? ""),
      });
  }
}

/** One localized line for an unknown skill or command a prompt names (D15). */
export function promptProblemText(problem: PromptProblem, t: TFunction<"factoryRecipe">): string {
  return t(
    problem.issue === "unknown_skill" ? "problem_unknown_skill" : "problem_unknown_command",
    { role: problem.role, name: problem.name },
  );
}
