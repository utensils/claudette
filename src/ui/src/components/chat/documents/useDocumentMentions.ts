import { useEffect, useState } from "react";
import { searchDocuments } from "../../../services/tauri/documents";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentSearchHit } from "../../../types/documents";

/** Wait after the last keystroke before searching. */
export const DOCUMENT_MENTION_DEBOUNCE_MS = 150;
/** Documents offered under the files. */
export const DOCUMENT_MENTION_LIMIT = 5;
/** Search results fetched before keeping only title matches. */
const DOCUMENT_MENTION_FETCH = 25;

function fold(text: string): string {
  return text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
}

/**
 * Hits whose title contains the query. The library search also matches the
 * body; a mention is by title, so a word that only appears in a document's
 * text does not open the picker.
 */
export function titleMatches(hits: readonly DocumentSearchHit[], query: string): DocumentSearchHit[] {
  const q = fold(query);
  return hits.filter((h) => fold(h.document.title).includes(q)).slice(0, DOCUMENT_MENTION_LIMIT);
}

const NONE: DocumentSearchHit[] = [];

/**
 * Documents whose title matches an `@`-query, from every workspace, searched as the user
 * types (debounced; a stale answer is dropped). Runs alongside the file
 * matcher and never delays it. Empty when documents are unavailable (D18) or
 * the workspace is remote (its agent cannot read this machine's documents).
 */
export function useDocumentMentions(query: string | null, isRemote: boolean): DocumentSearchHit[] {
  const available = useAppStore((s) => s.documentsAvailability?.available === true);
  const enabled = available && !isRemote && query !== null;
  const [hits, setHits] = useState<{ query: string; hits: DocumentSearchHit[] } | null>(null);

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      searchDocuments({
        query: query === "" ? null : query,
        scope: { kind: "all" },
        limit: DOCUMENT_MENTION_FETCH,
      }).then(
        (result) => {
          if (!cancelled) setHits({ query, hits: titleMatches(result, query) });
        },
        (err: unknown) => {
          if (!cancelled) setHits({ query, hits: NONE });
          console.warn("Document mention search failed:", err);
        },
      );
    }, DOCUMENT_MENTION_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [enabled, query]);

  // Only answers for the query on screen.
  if (!enabled || hits === null || hits.query !== query) return NONE;
  return hits.hits;
}
