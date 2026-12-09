import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT } from "../services/tauri/documents";
import { useAppStore } from "../stores/useAppStore";
import type { DocumentChangedPayload } from "../types/documents";

/** Keeps the documents slice live: reads availability once, then refreshes
 *  the library list and counts on every `document-changed` event. Events
 *  that arrive close together share one refresh. One subscription, removed
 *  on unmount. Mounted once, by `AppLayout`. */
export function useDocumentsSync() {
  useEffect(() => {
    let disposed = false;
    void useAppStore.getState().loadDocumentsAvailability();
    const listener = listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, () => {
      if (!disposed) useAppStore.getState().scheduleDocumentsRefresh();
    });
    return () => {
      disposed = true;
      void listener.then((unlisten) => unlisten());
    };
  }, []);
}
