import { useTranslation } from "react-i18next";
import styles from "../metrics.module.css";
import { useAppStore } from "../../../stores/useAppStore";
import { Heatmap, HEAT_LEVELS } from "../primitives/Heatmap";
import { isTodayCell } from "../../dashboard/dashboardModel";

export function SessionHeatmap() {
  const { t } = useTranslation("dashboard");
  const { t: tc } = useTranslation();
  const cells = useAppStore((s) => s.analyticsMetrics?.heatmap);
  const hasData = cells?.some((c) => c.count > 0) ?? false;
  const now = new Date();
  const today = cells?.find((c) => isTodayCell(c, now))?.count ?? 0;

  return (
    <div className={styles.panel}>
      <div className={styles.panelHead}>
        <h3 className={styles.panelTitle}>{t("heatmap_title")}</h3>
        {hasData && <span className={styles.panelMeta}>{t("heatmap_today", { count: today })}</span>}
      </div>
      {hasData && cells ? (
        <>
          <Heatmap cells={cells} />
          <div className={styles.legend} aria-hidden="true">
            {t("heatmap_less")}
            {HEAT_LEVELS.map((cls, i) => (
              <svg key={i} className={styles.legendSwatch} viewBox="0 0 10 10">
                <rect className={cls} width={10} height={10} rx={2} />
              </svg>
            ))}
            {t("heatmap_more")}
            <svg className={`${styles.legendSwatch} ${styles.legendToday}`} viewBox="0 0 10 10">
              <rect className={styles.heatToday} width={10} height={10} rx={2} />
            </svg>
            {t("heatmap_today_legend")}
          </div>
        </>
      ) : (
        <div className={styles.empty}>{tc("metrics_no_data")}</div>
      )}
    </div>
  );
}
