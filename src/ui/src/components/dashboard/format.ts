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
