import { cx } from "../../ui/cx";
import styles from "./Meter.module.css";

export interface MeterProps {
  value: number;
  max: number;
  /** Accessible name; the bar has no visible text. */
  label: string;
  className?: string;
}

/** A thin progress bar. Neutral fill, never coral; clamps to 0..max. */
export function Meter({ value, max, label, className }: MeterProps) {
  const safeMax = max > 0 ? max : 0;
  const clamped = Math.min(Math.max(Number.isFinite(value) ? value : 0, 0), safeMax);
  const pct = safeMax > 0 ? (clamped / safeMax) * 100 : 0;
  return (
    <div
      className={cx(styles.meter, className)}
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={safeMax}
      aria-valuenow={clamped}
    >
      <div className={styles.fill} style={{ width: `${pct}%` }} />
    </div>
  );
}
