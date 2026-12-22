import { WEEKDAYS, type PlanSpec } from "./types";

/** Most columns the axis draws; steps past it are clipped. */
export const PLAN_MAX_COLUMNS = 60;
const MIN_DAY_COLUMNS = 5;
const MIN_WEEK_COLUMNS = 4;

export interface PlanBar {
  /** 0-based first column, and how many columns it spans (both clipped to the axis). */
  startCol: number;
  span: number;
}

export interface PlanLayout {
  columns: number;
  /** What each column stands for: a weekday index (0 = Monday) or a week offset. */
  columnIds: number[];
  /** Now's position along the axis, 0..1: today's column plus how far
   *  through the local day it is. */
  today: number;
  bars: PlanBar[];
  /** True when the axis is Mon..Sun of this week rather than counting from today. */
  weekdayAxis: boolean;
}

/** Monday = 0 .. Sunday = 6. */
export function weekdayIndex(date: Date): number {
  return (date.getDay() + 6) % 7;
}

/** How far through its local day `date` is, 0..1. */
export function dayFraction(date: Date): number {
  return (date.getHours() * 3600 + date.getMinutes() * 60 + date.getSeconds()) / 86400;
}

/**
 * Where steps and the today line sit. Pure: `now` comes from the host.
 * Day plans with a weekday-named start use Mon..Sun of this week as the axis;
 * otherwise the axis counts days from today. Integer starts are offsets from
 * today (days) or from this week (weeks).
 */
export function planLayout(spec: PlanSpec, now: Date): PlanLayout {
  const todayIdx = weekdayIndex(now);
  // The line marks the current moment, not the middle of today's column.
  const moment = dayFraction(now);
  if (spec.unit === "week") {
    const raw = spec.steps.map((s) => ({ start: s.start as number, span: s.length }));
    const columns = clampColumns(Math.max(MIN_WEEK_COLUMNS, ...raw.map((r) => r.start + r.span)));
    return {
      columns,
      columnIds: Array.from({ length: columns }, (_, i) => i),
      today: (todayIdx + moment) / 7 / columns,
      bars: raw.map((r) => clip(r.start, r.span, columns)),
      weekdayAxis: false,
    };
  }
  const weekdayAxis = spec.steps.some((s) => typeof s.start === "string");
  const origin = weekdayAxis ? todayIdx : 0;
  const raw = spec.steps.map((s) => ({
    start: typeof s.start === "string" ? WEEKDAYS.indexOf(s.start) : origin + s.start,
    span: s.length,
  }));
  const columns = clampColumns(Math.max(MIN_DAY_COLUMNS, ...raw.map((r) => r.start + r.span)));
  const first = weekdayAxis ? 0 : todayIdx;
  return {
    columns,
    columnIds: Array.from({ length: columns }, (_, i) => (first + i) % 7),
    today: (origin + moment) / columns,
    bars: raw.map((r) => clip(r.start, r.span, columns)),
    weekdayAxis,
  };
}

function clampColumns(n: number): number {
  return Math.min(PLAN_MAX_COLUMNS, n);
}

function clip(start: number, span: number, columns: number): PlanBar {
  const startCol = Math.min(start, columns);
  return { startCol, span: Math.max(0, Math.min(span, columns - startCol)) };
}
