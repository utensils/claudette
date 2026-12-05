import { useTranslation } from "react-i18next";
import styles from "../metrics.module.css";
import { useAppStore } from "../../../stores/useAppStore";
import { Histogram } from "../primitives/Histogram";
import { medianBucket } from "../../dashboard/dashboardModel";

const LABELS = ["≤2", "≤4", "≤8", "≤16", "≤32", "≤64", "≤128", "129+"];

export function TurnHistogram() {
  const { t } = useTranslation();
  const { t: td } = useTranslation("dashboard");
  const buckets = useAppStore((s) => s.analyticsMetrics?.turnHistogram);
  const hasData = buckets?.some((b) => b > 0) ?? false;
  const padded =
    buckets && buckets.length === 8 ? buckets : new Array(8).fill(0);
  // Only bucket counts come back, so the median names a bucket ("≤4").
  const median = medianBucket(padded);

  return (
    <div className={styles.panel}>
      <div className={styles.panelHead}>
        <h3 className={styles.panelTitle}>{t("metrics_turns_per_session")}</h3>
        {hasData && median >= 0 && (
          <span className={styles.panelMeta}>{td("turns_median", { bucket: LABELS[median] })}</span>
        )}
      </div>
      {hasData ? (
        <Histogram buckets={padded} labels={LABELS} />
      ) : (
        <div className={styles.empty}>{t("metrics_no_data")}</div>
      )}
    </div>
  );
}
