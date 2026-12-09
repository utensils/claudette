import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT, getDocument } from "../../../services/tauri/documents";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentPaneState } from "../../../stores/slices/uiSlice";
import type { DocumentChangedPayload, DocumentRecord } from "../../../types/documents";
import { planVersionChange } from "./paneVersion";

export interface DocumentPaneData {
  record: DocumentRecord | null;
  /** The newest version known, from the record or a later event. */
  latest: number | null;
  /** The version on screen, or `null` until it is known. */
  shown: number | null;
  error: string | null;
  /** Reload the record (title, pin, archive, current version). */
  reload: () => void;
}

/**
 * The record for the open document, kept current by `document-changed`.
 * New versions follow `planVersionChange`: the pane moves only for a write
 * from the chat session selected in `workspaceId` while it shows the latest
 * version; otherwise it stays put and `latest` moves past `shown`.
 */
export function useDocumentPaneData(
  pane: DocumentPaneState,
  workspaceId: string | null,
): DocumentPaneData {
  const { documentId } = pane;
  const [record, setRecord] = useState<DocumentRecord | null>(null);
  const [latest, setLatest] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const seq = useRef(0);
  const latestRef = useRef<number | null>(null);
  const sessionId = useAppStore((s) =>
    workspaceId ? (s.selectedSessionIdByWorkspaceId[workspaceId] ?? null) : null,
  );
  const sessionIdRef = useRef(sessionId);
  useEffect(() => {
    latestRef.current = latest;
    sessionIdRef.current = sessionId;
  });

  const reload = useCallback(() => {
    const mine = ++seq.current;
    getDocument(documentId).then(
      (doc) => {
        if (mine !== seq.current) return;
        setRecord(doc);
        setError(null);
        setLatest((prev) => (prev === null ? doc.current_version : Math.max(prev, doc.current_version)));
      },
      (err: unknown) => {
        if (mine !== seq.current) return;
        setError(String(err));
      },
    );
  }, [documentId]);

  useEffect(() => {
    setRecord(null);
    setLatest(null);
    setError(null);
    reload();
  }, [reload]);

  useEffect(() => {
    let disposed = false;
    const listener = listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, (event) => {
      if (disposed) return;
      const payload = event.payload;
      if (payload.document_id !== documentId) return;
      const store = useAppStore.getState();
      const current = store.documentPane;
      if (current === null || current.documentId !== documentId) return;
      const next = planVersionChange(
        { paneVersion: current.version, latest: latestRef.current },
        payload,
        documentId,
        sessionIdRef.current,
      );
      if (next.paneVersion !== current.version) {
        store.openDocumentPane(documentId, next.paneVersion, current.compareTo);
      }
      if (next.latest !== latestRef.current) {
        latestRef.current = next.latest;
        setLatest(next.latest);
      }
      reload();
    });
    return () => {
      disposed = true;
      void listener.then((unlisten) => unlisten());
    };
  }, [documentId, reload]);

  return { record, latest, shown: pane.version ?? latest, error, reload };
}
