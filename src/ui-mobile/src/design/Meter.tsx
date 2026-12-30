import { cx } from "./cx";
import styles from "./Meter.module.css";

export interface MeterProps {
  /** 0 to 100. Clamped. */
  value: number;
  /** What it measures ("Claude 5-hour window"). Required. */
  label: string;
  /** Spoken value, if "62 percent" is not enough ("$28.52 of $60"). */
  valueText?: string;
  className?: string;
}

/** A 4pt bar for budgets and plan limits. Neutral fill; never coral. */
export function Meter({ value, label, valueText, className }: MeterProps) {
  const pct = Math.min(100, Math.max(0, Number.isFinite(value) ? value : 0));
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(pct)}
      aria-valuetext={valueText}
      className={cx(styles.track, className)}
    >
      <i className={styles.fill} style={{ width: `${pct}%` }} />
    </div>
  );
}
