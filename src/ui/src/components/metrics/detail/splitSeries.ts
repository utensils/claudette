import type { DailyPoint } from "../../../types/metrics";
import type { StackDay, StackSeries } from "../primitives/stackedDaily";
import { splitKeysByTotal } from "./sessionRows";

/** The series for what the split can't place: a blank key, or the part of a
 *  day's value its splits don't cover. */
export const UNPLACED_KEY = "__unplaced__";
/** The series every key past the largest few is pooled into. */
export const OTHER_KEY = "__other__";
/** Most named series before the rest are pooled into "Other": with "Other"
 *  that fills the chart's five swatches without reusing one. */
export const MAX_NAMED_SERIES = 4;

export interface SplitLabels {
  /** A series key's name. */
  label: (key: string) => string;
  /** Name of the series for values the split can't place. */
  unplaced: string;
  /** Name of the series for keys past `MAX_NAMED_SERIES`. */
  other: string;
}

/**
 * A summed metric's stacked days, split by the keys in each day's
 * `splits`. `keyOf` folds raw keys together first (every removed
 * repository into one). The largest `MAX_NAMED_SERIES` keys get their own
 * series and the rest pool into "Other". A blank key, and whatever the
 * splits leave of a day's value, goes to one "unplaced" series, so every
 * day's stack adds up to its value.
 */
export function splitStack<T>(
  daily: readonly DailyPoint<T>[],
  size: (v: T) => number,
  labels: SplitLabels,
  keyOf: (key: string) => string = (key) => key,
): { series: StackSeries[]; days: StackDay[] } {
  const ranked = splitKeysByTotal(daily, size, (raw) => (raw === "" ? "" : keyOf(raw))).filter((k) => k !== "");
  const named = new Set(ranked.length > MAX_NAMED_SERIES + 1 ? ranked.slice(0, MAX_NAMED_SERIES) : ranked);
  const seriesKey = (raw: string) => {
    if (raw === "") return UNPLACED_KEY;
    const key = keyOf(raw);
    return named.has(key) ? key : OTHER_KEY;
  };

  let otherSeen = false;
  let unplacedSeen = false;
  const days: StackDay[] = daily.map((p) => {
    const values: Record<string, number> = {};
    let placed = 0;
    for (const [raw, v] of Object.entries(p.splits)) {
      const n = size(v);
      if (!(n > 0)) continue;
      const key = seriesKey(raw);
      if (key === UNPLACED_KEY) continue;
      if (key === OTHER_KEY) otherSeen = true;
      values[key] = (values[key] ?? 0) + n;
      placed += n;
    }
    const rest = size(p.value) - placed;
    if (rest > 0) {
      values[UNPLACED_KEY] = rest;
      unplacedSeen = true;
    }
    return { date: p.date, values };
  });

  const series: StackSeries[] = [...named].map((key) => ({ key, label: labels.label(key) }));
  if (otherSeen) series.push({ key: OTHER_KEY, label: labels.other });
  if (unplacedSeen) series.push({ key: UNPLACED_KEY, label: labels.unplaced });
  return { series, days };
}

/** One unsplit series: each day's whole value. */
export function totalStack<T>(
  daily: readonly DailyPoint<T>[],
  size: (v: T) => number,
  key: string,
  label: string,
): { series: StackSeries[]; days: StackDay[] } {
  return {
    series: [{ key, label }],
    days: daily.map((p) => ({ date: p.date, values: { [key]: size(p.value) } })),
  };
}
