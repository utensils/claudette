import type { StateCreator } from "zustand";
import { relayListReceivedDocs } from "../../services/tauri/relayDocuments";
import type { RelayReceivedDocument } from "../../types/relayDocuments";
import type { AppState } from "../useAppStore";

/** Which documents the library shows. */
export type DocumentsLibrarySource = "mine" | "received";

/**
 * Documents received through the relay ("Shared with me", D82). Kept apart
 * from the documents slice on purpose: a received id is never a document
 * id, never goes to a `document_*` command, the document pane, or an agent.
 * Not persisted.
 */
export interface ReceivedDocumentsSlice {
  receivedDocuments: RelayReceivedDocument[];
  /** Null until first read. */
  receivedDocumentsLoaded: boolean;
  /** A `RelayUiError` code from the last read, or null. */
  receivedDocumentsError: string | null;
  refreshReceivedDocuments: () => Promise<void>;
  /** Counts completed reads. An open received document reloads its detail
   *  whenever it moves, so its trust level is always the core's latest
   *  (a new or conflicting copy, a refusal, a key change, a comparison). */
  receivedDocumentsRevision: number;
  /** The received document open in the library, or null. */
  openReceivedId: string | null;
  setOpenReceivedId: (id: string | null) => void;
  documentsLibrarySource: DocumentsLibrarySource;
  setDocumentsLibrarySource: (source: DocumentsLibrarySource) => void;
}

/** A read that started before a later one must not overwrite it. */
let readSeq = 0;

export const createReceivedDocumentsSlice: StateCreator<
  AppState,
  [],
  [],
  ReceivedDocumentsSlice
> = (set, get) => ({
  receivedDocuments: [],
  receivedDocumentsLoaded: false,
  receivedDocumentsError: null,
  receivedDocumentsRevision: 0,
  refreshReceivedDocuments: async () => {
    const seq = ++readSeq;
    try {
      const docs = await relayListReceivedDocs();
      if (seq !== readSeq) return;
      const open = get().openReceivedId;
      set({
        receivedDocuments: docs,
        receivedDocumentsLoaded: true,
        receivedDocumentsError: null,
        receivedDocumentsRevision: get().receivedDocumentsRevision + 1,
        // A document deleted elsewhere closes.
        openReceivedId: open !== null && docs.some((d) => d.id === open) ? open : null,
      });
    } catch (e) {
      if (seq !== readSeq) return;
      const code =
        typeof e === "object" && e !== null && "code" in e && typeof e.code === "string"
          ? e.code
          : "other";
      set({ receivedDocumentsLoaded: true, receivedDocumentsError: code });
    }
  },
  openReceivedId: null,
  setOpenReceivedId: (id) => set({ openReceivedId: id }),
  documentsLibrarySource: "mine",
  setDocumentsLibrarySource: (source) =>
    set({ documentsLibrarySource: source, openReceivedId: null }),
});
