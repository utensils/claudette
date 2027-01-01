import type { ComponentPropsWithoutRef } from "react";
import { useAppStore } from "../../../stores/useAppStore";

type DocumentLinkProps = ComponentPropsWithoutRef<"a"> & {
  documentId: string;
  version: number;
};

/** Keep the URL copyable, but display the document only in a sandboxed viewer. */
export function DocumentLink({ documentId, version, ...props }: DocumentLinkProps) {
  return (
    <a
      {...props}
      onAuxClick={(event) => event.preventDefault()}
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
