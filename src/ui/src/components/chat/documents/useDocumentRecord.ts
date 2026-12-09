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

function lookup(documentId: string): Promise<DocumentLookup> {
  let pending = lookups.get(documentId);
  if (!pending) {
    pending = getDocument(documentId).then(
      (record): DocumentLookup => ({ state: "found", record }),
      (): DocumentLookup => ({ state: "missing" }),
    );
    pending.then((result) => settled.set(documentId, result));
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
