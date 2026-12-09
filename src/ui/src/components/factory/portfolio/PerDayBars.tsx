import styles from "./Portfolio.module.css";

const W = 72;
const H = 18;
const GAP = 1.5;

/** Seven bars, oldest first, scaled to the busiest day; an empty day keeps a
 *  1px stub so the baseline reads. Neutral data fill, never coral. */
export function PerDayBars({ values, label }: { values: readonly number[]; label: string }) {
  const max = Math.max(1, ...values);
  const n = Math.max(values.length, 1);
  const bar = (W - GAP * (n - 1)) / n;
  return (
    <svg className={styles.bars} width={W} height={H} role="img" aria-label={label}>
      {values.map((v, i) => {
        const h = v > 0 ? Math.max(2, (v / max) * H) : 1;
        return <rect key={i} x={i * (bar + GAP)} y={H - h} width={bar} height={h} />;
      })}
    </svg>
  );
}
