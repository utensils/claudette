import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import pill from "../documents/DocRefPill.module.css";
import { revealInvisible } from "../../../utils/revealInvisible";
import { truncateForDisplay } from "../documents/docRefBlock";
import type { BotRef } from "./botMessage";

const NAME_DISPLAY = 48;

/** A bot a message is for. */
export function BotPill({ bot, onRemove }: { bot: BotRef; onRemove?: () => void }) {
  const { t } = useTranslation("chat");
  const name = revealInvisible(bot.name);
  return (
    <span className={pill.pill} role="listitem" title={`${name} (@${bot.handle})`} data-testid="bot-pill">
      <span className={pill.open}>
        <span className={pill.icon} aria-hidden="true">
          <Icon name="sub-agent" size={14} />
        </span>
        <bdi className={pill.title}>{truncateForDisplay(name, NAME_DISPLAY)}</bdi>
      </span>
      {onRemove && (
        <button
          type="button"
          className={pill.remove}
          onClick={onRemove}
          aria-label={t("bot_pill_remove", { name })}
          title={t("bot_pill_remove", { name })}
        >
          <Icon name="close" size={14} />
        </button>
      )}
    </span>
  );
}

export function BotPillList({
  bots,
  className,
  onRemove,
}: {
  bots: readonly BotRef[];
  className?: string;
  onRemove?: (handle: string) => void;
}) {
  const { t } = useTranslation("chat");
  if (bots.length === 0) return null;
  return (
    <span className={`${pill.list} ${className ?? ""}`} role="list" aria-label={t("bot_pills_label")}>
      {bots.map((bot) => (
        <BotPill
          key={bot.handle}
          bot={bot}
          onRemove={onRemove ? () => onRemove(bot.handle) : undefined}
        />
      ))}
    </span>
  );
}
