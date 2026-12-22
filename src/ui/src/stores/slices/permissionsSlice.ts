import type { StateCreator } from "zustand";
import type { AppState } from "../useAppStore";

/** `review` is read-only plus `gh`/`git` reads. The backend pins it for a
 *  workspace made to review a pull request; nobody can pick it. */
export type PermissionLevel = "readonly" | "standard" | "full" | "review";

export interface PermissionsSlice {
  permissionLevel: Record<string, PermissionLevel>;
  setPermissionLevel: (wsId: string, level: PermissionLevel) => void;
}

export const createPermissionsSlice: StateCreator<
  AppState,
  [],
  [],
  PermissionsSlice
> = (set) => ({
  permissionLevel: {},
  setPermissionLevel: (wsId, level) =>
    set((s) => ({
      permissionLevel: { ...s.permissionLevel, [wsId]: level },
    })),
});
