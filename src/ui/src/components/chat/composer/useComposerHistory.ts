import { useCallback, type RefObject } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import { parseBotMessage } from "../bots/botMessage";
import { plainRefs } from "../documents/ComposerDocRefStrip";
import { parseMessageRefs } from "../documents/composerRefs";
import { parseComposerDraft, type ComposerMode } from "./composerDraft";

/**
 * Prompt history (Shift+Up/Down). A recalled message comes back with its own
 * bot and document pills. The draft the owner left is kept whole, and comes
 * back after the newest message.
 */
export function useComposerHistory(
  sessionId: string,
  historyRef: RefObject<Record<string, string[]>>,
  composerMode: ComposerMode,
  chatInput: string,
) {
  return useCallback(
    (direction: "older" | "newer") => {
      const s = useAppStore.getState();
      const messages = historyRef.current[sessionId] ?? [];
      const position = s.composerHistory[sessionId];
      if (messages.length === 0 || (!position && direction === "newer")) return;

      const from = position?.index ?? messages.length;
      const index = direction === "older" ? Math.max(0, from - 1) : from + 1;
      if (position && index >= messages.length) {
        s.setComposerDocRefs(sessionId, position.docs);
        s.replaceComposerDraft(sessionId, position.draft);
        return;
      }
      const kept = position ?? {
        draft: { mode: composerMode, text: chatInput, bots: s.composerBots[sessionId] ?? [] },
        docs: plainRefs(s.composerDocRefs[sessionId] ?? []),
      };
      const forBots = parseBotMessage(messages[index]);
      const { text, refs } = parseMessageRefs(forBots?.body ?? messages[index]);
      s.setComposerDocRefs(sessionId, refs);
      s.replaceComposerDraft(sessionId, parseComposerDraft(text, forBots?.bots ?? []), {
        ...kept,
        index,
      });
    },
    [sessionId, historyRef, composerMode, chatInput],
  );
}
