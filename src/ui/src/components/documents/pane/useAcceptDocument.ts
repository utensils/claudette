import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { acceptDocument, getDocument } from "../../../services/tauri/documents";
import { setDocumentPaneVersion } from "./useDocumentPaneData";
import { useAppStore } from "../../../stores/useAppStore";

/**
 * The viewer's Mark accepted. It sends the version on screen; the core
 * refuses when a newer one exists, and then the user is told and the view
 * moves to the newer version instead of accepting anything. Both documents
 * of a supersede refresh through the `document-changed` events the accept
 * emits (viewer, library, any open pane); `onDone` also reloads this one now.
 */
export function useAcceptDocument(
  documentId: string,
  shown: number | null,
  /** Reload the record; the guard is held until it has landed. */
  onDone: () => Promise<void>,
  /** Move the view to the newer version. Must do nothing when it no longer
   *  shows this document. The pane's by default. */
  showVersion: (documentId: string, version: number) => void = setDocumentPaneVersion,
): { accept: () => void; accepting: boolean } {
  const { t } = useTranslation("documents");
  const addToast = useAppStore((s) => s.addToast);
  const [accepting, setAccepting] = useState(false);
  const busy = useRef(false);

  const accept = useCallback(() => {
    if (shown === null || busy.current) return;
    busy.current = true;
    setAccepting(true);
    void (async () => {
      try {
        await acceptDocument(documentId, shown);
        await onDone();
      } catch (err) {
        console.warn("accept failed", err);
        // A newer version is the one failure with a specific answer.
        const fresh = await getDocument(documentId).catch(() => null);
        if (fresh !== null && fresh.current_version > shown) {
          addToast(t("lifecycle.accept_newer"));
          // No-op unless this document is still the one on screen: the
          // user may have closed it or moved on while the accept ran.
          showVersion(documentId, fresh.current_version);
        } else {
          addToast(t("lifecycle.accept_failed"));
        }
        await onDone();
      } finally {
        busy.current = false;
        setAccepting(false);
      }
    })();
  }, [documentId, shown, onDone, showVersion, addToast, t]);

  return { accept, accepting };
}
