// Mirrors the recipe editor commands in `src-tauri/src/commands/factory/recipes.rs`.
import type { Recipe } from "./factory";

/** An app-level recipe saved under a name. The first one is the default for new factories. */
export interface RecipeTemplate {
  name: string;
  recipe: Recipe;
}

/** What an agent in a role would be sent for a sample task. */
export interface PromptPreview {
  text: string;
  /** `{{names}}` that are not variables; they stay as written in `text`. */
  unknown_vars: string[];
}

export type PromptField = "prompt" | "merge";

/** A skill or command a prompt names that the repository cannot supply (D15). */
export interface PromptProblem {
  role: string;
  field: PromptField;
  issue: "unknown_skill" | "unknown_command";
  name: string;
}
