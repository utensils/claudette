import type { TFunction } from "i18next";
import type { RecipeIssue } from "../../../types/factory";
import type { PromptProblem } from "../../../types/factoryRecipe";

/** One localized line for a validation issue; an unknown kind still reads sensibly. */
export function recipeIssueText(issue: RecipeIssue, t: TFunction<"factory">): string {
  switch (issue.issue) {
    case "duplicate_role_id":
      return t("create.issue_duplicate_role_id", { role: issue.role });
    case "no_lead_role":
      return t("create.issue_no_lead_role");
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
