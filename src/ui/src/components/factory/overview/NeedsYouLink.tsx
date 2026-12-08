import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { useNeedsYouCount } from "./useNeedsYouCount";
import styles from "./FactoryOverview.module.css";

/**
 * The Board's one-line pointer to the Overview: how many things need the
 * owner (open owner actions, including approvals, and runs waiting on a
 * person), and a link to where they are handled. Renders nothing at zero.
 */
export function NeedsYouLink({ factoryId, className }: { factoryId: string; className?: string }) {
  const { t } = useTranslation("factoryOverview");
  const setTab = useAppStore((s) => s.setFactoryViewTab);
  // The same count as the Needs-you panel (the budget's own action is not one) once the overview is read.
  const count = useNeedsYouCount(factoryId, true);
  if (count === null || count === 0) return null;
  return (
    <p className={className ?? styles.boardLink} data-testid="needs-you-link" data-count={count}>
      <button
        type="button"
        onClick={() => setTab(factoryId, "overview")}
        className={styles.boardLinkBtn}
      >
        {t("link.needs_you", { count })}
      </button>
    </p>
  );
}
