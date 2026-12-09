import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  DOCUMENT_CHANGED_EVENT,
  getDocument,
  listDocumentVersions,
} from "../../../services/tauri/documents";
import type {
  DocumentChangedPayload,
  DocumentRecord,
  DocumentVersion,
} from "../../../types/documents";

export type ReviewData =
  | { status: "loading" }
  | { status: "missing" }
  | { status: "error"; message: string }
  | { status: "ready"; record: DocumentRecord; versions: DocumentVersion[] };

/** The document and its versions, reloaded on every `document-changed`
 *  event for this document. The rail never gets a version from anywhere
 *  else: not from a restore's reply, not from a local guess. Replies that
 *  a newer reload overtook are dropped. */
export function useReviewData(documentId: string): {
  data: ReviewData;
  /** Reload now (after a failed write, to show what is true). */
  reload: () => Promise<void>;
} {
  const [data, setData] = useState<ReviewData>({ status: "loading" });
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    try {
      const [record, versions] = await Promise.all([
        getDocument(documentId),
        listDocumentVersions(documentId),
      ]);
      if (mine !== seq.current) return;
      setData({ status: "ready", record, versions });
    } catch (err) {
      if (mine !== seq.current) return;
      const message = err instanceof Error ? err.message : String(err);
      // The core's NotFound reads "No document with id ...".
      if (/no document with id/i.test(message)) {
        setData({ status: "missing" });
        return;
      }
      // A failed reload keeps what is on screen; only a first load errors.
      setData((prev) => (prev.status === "ready" ? prev : { status: "error", message }));
    }
  }, [documentId]);

  useEffect(() => {
    void reload();
  }, [reload]);

  useEffect(() => {
    let disposed = false;
    const listener = listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, (event) => {
      if (disposed || event.payload.document_id !== documentId) return;
      void reload();
    });
    return () => {
      disposed = true;
      void listener.then((unlisten) => unlisten());
    };
  }, [documentId, reload]);

  return { data, reload };
}
