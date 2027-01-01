import type { StateCreator } from "zustand";
import type { AppState } from "../useAppStore";

/** The open editors with a Save button whose changes are not saved. Files keep
 *  theirs in `fileBuffers`. See `hasUnsavedWork`. */
export interface UnsavedEditorsSlice {
  unsavedEditors: string[];
  setEditorUnsaved: (id: string, unsaved: boolean) => void;
}

export const createUnsavedEditorsSlice: StateCreator<AppState, [], [], UnsavedEditorsSlice> = (
  set,
) => ({
  unsavedEditors: [],
  setEditorUnsaved: (id, unsaved) =>
    set((s) => {
      if (s.unsavedEditors.includes(id) === unsaved) return s;
      const others = s.unsavedEditors.filter((other) => other !== id);
      return { unsavedEditors: unsaved ? [...others, id] : others };
    }),
});
