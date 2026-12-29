import type { StateCreator } from "zustand";
import {
  countPastedLines,
  formatPastedTextToken,
  normalizePastedText,
  type PastedTextBlock,
  type PastedTextTokenFormatters,
} from "../../components/chat/composer/pastedText";
import type { AppState } from "../useAppStore";

export interface SessionPastedTextState {
  nextId: number;
  blocks: PastedTextBlock[];
}

export interface ComposerPastedTextSlice {
  /** Collapsed large-paste blocks per chat session. Kept in memory alongside
   *  `chatDrafts` so drafts with `[Pasted text #1 +N lines]` tokens survive
   *  session switches, workspace switches, and composer remounts; never
   *  persisted to disk. */
  composerPastedTextBySession: Record<string, SessionPastedTextState>;
  addComposerPastedText: (
    sessionId: string,
    rawText: string,
    formatters?: PastedTextTokenFormatters,
  ) => PastedTextBlock;
  clearComposerPastedTexts: (sessionId: string) => void;
}

export const createComposerPastedTextSlice: StateCreator<
  AppState,
  [],
  [],
  ComposerPastedTextSlice
> = (set, get) => ({
  composerPastedTextBySession: {},
  addComposerPastedText: (sessionId, rawText, formatters) => {
    const normalized = normalizePastedText(rawText);
    const lineCount = countPastedLines(normalized);
    const charCount = normalized.length;
    const existing = get().composerPastedTextBySession[sessionId];
    const id = existing ? existing.nextId : 1;
    const token = formatPastedTextToken(id, lineCount, charCount, formatters);
    const block: PastedTextBlock = {
      id,
      token,
      text: normalized,
      lineCount,
      charCount,
    };
    set((s) => {
      const current = s.composerPastedTextBySession[sessionId];
      return {
        composerPastedTextBySession: {
          ...s.composerPastedTextBySession,
          [sessionId]: {
            nextId: id + 1,
            blocks: current ? [...current.blocks, block] : [block],
          },
        },
      };
    });
    return block;
  },
  clearComposerPastedTexts: (sessionId) =>
    set((s) => {
      if (!(sessionId in s.composerPastedTextBySession)) return s;
      const next = { ...s.composerPastedTextBySession };
      delete next[sessionId];
      return { composerPastedTextBySession: next };
    }),
});
