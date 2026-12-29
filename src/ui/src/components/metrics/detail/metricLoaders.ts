import type { TFunction } from "i18next";
import { getMetricDetail } from "../../../services/tauri/metrics";
import { churnDetailData, commitsDetailData } from "./commitsDetail";
import { costDetailData } from "./costDetail";
import { isNotAvailable, wireRange, wireSplit } from "./sessionRows";
import { sessionsDetailData } from "./sessionsDetail";
import { successDetailData } from "./successDetail";
import { EMPTY_DETAIL, type MetricDetailLoader, type MetricKey } from "./types";

function monthDay(lang: string) {
  const fmt = new Intl.DateTimeFormat(lang, { month: "short", day: "numeric" });
  return {
    /** An RFC3339 timestamp, in local time. */
    instant: (iso: string) => {
      const d = new Date(iso);
      return Number.isNaN(d.getTime()) ? iso : fmt.format(d);
    },
    /** A local `YYYY-MM-DD` date, without a timezone shift. */
    date: (ymd: string) => {
      const [y, m, d] = ymd.split("-").map(Number);
      return y && m && d ? fmt.format(new Date(y, m - 1, d)) : ymd;
    },
  };
}

function unexpected(metric: string): never {
  throw new Error(`get_metric_detail answered a different metric than '${metric}'`);
}

/**
 * The loader for a tile's detail modal, or undefined while that metric's
 * modal has no data source of its own (tokens). Cost answers "not available" until
 * per-turn usage is recorded: it then shows an unavailable state, never
 * made-up numbers. Other failures still reject, so the frame shows its error.
 */
export function metricDetailLoader(
  metric: MetricKey,
  t: TFunction<"dashboard">,
  lang: string,
): MetricDetailLoader | undefined {
  const dates = monthDay(lang);
  switch (metric) {
    case "sessions":
      return async ({ range, split }) => {
        const d = await getMetricDetail("sessions", wireRange(range), wireSplit(split));
        return d.metric === "sessions" ? sessionsDetailData(d, split, t, dates.instant) : unexpected(metric);
      };
    case "commits":
      return async ({ range, split }) => {
        const d = await getMetricDetail("commits", wireRange(range), wireSplit(split));
        return d.metric === "commits" ? commitsDetailData(d, split, t) : unexpected(metric);
      };
    case "churn":
      return async ({ range, split }) => {
        const d = await getMetricDetail("churn", wireRange(range), wireSplit(split));
        return d.metric === "churn" ? churnDetailData(d, split, t) : unexpected(metric);
      };
    case "success":
      return async ({ range, split }) => {
        const d = await getMetricDetail("success", wireRange(range), wireSplit(split));
        return d.metric === "success" ? successDetailData(d, split, t, dates.instant) : unexpected(metric);
      };
    case "cost":
      return async ({ range, split }) => {
        try {
          const d = await getMetricDetail("cost", wireRange(range), wireSplit(split));
          return d.metric === "cost" ? costDetailData(d, split, t, dates.date) : unexpected(metric);
        } catch (e) {
          if (isNotAvailable(e)) return { ...EMPTY_DETAIL, unavailable: t("detail_cost_unavailable") };
          throw e;
        }
      };
    default:
      return undefined;
  }
}
