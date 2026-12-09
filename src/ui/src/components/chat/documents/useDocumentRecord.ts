import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT, getDocument } from "../../../services/tauri";
import type { DocumentChangedPayload, DocumentRecord } from "../../../types/documents";

export type DocumentLookup =
  | { state: "loading" }
  | { state: "found"; record: DocumentRecord }
  /** Deleted, unreadable, or documents unavailable: the card goes quiet. */
  | { state: "missing" };

// One lookup per document id, shared by every card that shows it. A
// transcript can hold many cards for one document, and cards re-render on
// every stream delta; neither may cost a command call.
const lookups = new Map<string, Promise<DocumentLookup>>();
// Answers kept for the window's lifetime: a found record, or a definite
// "not found". Anything else is never kept.
const settled = new Map<string, DocumentLookup>();
// Mounted cards per id, told to look again when the id is invalidated.
const watchers = new Map<string, Set<() => void>>();

// `documents_get` rejects with `DocumentError`'s Display text. Only "not
// found" is final; any other failure (database busy, store not ready at
// boot) shows the quiet state now and is retried by the next card to mount
// or the next `document-changed` for the id.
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

/** Forget what is known about one document and tell its mounted cards. */
function invalidate(documentId: string): void {
  lookups.delete(documentId);
  settled.delete(documentId);
  for (const refresh of watchers.get(documentId) ?? []) refresh();
}

let listening = false;
function listenForChanges(): void {
  if (listening) return;
  listening = true;
  void listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, (event) => {
    invalidate(event.payload.document_id);
  }).catch(() => {
    listening = false;
  });
}

/** The stored record for a card, looked up lazily and at most once per id
 *  until the document changes. `null` id (no document yet) stays `loading`
 *  without a call. */
export function useDocumentRecord(documentId: string | null): DocumentLookup {
  const [result, setResult] = useState<DocumentLookup>(
    () => (documentId && settled.get(documentId)) || { state: "loading" },
  );
  const [generation, setGeneration] = useState(0);

  useEffect(() => {
    if (!documentId) return;
    listenForChanges();
    const refresh = () => setGeneration((n) => n + 1);
    let set = watchers.get(documentId);
    if (!set) watchers.set(documentId, (set = new Set()));
    set.add(refresh);
    return () => {
      set.delete(refresh);
      if (set.size === 0) watchers.delete(documentId);
    };
  }, [documentId]);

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
  }, [documentId, generation]);

  return documentId ? result : { state: "loading" };
}

/** Forget every lookup (tests). */
export function resetDocumentLookups(): void {
  lookups.clear();
  settled.clear();
}

/** Drop one document's lookup as `document-changed` does (tests). */
export function invalidateDocumentLookup(documentId: string): void {
  invalidate(documentId);
}
