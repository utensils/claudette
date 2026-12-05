import type { MetricsRange } from "../../types/metrics";

/** dashboard.json key for a range's short name ("7 days"). */
export function rangeLabelKey(range: MetricsRange) {
  return range === "today" ? "range_today" : range === "7d" ? "range_7d" : "range_30d";
}

/** dashboard.json key for a range in running text ("last 7 days"). */
export function rangeProseKey(range: MetricsRange) {
  return range === "today"
    ? "analytics_range_today"
    : range === "7d"
      ? "analytics_range_7d"
      : "analytics_range_30d";
}

/** Real minus sign for churn and other negative figures. */
export const MINUS = "−";

/** $0.42, $58.71, $412, $1.24k. */
export function formatUsd(n: number): string {
  if (n >= 1000) return `$${(n / 1000).toFixed(2)}k`;
  if (n >= 100) return `$${n.toFixed(0)}`;
  return `$${n.toFixed(2)}`;
}

/** 412, 1.1k, 38.2k, 1.2M. */
export function formatCount(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  return String(n);
}
