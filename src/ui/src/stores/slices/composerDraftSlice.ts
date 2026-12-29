import type { StateCreator } from "zustand";
import type { BotRef } from "../../components/chat/bots/botMessage";
import {
  serializeComposerDraft,
  type ComposerDraft,
  type ComposerMode,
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
  /** A new number each time a session's whole draft is replaced. The composer
   *  that shows the session then takes the text from `chatDrafts`. A session on
   *  screen without one was removed, so its composer saves nothing. */
  composerDraftRevision: Record<string, number>;
  /** Tells text that starts with `!` from a shell command in `chatDrafts`. */
  composerDraftMode: Record<string, ComposerMode>;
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
let lastRevision = 0;

const PER_SESSION = [
  "chatDrafts",
  "composerDraftMode",
  "composerDraftRevision",
  "composerHistory",
  "composerBots",
  "composerDocRefs",
  "composerPastedTextBySession",
  "botsStarting",
  "botSendErrors",
  "botAnswersSent",
] as const satisfies readonly (keyof AppState)[];

/**
 * What the store holds of the composers and bots of sessions that are being
 * removed, without them. For the `set` that removes the sessions: dropping the
 * revision there is what keeps a composer still on screen from saving its
 * draft again as it closes.
 */
export function withoutComposerState(
  s: AppState,
  sessionIds: readonly string[],
): Pick<AppState, (typeof PER_SESSION)[number]> {
  const gone = new Set(sessionIds);
  const drop = <T>(record: Record<string, T>): Record<string, T> =>
    Object.fromEntries(Object.entries(record).filter(([id]) => !gone.has(id)));
  return Object.fromEntries(PER_SESSION.map((key) => [key, drop<unknown>(s[key])])) as Pick<
    AppState,
    (typeof PER_SESSION)[number]
  >;
}

export const createComposerDraftSlice: StateCreator<AppState, [], [], ComposerDraftSlice> = (
  set,
) => ({
  composerDraftRevision: {},
  composerDraftMode: {},
  composerHistory: {},
  replaceComposerDraft: (sessionId, draft, history) => {
    // Never used twice, also not after the session was removed and came back.
    const revision = (lastRevision += 1);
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
          [sessionId]: revision,
        },
        composerDraftMode: { ...s.composerDraftMode, [sessionId]: draft.mode },
      };
    });
  },
});
