import { STOP_RULES, type ReviewLoop } from "../../../types/factory";

/**
 * A loop to start the editor from when neither the task's rounds nor the
 * recipe name one. It matches the recipe editor's own default
 * (`defaultReviewLoop` in `recipe/recipeModel.ts`, which this file does not
 * import: that module pulls in the model registry and the app's i18n setup).
 */
export function startingLoop(): ReviewLoop {
  return {
    auto_rounds: 1,
    then: "ask",
    blocking: ["P0", "P1"],
    rereview: "delta",
    stop_early: [...STOP_RULES],
    fix: "same_session",
    applies_to: "every_task",
  };
}
