import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import styles from "../metrics.module.css";
import type { HeatmapCell } from "../../../types/metrics";
import { isTodayCell } from "../../dashboard/dashboardModel";

interface HeatmapProps {
  cells: HeatmapCell[];
  weeks?: number;
  days?: number;
  cellSize?: number;
  gap?: number;
}

/** Ramp step classes, from `--data-track` (none) to `--data-base` (most). */
export const HEAT_LEVELS = [styles.heat0, styles.heat1, styles.heat2, styles.heat3, styles.heat4];

/** 0 for no sessions, else 1..4 by share of the busiest day. */
export function heatLevel(count: number, max: number): number {
  if (count <= 0 || max <= 0) return 0;
  return Math.min(4, Math.max(1, Math.ceil((count / max) * 4)));
}

/**
 * Sessions per day for 13 weeks. `week` counts back from today (0 = the
 * last 7 days), so the most recent week is drawn on the right. Today's
 * cell is the chart's one `--data-highlight` mark.
 */
export function Heatmap({
  cells,
  weeks = 13,
  days = 7,
  cellSize = 11,
  gap = 2,
}: HeatmapProps) {
  const { t } = useTranslation();
  const max = cells.reduce((m, c) => (c.count > m ? c.count : m), 0);
  const width = weeks * (cellSize + gap) - gap;
  const height = days * (cellSize + gap) - gap;

  // Pin the SVG to an explicit pixel height derived from its measured width.
  // `aspect-ratio` alone gives the right *size* but leaves the CSS Grid row
  // using a stale track height after window resize — an explicit pixel height
  // provides a concrete intrinsic block-size so the grid row refits cleanly.
  const svgRef = useRef<SVGSVGElement>(null);
  const [pxHeight, setPxHeight] = useState<number | null>(null);
  useEffect(() => {
    const el = svgRef.current;
    if (!el) return;
    const obs = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width ?? 0;
      if (w > 0) setPxHeight((w * height) / width);
    });
    obs.observe(el);
    return () => obs.disconnect();
  }, [width, height]);

  const lookup = new Map<string, number>();
  for (const c of cells) {
    lookup.set(`${c.week}:${c.dow}`, c.count);
  }

  const now = new Date();
  const rects = [];
  for (let w = 0; w < weeks; w++) {
    for (let d = 0; d < days; d++) {
      const count = lookup.get(`${w}:${d}`) ?? 0;
      const today = isTodayCell({ week: w, dow: d }, now);
      rects.push(
        <rect
          key={`${w}-${d}`}
          className={today ? styles.heatToday : HEAT_LEVELS[heatLevel(count, max)]}
          x={(weeks - 1 - w) * (cellSize + gap)}
          y={d * (cellSize + gap)}
          width={cellSize}
          height={cellSize}
          rx={2}
          data-today={today || undefined}
        >
          <title>{t("metrics_heatmap_cell", { count })}</title>
        </rect>
      );
    }
  }

  return (
    <svg
      ref={svgRef}
      className={styles.svg}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="xMinYMid meet"
      role="img"
      aria-label={t("metrics_heatmap_aria")}
      style={{
        aspectRatio: `${width} / ${height}`,
        ...(pxHeight !== null ? { height: `${pxHeight}px` } : null),
      }}
    >
      {rects}
    </svg>
  );
}
