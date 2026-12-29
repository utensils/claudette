import { useCallback, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { expandPastedTextTokens } from "../composer/pastedText";
import { composerText } from "../composer/useComposerDraft";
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
  historyRef,
}: {
  sessionId: string;
  isRunning: boolean;
  historyRef: RefObject<Record<string, string[]>>;
}) {
  const { t } = useTranslation("chat");
  const bots = useAppStore((s) => s.composerBots[sessionId] ?? NONE);
  const starting = useAppStore((s) => s.botsStarting[sessionId] === true);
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
        (historyRef.current[sessionId] ??= []).push(content);
        // Another draft, such as a rolled-back message, came in meanwhile.
        if (composerText(sessionId) !== typed) return;
        for (const doc of docs) s.removeComposerDocRef(sessionId, doc.key);
        s.clearComposerPastedTexts(sessionId);
        s.replaceComposerDraft(sessionId, { mode: "prompt", text: "", bots: [] });
      };

      if (isRunning && !now) {
        store.setQueuedMessage(sessionId, content);
        clear();
        return true;
      }
      store.setBotSendError(sessionId, null);
      store.setBotsStarting(sessionId, true);
      void startBots(sessionId, message)
        .then(clear, (err: unknown) => {
          const s = useAppStore.getState();
          // Without its pills the message is gone, and the reason must not
          // stand above the draft that took its place.
          if (s.composerBots[sessionId]) s.setBotSendError(sessionId, factoryErrorMessage(err));
          else s.addToast(factoryErrorMessage(err));
        })
        .finally(() => useAppStore.getState().setBotsStarting(sessionId, false));
      return true;
    },
    [sessionId, isRunning, historyRef, t],
  );

  return { count: bots.length, starting, send };
}
