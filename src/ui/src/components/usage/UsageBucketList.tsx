import type { UsageBucket } from "../../types/usage";
import styles from "./UsageBucketList.module.css";

/** Fill color for a bounded bucket: accent, then warn at 60%, then
 *  stopped at 85%. Shared by the composer meter and the Usage panel. */
export function usageBandColor(fraction: number): string {
  if (fraction >= 0.85) return "var(--status-stopped)";
  if (fraction >= 0.6) return "var(--context-meter-warn)";
  return "var(--accent-primary)";
}

function BucketRow({ bucket, active }: { bucket: UsageBucket; active: boolean }) {
  const pct = bucket.is_bounded ? Math.min(bucket.utilization, 1.0) : 0;
  const color = bucket.is_bounded ? usageBandColor(pct) : "var(--accent-primary)";
  const fillStyle = bucket.is_bounded
    ? { width: `${pct * 100}%`, background: color }
    : { width: "100%", background: color, opacity: 0.25 };

  return (
    <li className={`${styles.bucket} ${active ? styles.active : ""}`}>
      <div className={styles.bucketHead}>
        <span className={styles.bucketLabel}>{bucket.label}</span>
        <span className={styles.bucketPct} style={{ color }}>
          {bucket.primary_text}
        </span>
      </div>
      <div className={styles.bucketBar}>
        <div className={styles.bucketBarFill} style={fillStyle} />
      </div>
      {bucket.secondary_text && (
        <span className={styles.bucketReset}>{bucket.secondary_text}</span>
      )}
    </li>
  );
}

/** Renderer-agnostic list of `UsageBucket` rows (bar + readout + reset
 *  line). `activeBucketKey` highlights the row the compact meter shows. */
export function UsageBucketList({
  buckets,
  activeBucketKey,
}: {
  buckets: UsageBucket[];
  activeBucketKey?: string;
}) {
  if (buckets.length === 0) return null;
  return (
    <ul className={styles.bucketList}>
      {buckets.map((b) => (
        <BucketRow key={b.key} bucket={b} active={b.key === activeBucketKey} />
      ))}
    </ul>
  );
}
