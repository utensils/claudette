import type { StateCreator } from "zustand";
import type { BotRef } from "../../components/chat/bots/botMessage";
import {
  serializeComposerDraft,
  type ComposerDraft,
} from "../../components/chat/composer/composerDraft";
import type { MessageRef } from "../../components/chat/documents/composerRefs";
import type { AppState } from "../useAppStore";

/** Where the owner is in the prompt history, and the draft to come back to. */
export interface ComposerHistoryPosition {
  index: number;
  draft: ComposerDraft;
  docs: MessageRef[];
}

export interface ComposerDraftSlice {
  /** Goes up each time a session's whole draft is replaced. The composer that
   *  shows the session then takes the text from `chatDrafts`. */
  composerDraftRevision: Record<string, number>;
  /** Only sessions whose composer shows a message from the prompt history. */
  composerHistory: Record<string, ComposerHistoryPosition>;
  /**
   * Put another draft in a session's composer, whether or not it is on screen.
   * A draft is its text AND its bot pills: the pills decide who gets the text,
   * so nothing may replace or clear one without the other. This is the only
   * way to do either; `setChatInput` is for edits of the text that is there.
   * It also leaves the prompt history, unless `history` says where in it the
   * new draft is from.
   */
  replaceComposerDraft: (
    sessionId: string,
    draft: ComposerDraft,
    history?: ComposerHistoryPosition,
  ) => void;
}

function put<T>(record: Record<string, T>, key: string, value: T | undefined): Record<string, T> {
  const next = { ...record };
  if (value === undefined) delete next[key];
  else next[key] = value;
  return next;
}

const NONE: readonly BotRef[] = [];

export const createComposerDraftSlice: StateCreator<AppState, [], [], ComposerDraftSlice> = (
  set,
) => ({
  composerDraftRevision: {},
  composerHistory: {},
  replaceComposerDraft: (sessionId, draft, history) =>
    set((s) => {
      const before = s.composerBots[sessionId] ?? NONE;
      const sameBots = before === draft.bots || (before.length === 0 && draft.bots.length === 0);
      return {
        chatDrafts: { ...s.chatDrafts, [sessionId]: serializeComposerDraft(draft) },
        composerBots: sameBots
          ? s.composerBots
          : put(s.composerBots, sessionId, draft.bots.length > 0 ? [...draft.bots] : undefined),
        botSendErrors: sameBots ? s.botSendErrors : put(s.botSendErrors, sessionId, undefined),
        composerHistory: put(s.composerHistory, sessionId, history),
        composerDraftRevision: {
          ...s.composerDraftRevision,
          [sessionId]: (s.composerDraftRevision[sessionId] ?? 0) + 1,
        },
      };
    }),
});
