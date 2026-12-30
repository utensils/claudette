import { useEffect, useState } from "react";
import { checkFactoryRecipePrompts, validateFactoryRecipe } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { Recipe, RecipeIssue } from "../../../types/factory";
import type { PromptProblem } from "../../../types/factoryRecipe";
import { blockingIssues } from "./recipeIssues";

export const VALIDATION_DEBOUNCE_MS = 300;

interface Settled {
  recipe: Recipe;
  issues: RecipeIssue[];
  problems: PromptProblem[];
  error: string | null;
}

export interface RecipeIssues {
  issues: RecipeIssue[];
  problems: PromptProblem[];
  /** The backend could not be asked; Save stays blocked. */
  error: string | null;
  /** The recipe changed since the issues shown were computed (or none yet). */
  pending: boolean;
  /** Nothing to fix and the answer is current. */
  ok: boolean;
}

/**
 * The backend's verdict on `recipe`: `validate_factory_recipe` plus the
 * unknown skill/command check for `repositoryId`, debounced. The answer to an
 * older recipe is never shown as current: `pending` is true until the answer
 * for this exact recipe object arrives, and a late answer for an older one is
 * dropped. `enabled: false` asks nothing and reports `ok`. `checkPrompts:
 * false` skips the skill/command check, for a recipe that belongs to no
 * repository (an app template). `loadedLua` is the Lua script the recipe was
 * opened or last loaded with: settings of a script that do nothing block only
 * when the script has been edited since.
 */
export function useRecipeIssues(
  recipe: Recipe,
  repositoryId: string | null,
  loadedLua: string | null | undefined,
  { enabled = true, checkPrompts = true }: { enabled?: boolean; checkPrompts?: boolean } = {},
): RecipeIssues {
  const scriptEdited = (recipe.workflow_lua ?? "") !== (loadedLua ?? "");
  const [settled, setSettled] = useState<Settled | null>(null);

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      Promise.all([
        validateFactoryRecipe(recipe, scriptEdited),
        checkPrompts ? checkFactoryRecipePrompts(recipe, repositoryId) : Promise.resolve([]),
      ])
        .then(([issues, problems]) => {
          if (!cancelled) setSettled({ recipe, issues, problems, error: null });
        })
        .catch((err) => {
          if (!cancelled)
            setSettled({ recipe, issues: [], problems: [], error: factoryErrorMessage(err) });
        });
    }, VALIDATION_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [recipe, repositoryId, scriptEdited, enabled, checkPrompts]);

  if (!enabled) return { issues: [], problems: [], error: null, pending: false, ok: true };
  const current = settled && settled.recipe === recipe ? settled : null;
  return {
    issues: settled?.issues ?? [],
    problems: settled?.problems ?? [],
    error: settled?.error ?? null,
    pending: !current,
    ok: !!current && !current.error && blockingIssues(current.issues).length === 0 && current.problems.length === 0,
  };
}
