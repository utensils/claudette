import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT } from "../services/tauri/documents";
import { DOCUMENT_RECEIVED_EVENT } from "../services/tauri/relayDocuments";
import { useAppStore } from "../stores/useAppStore";
import type { DocumentChangedPayload } from "../types/documents";
import type { RelayDocumentReceived } from "../types/relayDocuments";
import i18n from "../i18n";
import { watchDocumentPaneWorkspace } from "../components/documents/pane/paneWorkspaceGuard";

/** Keeps the documents slice live: reads availability once, then refreshes
 *  the library list, counts and filter choices on every `document-changed`
 *  event, and "Shared with me" on every `document-received`. Events that arrive close together share one refresh. Also closes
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
    // "Shared with me" (D82): its own list, refreshed when one arrives. Read
    // once now (database only, never starts the relay) so the library knows
    // whether to offer it.
    void useAppStore.getState().refreshReceivedDocuments();
    const received = listen<RelayDocumentReceived>(DOCUMENT_RECEIVED_EVENT, (event) => {
      if (disposed) return;
      const store = useAppStore.getState();
      void store.refreshReceivedDocuments();
      if (event.payload.conflicting) store.addToast(i18n.t("documents:received.arrived_conflicting"));
      else if (event.payload.new) store.addToast(i18n.t("documents:received.arrived"));
    }).catch(() => null);
    const stopPaneGuard = watchDocumentPaneWorkspace();
    return () => {
      disposed = true;
      stopPaneGuard();
      listener.then((unlisten) => unlisten?.()).catch(() => {});
      received.then((unlisten) => unlisten?.()).catch(() => {});
    };
  }, []);
}
