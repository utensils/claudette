import type { ReactNode } from "react";
import type { MetricsRange } from "../../../types/metrics";
import type { StackDay, StackSeries } from "../primitives/stackedDaily";

/** The six dashboard tiles, in strip order. */
export const METRIC_KEYS = ["sessions", "success", "commits", "churn", "cost", "tokens"] as const;
export type MetricKey = (typeof METRIC_KEYS)[number];

/** The modal's own range: the dashboard's ranges plus "all". Held in the
 *  modal only; it never writes the dashboard's range. */
export type DetailRange = MetricsRange | "all";
export const DETAIL_RANGES: readonly DetailRange[] = ["today", "7d", "30d", "all"];

export type CellValue = string | number | null | undefined;

/** One session in the detail table. `date` (`YYYY-MM-DD`) lets a chart
 *  day click filter the list. */
export interface DetailRow {
  id: string;
  workspaceId: string;
  sessionId: string;
  date?: string;
  cells: Readonly<Record<string, CellValue>>;
  /** `false` when the row's session can't be opened (deleted workspace or
   *  chat): shown, but not clickable. Defaults to openable. */
  openable?: boolean;
  /** Why an unopenable row can't be opened, shown under its first cell. */
  hint?: string;
  /** The row's value for `MetricDetailData.filters`. */
  filter?: string;
}

export interface DetailColumn {
  key: string;
  label: string;
  /** Right-aligned mono figures. */
  numeric?: boolean;
  /** Plain-text value for the cell and for CSV. Defaults to `String(v)`. */
  format?: (value: string | number) => string;
}

export interface SplitOption {
  value: string;
  label: string;
}

export interface MetricDetailQuery {
  range: DetailRange;
  split: string;
}

/** What a loader answers for one range and split. */
export interface MetricDetailData {
  /** Header number for this range; omitted, the frame falls back. */
  value?: ReactNode;
  /** One or two context lines under the number. */
  context?: readonly ReactNode[];
  series: readonly StackSeries[];
  days: readonly StackDay[];
  marker?: { date: string; label: string };
  average?: { value: number; label: string };
  rows: readonly DetailRow[];
  /** Legend figure per series key, in place of the summed daily values
   *  (a rate's total is not the sum of its days). */
  legendTotals?: Readonly<Record<string, string>>;
  /** Lowest top for the chart's scale (100 for a percentage). */
  chartMax?: number;
  /** How many rows matched in all, when the backend capped `rows`
   *  (`RowList.total`). Defaults to `rows.length`. */
  rowTotal?: number;
  /** Shown under the list when `rowTotal` exceeds the rows loaded: says
   *  the day and chip filters cover only the loaded rows. */
  rowsCappedNote?: string;
  /** Title over the list; defaults to "Sessions". */
  tableTitle?: string;
  /** Filter chips over the list, matched against `DetailRow.filter`. */
  filters?: DetailFilters;
  /** Extra sections between the chart and the list, and after the list. */
  beforeTable?: ReactNode;
  afterTable?: ReactNode;
  /** Set when the metric has no data source yet: the chart slot shows this
   *  message and no list is drawn. */
  unavailable?: ReactNode;
}

export interface DetailFilters {
  /** Accessible name for the chip group. */
  label: string;
  /** The chip that clears the filter. */
  allLabel: string;
  options: readonly { value: string; label: string; count?: number }[];
}

export type MetricDetailLoader = (query: MetricDetailQuery) => Promise<MetricDetailData>;

export const EMPTY_DETAIL: MetricDetailData = { series: [], days: [], rows: [] };

/** The `activeModal` name for a tile's detail modal (see ModalRouter). */
export const METRIC_DETAIL_MODAL = "metricDetail";

/** `modalData` for a tile's detail modal, opened at the dashboard's range. */
export function metricDetailModalData(metric: MetricKey, range: DetailRange) {
  return { metric, range };
}
