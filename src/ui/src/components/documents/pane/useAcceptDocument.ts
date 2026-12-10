import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { acceptDocument, getDocument } from "../../../services/tauri/documents";
import { useAppStore } from "../../../stores/useAppStore";

/**
 * The viewer's Mark accepted. It sends the version on screen; the core
 * refuses when a newer one exists, and then the user is told and the pane
 * moves to the newer version instead of accepting anything. Both documents
 * of a supersede refresh through the `document-changed` events the accept
 * emits (viewer, library, any open pane); `onDone` also reloads this one now.
 */
export function useAcceptDocument(
  documentId: string,
  shown: number | null,
  onDone: () => void,
): { accept: () => void; accepting: boolean } {
  const { t } = useTranslation("documents");
  const addToast = useAppStore((s) => s.addToast);
  const openDocumentPane = useAppStore((s) => s.openDocumentPane);
  const [accepting, setAccepting] = useState(false);
  const busy = useRef(false);

  const accept = useCallback(() => {
    if (shown === null || busy.current) return;
    busy.current = true;
    setAccepting(true);
    void (async () => {
      try {
        await acceptDocument(documentId, shown);
        onDone();
      } catch (err) {
        console.warn("accept failed", err);
        // A newer version is the one failure with a specific answer.
        const fresh = await getDocument(documentId).catch(() => null);
        if (fresh !== null && fresh.current_version > shown) {
          addToast(t("lifecycle.accept_newer"));
          // Only while this document is still the one open in the pane: the
          // user may have closed it or moved on while the accept ran.
          const open = useAppStore.getState().documentPane;
          if (open !== null && open.documentId === documentId) {
            openDocumentPane(documentId, fresh.current_version, open.compareTo);
          }
        } else {
          addToast(t("lifecycle.accept_failed"));
        }
        onDone();
      } finally {
        busy.current = false;
        setAccepting(false);
      }
    })();
  }, [documentId, shown, onDone, addToast, openDocumentPane, t]);

  return { accept, accepting };
}
