import { useAppStore } from "../../../stores/useAppStore";

/**
 * Close the document pane when the workspace it was opened in no longer
 * exists (deleted, its repository removed, or a remote disconnected).
 * Returns the unsubscribe function.
 */
export function watchDocumentPaneWorkspace(): () => void {
  const check = () => {
    const s = useAppStore.getState();
    const owner = s.documentPaneWorkspaceId;
    if (s.documentPane === null || owner === null) return;
    if (!s.workspaces.some((w) => w.id === owner)) s.closeDocumentPane();
  };
  check();
  return useAppStore.subscribe((state, prev) => {
    if (
      state.workspaces !== prev.workspaces ||
      state.documentPaneWorkspaceId !== prev.documentPaneWorkspaceId
    ) {
      check();
    }
  });
}
