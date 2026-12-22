import type { StateCreator } from "zustand";
import {
  MAX_DOC_REFS_PER_MESSAGE,
  makeDocRef,
} from "../../components/chat/documents/docRefBlock";
import {
  isChoiceRef,
  makeChoiceRef,
  type ChoiceInput,
  type ChoiceRef,
  type MessageRef,
} from "../../components/chat/documents/composerRefs";
import type { AppState } from "../useAppStore";

/** A pill waiting in a session's composer: a document reference or a choice. */
export type ComposerDocRef = MessageRef & {
  /** Stable React key and remove handle. */
  key: string;
};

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
  /**
   * Adds the option a user picked in a choice block as a pill. Choosing
   * another option of the same block replaces the earlier pick, since a block
   * has one answer. Never sends anything; the user sends the pill. Call it
   * with a document id and version when the block is in a document.
   */
  addComposerChoice: (sessionId: string, choice: ChoiceInput) => AddComposerDocRefResult;
  /** Returns the session's pills and clears them (on send). */
  takeComposerDocRefs: (sessionId: string) => MessageRef[];
  setComposerDocRefs: (sessionId: string, refs: readonly MessageRef[]) => void;
  /** Adds references to the session's pills, skipping duplicates and stopping
   *  at the cap. Returns how many were added. */
  mergeComposerDocRefs: (sessionId: string, refs: readonly MessageRef[]) => number;
}

let nextKey = 0;
const keyFor = () => `docref-${++nextKey}`;

function sameRef(a: MessageRef, b: MessageRef): boolean {
  if (isChoiceRef(a) || isChoiceRef(b)) {
    return (
      isChoiceRef(a) &&
      isChoiceRef(b) &&
      sameBlock(a, b) &&
      a.optionId === b.optionId &&
      a.optionName === b.optionName
    );
  }
  return a.documentId === b.documentId && a.version === b.version && a.quote === b.quote;
}

/** Two picks answer the same block. */
function sameBlock(a: ChoiceRef, b: ChoiceRef): boolean {
  return a.caption === b.caption && a.documentId === b.documentId && a.version === b.version;
}

/** Plain pill data, without the React key. */
function plain(entry: ComposerDocRef): MessageRef {
  const { key, ...ref } = entry;
  void key;
  return ref;
}

function normalise(ref: MessageRef): MessageRef | null {
  return isChoiceRef(ref) ? makeChoiceRef(ref) : makeDocRef(ref);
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
  addComposerChoice: (sessionId, input) => {
    const choice = makeChoiceRef(input);
    if (!choice) return "invalid";
    const existing = get().composerDocRefs[sessionId] ?? [];
    if (existing.some((r) => sameRef(r, choice))) return "duplicate";
    const earlier = existing.findIndex((r) => isChoiceRef(r) && sameBlock(r, choice));
    if (earlier === -1 && existing.length >= MAX_DOC_REFS_PER_MESSAGE) return "full";
    const entry: ComposerDocRef = { ...choice, key: keyFor() };
    set((s) => {
      const list = s.composerDocRefs[sessionId] ?? [];
      return {
        composerDocRefs: {
          ...s.composerDocRefs,
          [sessionId]:
            earlier === -1 ? [...list, entry] : list.map((r, i) => (i === earlier ? entry : r)),
        },
      };
    });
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
    return existing.map(plain);
  },
  mergeComposerDocRefs: (sessionId, refs) => {
    let added = 0;
    for (const ref of refs) {
      const result = isChoiceRef(ref)
        ? get().addComposerChoice(sessionId, ref)
        : get().addComposerDocRef(sessionId, ref);
      if (result === "added") added += 1;
    }
    return added;
  },
  setComposerDocRefs: (sessionId, refs) =>
    set((s) => {
      const valid = refs
        .map(normalise)
        .filter((r): r is MessageRef => r !== null)
        .slice(0, MAX_DOC_REFS_PER_MESSAGE)
        .map((r) => ({ ...r, key: keyFor() }));
      const next = { ...s.composerDocRefs };
      if (valid.length === 0) delete next[sessionId];
      else next[sessionId] = valid;
      return { composerDocRefs: next };
    }),
});
