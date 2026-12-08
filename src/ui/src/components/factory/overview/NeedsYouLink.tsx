import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { waitingItems } from "./overviewModel";
import { useFactoryOverview } from "./useFactoryOverview";
import styles from "./FactoryOverview.module.css";

/**
 * The Board's one-line pointer to the Overview: how many things need the
 * owner (open owner actions, including approvals, and runs waiting on a
 * person), and a link to where they are handled. Renders nothing at zero.
 */
export function NeedsYouLink({ factoryId, className }: { factoryId: string; className?: string }) {
  const { t } = useTranslation("factoryOverview");
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const setTab = useAppStore((s) => s.setFactoryViewTab);
  const overview = useFactoryOverview(factoryId).data;
  if (!snapshot) return null;
  const asking = snapshot.active_runs.filter((r) => r.status === "needs_attention").length;
  // The same count as the Needs-you panel (the budget's own action is not one) once the overview is read.
  const count = overview ? waitingItems(overview.needs_you).length : snapshot.open_owner_actions_total + asking;
  if (count === 0) return null;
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
