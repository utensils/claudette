import type { CSSProperties } from "react";
import styles from "../metrics.module.css";

interface HistogramProps {
  buckets: number[];
  labels: string[];
}

/** Horizontal bars in `--data-base` on `--data-track`, mono counts. */
export function Histogram({ buckets, labels }: HistogramProps) {
  const max = Math.max(1, ...buckets);
  return (
    <div className={styles.rowList}>
      {buckets.map((count, i) => {
        const pct = count === 0 ? 0 : Math.max(2, (count / max) * 100);
        return (
          <div key={i} className={styles.histRow}>
            <span className={styles.rowMuted}>{labels[i] ?? ""}</span>
            <div className={styles.progressTrack}>
              <div className={styles.progressFill} style={{ "--p": `${pct}%` } as CSSProperties} />
            </div>
            <span className={styles.rowValue}>{count}</span>
          </div>
        );
      })}
    </div>
  );
}
