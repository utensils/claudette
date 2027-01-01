import type { ReactNode } from "react";
import { useAppStore } from "../../../stores/useAppStore";

interface DocumentLinkProps {
  children?: ReactNode;
  className?: string;
  title?: string;
  documentId: string;
  version: number;
}

/** Only the sandboxed document frame may have a navigable document URL.
 * Use a native control for keyboard activation without exposing an href. */
export function DocumentLink({ documentId, version, ...props }: DocumentLinkProps) {
  return (
    <button
      type="button"
      role="link"
      {...props}
      onClick={(event) => {
        event.preventDefault();
        const state = useAppStore.getState();
        // The workspace pane isn't mounted in the top-level Chat view.
        if (state.claudetteChatOpen || state.claudetteChatDrawerOpen || !state.selectedWorkspaceId) {
          state.closeClaudetteChatDrawer();
          state.openDocuments();
          state.closeDocumentReviewPanel();
          state.openDocumentInLibrary(documentId, version);
        } else {
          state.openDocumentPane(documentId, version);
        }
      }}
    />
  );
}
