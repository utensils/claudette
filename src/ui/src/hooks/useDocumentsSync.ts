import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT } from "../services/tauri/documents";
import { useAppStore } from "../stores/useAppStore";
import type { DocumentChangedPayload } from "../types/documents";
import { watchDocumentPaneWorkspace } from "../components/documents/pane/paneWorkspaceGuard";

/** Keeps the documents slice live: reads availability once, then refreshes
 *  the library list, counts and filter choices on every `document-changed`
 *  event. Events that arrive close together share one refresh. Also closes
 *  the document pane when its workspace goes away. One subscription each,
 *  removed on unmount. Mounted once, by `AppLayout`. */
export function useDocumentsSync() {
  useEffect(() => {
    let disposed = false;
    void useAppStore.getState().loadDocumentsAvailability();
    // `listen` can reject (no event bridge); the library just stops live-updating.
    const listener = listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, () => {
      if (disposed) return;
      const store = useAppStore.getState();
      store.scheduleDocumentsRefresh();
      void store.refreshDocumentsFacets();
    }).catch(() => null);
    const stopPaneGuard = watchDocumentPaneWorkspace();
    return () => {
      disposed = true;
      stopPaneGuard();
      listener.then((unlisten) => unlisten?.()).catch(() => {});
    };
  }, []);
}
