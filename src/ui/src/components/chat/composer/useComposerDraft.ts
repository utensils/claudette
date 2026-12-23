import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import type { BotRef } from "../bots/botMessage";
import { parseComposerDraft, type ComposerDraft } from "./composerDraft";

const NO_BOTS: readonly BotRef[] = [];

/** The text on screen, for the sessions whose composer is mounted. */
const onScreen = new Map<string, () => string>();

/** The text a session's composer holds now, on screen or saved. */
export function composerText(sessionId: string): string {
  return onScreen.get(sessionId)?.() ?? useAppStore.getState().chatDrafts[sessionId] ?? "";
}

function savedDraft(sessionId: string): ComposerDraft {
  const s = useAppStore.getState();
  return parseComposerDraft(
    s.chatDrafts[sessionId] ?? "",
    s.composerBots[sessionId] ?? NO_BOTS,
    s.composerDraftMode[sessionId],
  );
}

/**
 * The text and mode of the composer on screen. They are local, so typing does
 * not go through the store. `setChatInput` and `setComposerMode` edit the
 * draft that is there and leave its bot pills alone. `replaceDraft` puts
 * another draft in its place, text and pills together; the text is taken over
 * before the browser paints or handles another key.
 */
export function useComposerDraft(sessionId: string) {
  const [chatInput, setChatInput] = useState(() => savedDraft(sessionId).text);
  const [composerMode, setComposerMode] = useState(() => savedDraft(sessionId).mode);
  const revision = useAppStore((s) => s.composerDraftRevision[sessionId]);

  const shown = useRef({ mode: composerMode, text: chatInput });
  useLayoutEffect(() => {
    shown.current = { mode: composerMode, text: chatInput };
  }, [composerMode, chatInput]);
  const takenOver = useRef(revision);

  // Leaving a session, or closing the composer, saves its draft.
  useLayoutEffect(() => {
    const read = () => shown.current.text;
    onScreen.set(sessionId, read);
    const store = useAppStore.getState();
    if (store.composerDraftRevision[sessionId] === undefined) {
      store.replaceComposerDraft(sessionId, savedDraft(sessionId));
    }
    return () => {
      if (onScreen.get(sessionId) === read) onScreen.delete(sessionId);
      const s = useAppStore.getState();
      const saved = s.composerDraftRevision[sessionId];
      // The session was removed, and its draft with it.
      if (saved === undefined) return;
      // Replaced, but not yet on screen: the saved draft is the newer one.
      if (saved !== takenOver.current) return;
      s.replaceComposerDraft(sessionId, {
        ...shown.current,
        bots: s.composerBots[sessionId] ?? NO_BOTS,
      });
    };
  }, [sessionId]);

  useLayoutEffect(() => {
    const draft = savedDraft(sessionId);
    takenOver.current = revision;
    setComposerMode(draft.mode);
    setChatInput(draft.text);
  }, [sessionId, revision]);

  const replaceDraft = useCallback(
    (draft: ComposerDraft) => useAppStore.getState().replaceComposerDraft(sessionId, draft),
    [sessionId],
  );
  return { composerMode, setComposerMode, chatInput, setChatInput, replaceDraft };
}
