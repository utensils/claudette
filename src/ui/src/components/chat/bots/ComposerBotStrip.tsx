import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { Icon, LoadingLabel } from "../../ui";
import pill from "../documents/DocRefPill.module.css";
import type { BotRef } from "./botMessage";
import { BotPillList } from "./BotPill";
import styles from "./Bots.module.css";

const NONE: BotRef[] = [];

/** The bots above the composer's text box, and why the last message did not
 *  reach its bots. */
export function ComposerBotStrip({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation("chat");
  const bots = useAppStore((s) => s.composerBots[sessionId] ?? NONE);
  const starting = useAppStore((s) => s.botsStarting[sessionId] === true);
  const error = useAppStore((s) => s.botSendErrors[sessionId]);
  const remove = useAppStore((s) => s.removeComposerBot);
  const setError = useAppStore((s) => s.setBotSendError);
  if (bots.length === 0 && !error) return null;
  return (
    <div className={pill.composerStrip}>
      <BotPillList bots={bots} onRemove={starting ? undefined : (handle) => remove(sessionId, handle)} />
      {starting && <LoadingLabel label={t("bot_starting")} />}
      {error && (
        <p className={styles.sendError} role="alert">
          <Icon name="warning" size={14} />
          <span>{error}</span>
          <button
            type="button"
            className={pill.remove}
            onClick={() => setError(sessionId, null)}
            aria-label={t("bot_error_dismiss")}
            title={t("bot_error_dismiss")}
          >
            <Icon name="close" size={14} />
          </button>
        </p>
      )}
    </div>
  );
}
