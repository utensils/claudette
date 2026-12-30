// Which recipe issues block saving. Pure and import-light: the validation hook reads it.
import type { RecipeIssue } from "../../../types/factory";

/** Issues that leave the recipe usable (`RecipeIssue::is_warning`): shown as warnings, never blocking Save. */
export function isWarningIssue(issue: RecipeIssue): boolean {
  return (
    issue.issue === "unknown_key" ||
    issue.issue === "review_overrides_recipe" ||
    issue.issue === "fix_without_loop" ||
    issue.issue === "command_prompt_not_native" ||
    (issue.issue === "workflow_lua_unused" && !issue.script_edited)
  );
}

/** The issues that make a recipe invalid. */
export function blockingIssues(issues: readonly RecipeIssue[]): RecipeIssue[] {
  return issues.filter((i) => !isWarningIssue(i));
}
