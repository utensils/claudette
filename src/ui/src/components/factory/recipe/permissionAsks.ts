// Pure helpers for the recipe's "Permission asks" setting: who decides a
// member's questions and a reviewer's refused commands. The backend leaves
// both fields out of the recipe JSON at their defaults, so these helpers do
// too: choosing "owner" again gives back a recipe equal to the original.
import type { PermissionAsks, Recipe } from "../../../types/factory";

/** The recipe's setting; absent or unknown reads as `owner`, as the backend does. */
export function permissionAsksOf(recipe: Recipe): PermissionAsks {
  return recipe.permission_asks === "lead" ? "lead" : "owner";
}

/** The recipe with the setting changed. `owner` removes the key. */
export function withPermissionAsks(recipe: Recipe, value: PermissionAsks): Recipe {
  const { permission_asks: _drop, ...rest } = recipe;
  return value === "lead" ? { ...rest, permission_asks: "lead" } : rest;
}

/** The commands as typed: one per line. */
export function commandsText(recipe: Recipe): string {
  return (recipe.lead_allowable_commands ?? []).join("\n");
}

/** The commands in typed text: trimmed lines, blanks dropped. */
export function parseCommands(text: string): string[] {
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
}

/** The recipe with the commands changed. An empty list removes the key. */
export function withLeadCommands(recipe: Recipe, commands: readonly string[]): Recipe {
  const { lead_allowable_commands: _drop, ...rest } = recipe;
  return commands.length > 0 ? { ...rest, lead_allowable_commands: [...commands] } : rest;
}
