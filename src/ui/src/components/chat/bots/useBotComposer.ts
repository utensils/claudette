import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { expandPastedTextTokens } from "../composer/pastedText";
import { composeMessageWithRefs } from "../documents/composerRefs";
import { composeBotMessage, parseBotMessage, type BotRef } from "./botMessage";
import { startBots } from "./sendToBots";

const NONE: BotRef[] = [];

/**
 * What the composer does while it holds bot pills. Everything typed then goes
 * to the bots, also text that starts with `/`: a message with a bot pill never
 * reaches the chat's agent. The message stays in the composer until its bots
 * have started.
 */
export function useBotComposer({
  sessionId,
  isRunning,
  setChatInput,
  historyRef,
  historyIndexRef,
}: {
  sessionId: string;
  isRunning: boolean;
  setChatInput: (update: (current: string) => string) => void;
  historyRef: RefObject<Record<string, string[]>>;
  historyIndexRef: RefObject<number>;
}) {
  const { t } = useTranslation("chat");
  const bots = useAppStore((s) => s.composerBots[sessionId] ?? NONE);
  const starting = useAppStore((s) => s.botsStarting[sessionId] === true);
  const sent = useAppStore((s) => s.botMessageSent[sessionId]);
  // The draft's bots while the owner looks through the prompt history.
  const draftBots = useRef<BotRef[] | null>(null);
  useEffect(() => {
    draftBots.current = null;
  }, [sessionId]);

  // Clear the text in the same frame as the pills, so it can never be sent
  // without them. A session or composer that comes later starts from the
  // cleared draft.
  const seen = useRef({ sessionId, count: sent?.count ?? 0 });
  useLayoutEffect(() => {
    const count = sent?.count ?? 0;
    const same = seen.current.sessionId === sessionId;
    if (same && sent && count > seen.current.count) {
      setChatInput((current) => (current === sent.text ? "" : current));
    }
    seen.current = { sessionId, count };
  }, [sessionId, sent, setChatInput]);

  /**
   * Send what the composer holds to its bots. False when it holds none, and
   * the message is for the chat's agent. While the agent works the message is
   * queued, unless it is to go `now`.
   */
  const send = useCallback(
    (typed: string, attachments: number, now: boolean): boolean => {
      const store = useAppStore.getState();
      const called = store.composerBots[sessionId] ?? NONE;
      if (called.length === 0) return false;
      if (store.botsStarting[sessionId]) return true;
      if (attachments > 0) {
        store.setBotSendError(sessionId, t("bot_error_attachments"));
        return true;
      }
      const docs = store.composerDocRefs[sessionId] ?? [];
      const blocks = store.composerPastedTextBySession[sessionId]?.blocks ?? [];
      const body = composeMessageWithRefs(expandPastedTextTokens(typed, blocks), docs);
      const content = composeBotMessage(body, called);
      const message = parseBotMessage(content);
      if (!message || message.body.trim() === "") {
        store.setBotSendError(sessionId, t("bot_error_no_message"));
        return true;
      }

      const clear = () => {
        const s = useAppStore.getState();
        s.setComposerBots(sessionId, []);
        for (const doc of docs) s.removeComposerDocRef(sessionId, doc.key);
        s.clearComposerPastedTexts(sessionId);
        if (s.chatDrafts[sessionId] === typed) s.setChatDraft(sessionId, "");
        s.noteBotMessageSent(sessionId, typed);
        (historyRef.current[sessionId] ??= []).push(content);
        historyIndexRef.current = -1;
        draftBots.current = null;
      };

      if (isRunning && !now) {
        store.setQueuedMessage(sessionId, content);
        clear();
        return true;
      }
      store.setBotSendError(sessionId, null);
      store.setBotsStarting(sessionId, true);
      void startBots(sessionId, message)
        .then(clear, (err: unknown) =>
          useAppStore.getState().setBotSendError(sessionId, factoryErrorMessage(err)),
        )
        .finally(() => useAppStore.getState().setBotsStarting(sessionId, false));
      return true;
    },
    [sessionId, isRunning, historyRef, historyIndexRef, t],
  );

  /** The owner starts to look through the prompt history. Call it where the
   *  draft's text is kept, so that text and pills always come back together. */
  const keepDraft = useCallback(() => {
    draftBots.current = useAppStore.getState().composerBots[sessionId] ?? NONE;
  }, [sessionId]);
  /** A message from the prompt history: its bots become the pills, and the
   *  rest is returned. */
  const recall = useCallback(
    (content: string) => {
      const store = useAppStore.getState();
      const message = parseBotMessage(content);
      store.setComposerBots(sessionId, message?.bots ?? NONE);
      return message ? message.body : content;
    },
    [sessionId],
  );
  const returnToDraft = useCallback(
    (draft: string) => {
      if (draftBots.current !== null) {
        useAppStore.getState().setComposerBots(sessionId, draftBots.current);
        draftBots.current = null;
      }
      return draft;
    },
    [sessionId],
  );

  return { count: bots.length, starting, send, keepDraft, recall, returnToDraft };
}
