/** One series in a stacked daily chart ("Opus 5.5", "seed-shop"). */
export interface StackSeries {
  key: string;
  label: string;
}

/** One day: `date` is `YYYY-MM-DD`; `values` is keyed by series key. A
 *  missing key counts as zero. */
export interface StackDay {
  date: string;
  values: Readonly<Record<string, number>>;
  /** The day has data even if every value is zero (every session that ended
   *  failed): the chart marks it on the baseline so it doesn't read as a day
   *  with nothing in it. */
  recorded?: boolean;
}

/** Neutral swatch classes cycle after this many series. */
export const SERIES_SWATCHES = 5;

function finite(n: number | undefined): number {
  return typeof n === "number" && Number.isFinite(n) && n > 0 ? n : 0;
}

/** Sum of every series on one day. */
export function dayTotal(day: StackDay, series: readonly StackSeries[]): number {
  return series.reduce((sum, s) => sum + finite(day.values[s.key]), 0);
}

/** Per-series totals across all days, in `series` order (legend totals). */
export function seriesTotals(series: readonly StackSeries[], days: readonly StackDay[]): number[] {
  return series.map((s) => days.reduce((sum, d) => sum + finite(d.values[s.key]), 0));
}

/** The y-axis top: the tallest day, or the average line if it's higher;
 *  never zero so empty charts don't divide by it. */
export function chartMax(
  series: readonly StackSeries[],
  days: readonly StackDay[],
  average?: number,
): number {
  const tallest = days.reduce((max, d) => Math.max(max, dayTotal(d, series)), 0);
  const top = Math.max(tallest, finite(average));
  return top > 0 ? top : 1;
}

/** Each series' segment on one day, bottom to top: `[y, height]` in a
 *  0..`height` box where 0 is the top. Zero-height segments are dropped. */
export function stackSegments(
  day: StackDay,
  series: readonly StackSeries[],
  max: number,
  height: number,
): { index: number; y: number; h: number }[] {
  const out: { index: number; y: number; h: number }[] = [];
  let base = height;
  series.forEach((s, index) => {
    const v = finite(day.values[s.key]);
    if (v === 0) return;
    const h = (v / max) * height;
    base -= h;
    out.push({ index, y: base, h });
  });
  return out;
}
