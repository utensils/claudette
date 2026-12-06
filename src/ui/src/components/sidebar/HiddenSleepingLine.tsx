import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import styles from "./HiddenSleepingLine.module.css";

interface HiddenSleepingLineProps {
  count: number;
  onShow: () => void;
}

/**
 * The quiet footer a group gets while "Hide sleeping" keeps rows out of it:
 * "3 sleeping hidden", then a Show sleeping link that turns the filter off.
 * Renders nothing when no rows are hidden.
 */
export function HiddenSleepingLine({ count, onShow }: HiddenSleepingLineProps) {
  const { t } = useTranslation("sidebar");
  if (count <= 0) return null;
  return (
    <div className={styles.line}>
      <Icon name="sleep" size={14} />
      <span className={styles.count}>{t("sleeping_hidden_count", { count })}</span>
      <button type="button" className={styles.show} onClick={onShow}>
        {t("filter_show_sleeping")}
      </button>
    </div>
  );
}
