import { useEffect, useId } from "react";
import { useAppStore } from "../stores/useAppStore";

/** Tell the app that an editor has changes that are lost when it goes away, so
 *  that quitting asks and an update waits. */
export function useUnsavedEditor(unsaved: boolean) {
  const id = useId();
  useEffect(() => {
    useAppStore.getState().setEditorUnsaved(id, unsaved);
    return () => useAppStore.getState().setEditorUnsaved(id, false);
  }, [id, unsaved]);
}
