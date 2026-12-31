import { sameRecipe } from "../components/factory/recipe/recipeModel";
import { isFileTabDirty } from "../stores/slices/fileTreeSlice";
import type { AppState } from "../stores/useAppStore";
import type { Factory } from "../types/factory";

/** Whether changes would be lost with this window: in an open editor, in a
 *  recipe draft kept for a factory that is out of view, or in the file tabs of
 *  a workspace that still has them. */
export function hasUnsavedWork(state: AppState): boolean {
  if (state.unsavedEditors.length > 0) return true;
  if (state.factories.some((factory) => hasRecipeDraft(state, factory))) return true;
  // The buffers of a workspace that is gone stay behind.
  return state.workspaces.some(
    (ws) =>
      ws.status === "Active" &&
      (state.fileTabsByWorkspace[ws.id] ?? []).some((path) => isFileTabDirty(state, ws.id, path)),
  );
}

function hasRecipeDraft(state: AppState, factory: Factory): boolean {
  const draft = state.recipeDrafts[factory.id];
  // An archived factory takes no changes any more.
  const status = state.statusByFactory[factory.id]?.status ?? factory.status;
  return !!draft && status !== "archived" && !sameRecipe(draft, factory.recipe);
}
