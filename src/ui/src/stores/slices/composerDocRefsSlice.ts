import type { StateCreator } from "zustand";
import {
  MAX_DOC_REFS_PER_MESSAGE,
  makeDocRef,
  type DocRef,
} from "../../components/chat/documents/docRefBlock";
import type { AppState } from "../useAppStore";

/** A document pill waiting in a session's composer. */
export interface ComposerDocRef extends DocRef {
  /** Stable React key and remove handle. */
  key: string;
}

export type AddComposerDocRefResult = "added" | "duplicate" | "full" | "invalid";

export interface ComposerDocRefsSlice {
  /** Document pills ("Ask about this", `@`-mentions) per chat session. Kept
   *  in memory like `chatDrafts`, so they survive session and workspace
   *  switches; never persisted. */
  composerDocRefs: Record<string, ComposerDocRef[]>;
  addComposerDocRef: (
    sessionId: string,
    ref: { documentId: string; title: string; version: number; quote?: string | null },
  ) => AddComposerDocRefResult;
  removeComposerDocRef: (sessionId: string, key: string) => void;
  /** Returns the session's pills and clears them (on send). */
  takeComposerDocRefs: (sessionId: string) => DocRef[];
  setComposerDocRefs: (sessionId: string, refs: readonly DocRef[]) => void;
  /** Adds references to the session's pills, skipping duplicates and stopping
   *  at the cap. Returns how many were added. */
  mergeComposerDocRefs: (sessionId: string, refs: readonly DocRef[]) => number;
}

let nextKey = 0;
const keyFor = () => `docref-${++nextKey}`;

function sameRef(a: DocRef, b: DocRef): boolean {
  return (
    a.documentId === b.documentId && a.version === b.version && a.quote === b.quote
  );
}

export const createComposerDocRefsSlice: StateCreator<
  AppState,
  [],
  [],
  ComposerDocRefsSlice
> = (set, get) => ({
  composerDocRefs: {},
  addComposerDocRef: (sessionId, input) => {
    const ref = makeDocRef(input);
    if (!ref) return "invalid";
    const existing = get().composerDocRefs[sessionId] ?? [];
    if (existing.some((r) => sameRef(r, ref))) return "duplicate";
    if (existing.length >= MAX_DOC_REFS_PER_MESSAGE) return "full";
    set((s) => ({
      composerDocRefs: {
        ...s.composerDocRefs,
        [sessionId]: [...(s.composerDocRefs[sessionId] ?? []), { ...ref, key: keyFor() }],
      },
    }));
    return "added";
  },
  removeComposerDocRef: (sessionId, key) =>
    set((s) => {
      const existing = s.composerDocRefs[sessionId];
      if (!existing) return s;
      return {
        composerDocRefs: {
          ...s.composerDocRefs,
          [sessionId]: existing.filter((r) => r.key !== key),
        },
      };
    }),
  takeComposerDocRefs: (sessionId) => {
    const existing = get().composerDocRefs[sessionId] ?? [];
    if (existing.length === 0) return [];
    set((s) => {
      const next = { ...s.composerDocRefs };
      delete next[sessionId];
      return { composerDocRefs: next };
    });
    return existing.map(({ documentId, title, version, quote }) => ({
      documentId,
      title,
      version,
      quote,
    }));
  },
  mergeComposerDocRefs: (sessionId, refs) => {
    let added = 0;
    for (const ref of refs) {
      if (get().addComposerDocRef(sessionId, ref) === "added") added += 1;
    }
    return added;
  },
  setComposerDocRefs: (sessionId, refs) =>
    set((s) => {
      const valid = refs
        .map((r) => makeDocRef(r))
        .filter((r): r is DocRef => r !== null)
        .slice(0, MAX_DOC_REFS_PER_MESSAGE)
        .map((r) => ({ ...r, key: keyFor() }));
      const next = { ...s.composerDocRefs };
      if (valid.length === 0) delete next[sessionId];
      else next[sessionId] = valid;
      return { composerDocRefs: next };
    }),
});
