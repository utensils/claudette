import type { Recipe, RecipeIssue } from "../../../types/factory";
import type { PromptProblem } from "../../../types/factoryRecipe";
import { RecipeEditor } from "./RecipeEditor";
import { RecipeTemplatesBar } from "./RecipeTemplatesBar";

interface RecipeCustomizerProps {
  recipe: Recipe;
  onChange: (next: Recipe) => void;
  /** Replace the recipe with a template or the default. */
  onLoad: (recipe: Recipe) => void;
  issues: readonly RecipeIssue[];
  problems: readonly PromptProblem[];
  repositoryId: string | null;
  canSaveTemplate: boolean;
  readOnly: boolean;
}

/** Templates bar and editor together, for a place that loads them on demand (the create-factory modal). */
export function RecipeCustomizer({
  recipe,
  onChange,
  onLoad,
  issues,
  problems,
  repositoryId,
  canSaveTemplate,
  readOnly,
}: RecipeCustomizerProps) {
  return (
    <>
      <RecipeTemplatesBar
        recipe={recipe}
        onApply={onLoad}
        canSaveTemplate={canSaveTemplate}
        readOnly={readOnly}
      />
      <RecipeEditor
        recipe={recipe}
        onChange={onChange}
        issues={issues}
        problems={problems}
        repositoryId={repositoryId}
        readOnly={readOnly}
      />
    </>
  );
}
