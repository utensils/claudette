import type { ReactNode } from "react";
import type { TaskStage } from "../../../types/factory";
import type { CumulativePoint, StagePoint } from "./dashboardModel";
import styles from "./Dashboard.module.css";

const W = 600;
const H = 140;

/** Stacking order, bottom first: finished work sits on the baseline. */
export const STACK_ORDER: readonly TaskStage[] = ["done", "awaiting_approval", "in_review", "in_flight", "backlog"];

/**
 * SVG paths for a stacked step chart of `points` (counts held until the
 * next point), one per stage in {@link STACK_ORDER}, in a `W` x `H` box.
 */
export function stackedStepPaths(points: readonly StagePoint[]): Record<TaskStage, string> {
  const out = Object.fromEntries(STACK_ORDER.map((s) => [s, ""])) as Record<TaskStage, string>;
  if (points.length === 0) return out;
  const t0 = points[0].at;
  const t1 = points[points.length - 1].at;
  const span = Math.max(1, t1 - t0);
  const maxTotal = Math.max(1, ...points.map((p) => STACK_ORDER.reduce((sum, s) => sum + p.counts[s], 0)));
  const x = (t: number) => ((t - t0) / span) * W;
  const y = (v: number) => H - (v / maxTotal) * H;

  let below = points.map(() => 0);
  for (const stage of STACK_ORDER) {
    const above = points.map((p, i) => below[i] + p.counts[stage]);
    const top: string[] = [];
    const bottom: string[] = [];
    points.forEach((p, i) => {
      const xi = x(p.at);
      const xn = i + 1 < points.length ? x(points[i + 1].at) : W;
      top.push(`${xi.toFixed(1)},${y(above[i]).toFixed(1)}`, `${xn.toFixed(1)},${y(above[i]).toFixed(1)}`);
      // Walked back along the bottom edge: right end first.
      bottom.unshift(`${xn.toFixed(1)},${y(below[i]).toFixed(1)}`, `${xi.toFixed(1)},${y(below[i]).toFixed(1)}`);
    });
    out[stage] = `M${top.join(" L")} L${bottom.join(" L")} Z`;
    below = above;
  }
  return out;
}

export function StageChart({ points, label }: { points: readonly StagePoint[]; label: string }) {
  const paths = stackedStepPaths(points);
  return (
    <svg className={styles.chart} viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={label}>
      {STACK_ORDER.map((stage) => (
        <path key={stage} d={paths[stage]} className={`${styles.area} ${styles[`stage_${stage}`]}`} data-stage={stage} />
      ))}
    </svg>
  );
}

/** Cumulative spend as a line, with the budget as a dashed line when one is set. */
export function SpendChart({
  points,
  budget,
  label,
}: {
  points: readonly CumulativePoint[];
  budget: number | null;
  label: string;
}) {
  if (points.length === 0) return null;
  const t0 = points[0].at;
  const span = Math.max(1, points[points.length - 1].at - t0);
  const top = Math.max(points[points.length - 1].cost, budget ?? 0, 0.01) * 1.1;
  const x = (t: number) => (((t - t0) / span) * W).toFixed(1);
  const y = (v: number) => (H - (v / top) * H).toFixed(1);
  const line = points.map((p) => `${x(p.at)},${y(p.cost)}`).join(" ");
  const estimated = points.map((p) => `${x(p.at)},${y(p.estimated)}`).join(" ");
  return (
    <svg className={styles.chart} viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={label}>
      {budget !== null && (
        <line
          className={styles.budgetLine}
          data-budget-line=""
          x1={0}
          x2={W}
          y1={y(budget)}
          y2={y(budget)}
          vectorEffect="non-scaling-stroke"
        />
      )}
      <polyline className={styles.spendLine} points={line} vectorEffect="non-scaling-stroke" />
      <polyline className={styles.spendEstLine} points={estimated} vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

export interface BarRow {
  key: string;
  label: ReactNode;
  value: number;
  text: string;
}

/** Horizontal bars scaled to the largest row, each with its value in text. */
export function Bars({ rows, label }: { rows: readonly BarRow[]; label: string }) {
  const max = Math.max(0, ...rows.map((r) => r.value));
  return (
    <ul className={styles.bars} aria-label={label}>
      {rows.map((r) => (
        <li key={r.key} className={styles.barRow}>
          <span className={styles.barLabel}>{r.label}</span>
          <span className={styles.barTrack} aria-hidden="true">
            <span className={styles.barFill} style={{ width: `${max > 0 ? (r.value / max) * 100 : 0}%` }} />
          </span>
          <span className={styles.barValue}>{r.text}</span>
        </li>
      ))}
    </ul>
  );
}
