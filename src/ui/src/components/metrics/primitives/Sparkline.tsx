import { useTranslation } from "react-i18next";
import styles from "../metrics.module.css";

interface SparklineProps {
  values: number[];
  width?: number;
  height?: number;
  title?: string;
}

/**
 * A neutral `--data-base` line with the latest point as the chart's one
 * `--data-highlight` mark.
 */
export function Sparkline({
  values,
  width = 64,
  height = 24,
  title,
}: SparklineProps) {
  const { t } = useTranslation();
  if (values.length === 0) {
    return <div className={styles.empty}>{t("metrics_no_data")}</div>;
  }

  const max = Math.max(1, ...values);
  const pad = 2;
  const stepX = values.length > 1 ? (width - pad * 2) / (values.length - 1) : 0;
  const coords = values.map((v, i) => {
    const x = pad + i * stepX;
    const y = height - pad - (v / max) * (height - pad * 2);
    return [x, y] as const;
  });
  const points = coords.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
  const [lastX, lastY] = coords[coords.length - 1];

  return (
    <svg
      className={styles.sparkline}
      viewBox={`0 0 ${width} ${height}`}
      width={width}
      height={height}
      role="img"
      aria-label={title ?? t("metrics_sparkline_aria")}
    >
      <polyline className={styles.mark} points={points} />
      <circle className={styles.markHighlight} cx={lastX} cy={lastY} r={2.5} />
    </svg>
  );
}
