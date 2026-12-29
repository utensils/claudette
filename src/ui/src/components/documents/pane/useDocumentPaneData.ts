import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT, getDocument } from "../../../services/tauri/documents";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentPaneState } from "../../../stores/slices/uiSlice";
import type { DocumentChangedPayload, DocumentRecord } from "../../../types/documents";
import { planReload, planVersionChange, type PaneVersionState } from "./paneVersion";

export interface DocumentPaneData {
  record: DocumentRecord | null;
  /** The newest version known, from the record or a later event. */
  latest: number | null;
  /** The version on screen, or `null` until it is known. */
  shown: number | null;
  error: string | null;
  /** Reload the record (title, pin, archive, current version). */
  reload: () => Promise<void>;
}

/** Set the open pane's version without touching its workspace. */
export function setDocumentPaneVersion(documentId: string, version: number | null): void {
  useAppStore.setState((s) =>
    s.documentPane !== null &&
    s.documentPane.documentId === documentId &&
    s.documentPane.version !== version
      ? { documentPane: { ...s.documentPane, version } }
      : {},
  );
}

/**
 * The record for the open document, kept current by `document-changed`.
 * New versions follow `planVersionChange` and `planReload`: the pane moves
 * only on its first load or for a write from the chat session selected in
 * `workspaceId` while it shows the latest version; otherwise it stays put
 * and `latest` moves past `shown`.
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
  const heldRef = useRef<number | null>(null);
  const sessionId = useAppStore((s) =>
    workspaceId ? (s.selectedSessionIdByWorkspaceId[workspaceId] ?? null) : null,
  );
  const sessionIdRef = useRef(sessionId);
  useEffect(() => {
    sessionIdRef.current = sessionId;
  });

  /** Apply a plan to the store, the refs and the state. */
  const apply = useCallback(
    (from: PaneVersionState, next: PaneVersionState) => {
      if (next === from) return;
      heldRef.current = next.held;
      if (next.paneVersion !== from.paneVersion) {
        setDocumentPaneVersion(documentId, next.paneVersion);
      }
      if (next.latest !== latestRef.current) {
        latestRef.current = next.latest;
        setLatest(next.latest);
      }
    },
    [documentId],
  );

  const currentState = useCallback((): PaneVersionState | null => {
    const current = useAppStore.getState().documentPane;
    if (current === null || current.documentId !== documentId) return null;
    return { paneVersion: current.version, latest: latestRef.current, held: heldRef.current };
  }, [documentId]);

  const reload = useCallback((): Promise<void> => {
    const mine = ++seq.current;
    return getDocument(documentId).then(
      (doc) => {
        if (mine !== seq.current) return;
        setRecord(doc);
        setError(null);
        const state = currentState();
        if (state !== null) apply(state, planReload(state, doc.current_version));
      },
      (err: unknown) => {
        if (mine !== seq.current) return;
        setError(String(err));
      },
    );
  }, [documentId, apply, currentState]);

  useEffect(() => {
    setRecord(null);
    setLatest(null);
    setError(null);
    latestRef.current = null;
    heldRef.current = null;
    reload();
  }, [reload]);

  useEffect(() => {
    let disposed = false;
    const listener = listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, (event) => {
      if (disposed) return;
      const payload = event.payload;
      if (payload.document_id !== documentId) return;
      const state = currentState();
      if (state === null) return;
      apply(state, planVersionChange(state, payload, documentId, sessionIdRef.current));
      reload();
    });
    return () => {
      disposed = true;
      void listener.then((unlisten) => unlisten());
    };
  }, [documentId, reload, apply, currentState]);

  return { record, latest, shown: pane.version ?? latest, error, reload };
}
