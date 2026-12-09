import { useEffect, useState } from "react";
import { getDocument } from "../../../services/tauri";
import type { DocumentRecord } from "../../../types/documents";

export type DocumentLookup =
  | { state: "loading" }
  | { state: "found"; record: DocumentRecord }
  /** Deleted, unreadable, or documents unavailable: the card goes quiet. */
  | { state: "missing" };

// One lookup per document id for the life of the window, shared by every
// card that shows it. A transcript can hold many cards for one document, and
// cards re-render on every stream delta; neither may cost a command call.
const lookups = new Map<string, Promise<DocumentLookup>>();
const settled = new Map<string, DocumentLookup>();

// `documents_get` rejects with `DocumentError`'s Display text. Only "not
// found" is final; any other failure (database busy, store not ready at
// boot) shows the quiet state now and is retried by the next card to mount.
const NOT_FOUND_PREFIX = "No document with id ";

function lookup(documentId: string): Promise<DocumentLookup> {
  let pending = lookups.get(documentId);
  if (!pending) {
    pending = getDocument(documentId).then(
      (record): DocumentLookup => {
        const result: DocumentLookup = { state: "found", record };
        settled.set(documentId, result);
        return result;
      },
      (err: unknown): DocumentLookup => {
        const result: DocumentLookup = { state: "missing" };
        if (String(err).startsWith(NOT_FOUND_PREFIX)) settled.set(documentId, result);
        else lookups.delete(documentId);
        return result;
      },
    );
    lookups.set(documentId, pending);
  }
  return pending;
}

/** The stored record for a card, looked up lazily and at most once per id.
 *  `null` id (no document yet) stays `loading` without a call. */
export function useDocumentRecord(documentId: string | null): DocumentLookup {
  const [result, setResult] = useState<DocumentLookup>(
    () => (documentId && settled.get(documentId)) || { state: "loading" },
  );
  useEffect(() => {
    if (!documentId) return;
    const known = settled.get(documentId);
    if (known) {
      setResult(known);
      return;
    }
    let cancelled = false;
    void lookup(documentId).then((next) => {
      if (!cancelled) setResult(next);
    });
    return () => {
      cancelled = true;
    };
  }, [documentId]);
  return documentId ? result : { state: "loading" };
}

/** Forget every lookup (tests). */
export function resetDocumentLookups(): void {
  lookups.clear();
  settled.clear();
}
