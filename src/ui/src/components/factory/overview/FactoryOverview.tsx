import { useTranslation } from "react-i18next";
import { OVERVIEW_PANEL_ID } from "../FactoryHeader";
import styles from "./FactoryOverview.module.css";

interface FactoryOverviewProps {
  factoryId: string;
}

/** Placeholder for the factory's Overview tab; later issues fill it in. */
export function FactoryOverview({ factoryId }: FactoryOverviewProps) {
  const { t } = useTranslation("factoryOverview");
  return (
    <div
      className={styles.pane}
      id={OVERVIEW_PANEL_ID}
      role="tabpanel"
      aria-labelledby="factory-tab-overview"
      data-factory-id={factoryId}
    >
      <h3 className={styles.title}>{t("title")}</h3>
    </div>
  );
}
