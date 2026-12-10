import type { CSSProperties, KeyboardEvent } from "react";
import { cx } from "../../ui/cx";
import styles from "./StackedDailyBars.module.css";
import {
  chartMax,
  dayTotal,
  SERIES_SWATCHES,
  seriesTotals,
  stackSegments,
  type StackDay,
  type StackSeries,
} from "./stackedDaily";

export type { StackDay, StackSeries } from "./stackedDaily";

export interface StackedDailyBarsProps {
  series: readonly StackSeries[];
  /** Oldest first, one entry per day. */
  days: readonly StackDay[];
  /** Accessible name for the chart. */
  title: string;
  /** Dashed vertical line at a day, with a short label ("model recorded from here"). */
  marker?: { date: string; label: string };
  /** Dashed horizontal line at this value, with a label ("$210 / day average"). */
  average?: { value: number; label: string };
  /** Makes each day a button. */
  onDayClick?: (date: string) => void;
  /** The day the list below is filtered to, if any. */
  selectedDate?: string | null;
  /** Formats legend totals and day labels; defaults to the plain number. */
  formatValue?: (n: number) => string;
  /** Formats a `YYYY-MM-DD` date for the axis and day labels. */
  formatDate?: (date: string) => string;
  /** Legend figure per series key, in place of the formatted sum (a
   *  rate's total isn't the sum of its days). */
  legendTotals?: Readonly<Record<string, string>>;
  /** Lowest top for the y scale, e.g. 100 so a rate chart is 0-100%. */
  minMax?: number;
}

const HEIGHT = 100;
const BAR_GAP = 0.2;
/** Height of the baseline mark on a recorded day that totals zero. */
const ZERO_MARK = 1.5;

function swatchClass(index: number): string {
  return styles[`series${index % SERIES_SWATCHES}`] ?? "";
}

/**
 * Daily bars stacked by series, in neutral swatches (never the accent),
 * with an optional dashed marker day, a dashed average line, clickable
 * days and a legend with each series' total.
 */
export function StackedDailyBars({
  series,
  days,
  title,
  marker,
  average,
  onDayClick,
  selectedDate,
  formatValue = (n) => String(n),
  formatDate = (d) => d,
  legendTotals,
  minMax,
}: StackedDailyBarsProps) {
  const floor = minMax != null && Number.isFinite(minMax) ? minMax : 0;
  const max = Math.max(chartMax(series, days, average?.value), floor);
  const width = Math.max(1, days.length);
  const totals = seriesTotals(series, days);
  const markerIndex = marker ? days.findIndex((d) => d.date === marker.date) : -1;
  const markerPct = markerIndex >= 0 ? (markerIndex / width) * 100 : null;
  // Zero is a real average (an all-zero range): draw it on the baseline.
  const avgPct =
    average && Number.isFinite(average.value) && average.value >= 0
      ? (1 - average.value / max) * 100
      : null;
  const ticks = days.length > 0 ? [0, Math.floor((days.length - 1) / 2), days.length - 1] : [];

  const onDayKey = (e: KeyboardEvent<SVGRectElement>, date: string) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    e.preventDefault();
    onDayClick?.(date);
  };

  return (
    <figure className={styles.figure}>
      <div className={styles.plot}>
        <svg
          className={styles.svg}
          viewBox={`0 0 ${width} ${HEIGHT}`}
          preserveAspectRatio="none"
          // An img's children are presentational; day buttons need a group.
          role={onDayClick ? "group" : "img"}
          aria-label={title}
        >
          {days.map((day, i) => (
            <g
              key={day.date}
              className={cx(selectedDate && day.date !== selectedDate && styles.dimmed)}
              data-date={day.date}
            >
              {stackSegments(day, series, max, HEIGHT).map((seg) => (
                <rect
                  key={seg.index}
                  className={swatchClass(seg.index)}
                  x={i + BAR_GAP / 2}
                  y={seg.y}
                  width={1 - BAR_GAP}
                  height={seg.h}
                  data-series={series[seg.index].key}
                />
              ))}
              {day.recorded && dayTotal(day, series) === 0 && (
                <rect
                  className={styles.zeroMark}
                  data-testid="chart-zero"
                  x={i + BAR_GAP / 2}
                  y={HEIGHT - ZERO_MARK}
                  width={1 - BAR_GAP}
                  height={ZERO_MARK}
                />
              )}
            </g>
          ))}
          {markerPct != null && (
            <line
              className={styles.markerLine}
              data-testid="chart-marker"
              x1={markerIndex}
              x2={markerIndex}
              y1={0}
              y2={HEIGHT}
              vectorEffect="non-scaling-stroke"
            />
          )}
          {avgPct != null && average && (
            <line
              className={styles.averageLine}
              data-testid="chart-average"
              x1={0}
              x2={width}
              y1={HEIGHT - (average.value / max) * HEIGHT}
              y2={HEIGHT - (average.value / max) * HEIGHT}
              vectorEffect="non-scaling-stroke"
            />
          )}
          {onDayClick &&
            days.map((day, i) => (
              <rect
                key={`hit-${day.date}`}
                className={styles.hit}
                x={i}
                y={0}
                width={1}
                height={HEIGHT}
                role="button"
                tabIndex={0}
                aria-pressed={selectedDate === day.date}
                aria-label={`${formatDate(day.date)}: ${formatValue(dayTotal(day, series))}`}
                data-day={day.date}
                onClick={() => onDayClick(day.date)}
                onKeyDown={(e) => onDayKey(e, day.date)}
              />
            ))}
        </svg>
        {markerPct != null && marker && (
          <span className={styles.markerLabel} style={{ "--x": `${markerPct}%` } as CSSProperties}>
            {marker.label}
          </span>
        )}
        {avgPct != null && average && (
          <span className={styles.averageLabel} style={{ "--y": `${avgPct}%` } as CSSProperties}>
            {average.label}
          </span>
        )}
      </div>
      {ticks.length > 0 && (
        <div className={styles.axis} aria-hidden="true">
          {[...new Set(ticks)].map((i) => (
            <span key={i}>{formatDate(days[i].date)}</span>
          ))}
        </div>
      )}
      <ul className={styles.legend}>
        {series.map((s, i) => (
          <li key={s.key} className={styles.legendItem} data-series={s.key}>
            <span className={cx(styles.swatch, swatchClass(i))} aria-hidden="true" />
            <span className={styles.legendLabel}>{s.label}</span>
            <span className={styles.legendTotal}>{legendTotals?.[s.key] ?? formatValue(totals[i])}</span>
          </li>
        ))}
      </ul>
    </figure>
  );
}
