import { invoke } from "@tauri-apps/api/core";
import type {
  AnalyticsMetrics,
  DashboardMetrics,
  MetricDetail,
  MetricKind,
  MetricSplit,
  MetricsRange,
  SessionCostSummary,
  UsageBreakdown,
  UsageRange,
  WorkspaceMetrics,
  WorkspaceUsageTotals,
} from "../../types/metrics";

// `range` is optional on every metrics command. It is sent only when the
// caller passes one, so the payload is unchanged for callers (and Rust
// builds) that don't know about it. On the Rust side it is an
// `Option<MetricsRange>` argument; `None` keeps the current fixed windows.

export function getDashboardMetrics(range?: MetricsRange): Promise<DashboardMetrics> {
  return range === undefined
    ? invoke("get_dashboard_metrics")
    : invoke("get_dashboard_metrics", { range });
}

export function getWorkspaceMetricsBatch(
  ids: string[]
): Promise<Record<string, WorkspaceMetrics>> {
  return invoke("get_workspace_metrics_batch", { ids });
}

export function getAnalyticsMetrics(range?: MetricsRange): Promise<AnalyticsMetrics> {
  return range === undefined
    ? invoke("get_analytics_metrics")
    : invoke("get_analytics_metrics", { range });
}

/**
 * Cost, token and chat totals per workspace, keyed by workspace id.
 * Tauri maps the `workspaceIds` key to the Rust `workspace_ids` argument.
 */
export function getWorkspaceUsageTotals(
  workspaceIds: string[],
  range?: MetricsRange,
): Promise<Record<string, WorkspaceUsageTotals>> {
  return range === undefined
    ? invoke("get_workspace_usage_totals", { workspaceIds })
    : invoke("get_workspace_usage_totals", { workspaceIds, range });
}

/**
 * Drill-down for one dashboard metric. Omitting `range` means all time (not
 * the dashboard's fixed windows); omitting `splitBy` leaves the daily series
 * unsplit. `cost` and `tokens` currently reject with a "not available" error.
 */
export function getMetricDetail(
  metric: MetricKind,
  range?: MetricsRange,
  splitBy?: MetricSplit,
): Promise<MetricDetail> {
  return invoke("get_metric_detail", {
    metric,
    ...(range === undefined ? {} : { range }),
    ...(splitBy === undefined ? {} : { splitBy }),
  });
}

export function getUsageBreakdown(range: UsageRange): Promise<UsageBreakdown> {
  return invoke("get_usage_breakdown", { range });
}

export function getSessionCost(chatSessionId: string): Promise<SessionCostSummary> {
  return invoke("get_session_cost", { chatSessionId });
}
