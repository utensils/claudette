use std::collections::HashMap;

use claudette::metrics::{self, MetricsRange, WorkspaceUsageTotals};
use claudette::model::usage_breakdown::{UsageBreakdown, UsageRange};
use claudette::model::{
    AnalyticsMetrics, DashboardMetrics, MetricDetail, MetricKind, MetricSplit, WorkspaceMetrics,
};
use claudette::usage::session_cost::{self, SessionCostSummary};
use claudette::usage::turn_usage_metrics;
use tauri::State;

use crate::state::AppState;

#[tauri::command]
pub async fn get_dashboard_metrics(
    range: Option<MetricsRange>,
    state: State<'_, AppState>,
) -> Result<DashboardMetrics, String> {
    metrics::dashboard_metrics_in_range(&state.db_path, range).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_workspace_metrics_batch(
    ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<HashMap<String, WorkspaceMetrics>, String> {
    metrics::workspace_metrics_batch(&state.db_path, &ids).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_analytics_metrics(
    range: Option<MetricsRange>,
    state: State<'_, AppState>,
) -> Result<AnalyticsMetrics, String> {
    metrics::analytics_metrics_in_range(&state.db_path, range).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_workspace_usage_totals(
    workspace_ids: Vec<String>,
    range: Option<MetricsRange>,
    state: State<'_, AppState>,
) -> Result<HashMap<String, WorkspaceUsageTotals>, String> {
    metrics::workspace_usage_totals(&state.db_path, &workspace_ids, range)
        .map_err(|e| e.to_string())
}

/// Drill-down for one dashboard metric. `range: None` is all time.
#[tauri::command]
pub async fn get_metric_detail(
    metric: MetricKind,
    range: Option<MetricsRange>,
    split_by: Option<MetricSplit>,
    state: State<'_, AppState>,
) -> Result<MetricDetail, String> {
    metrics::metric_detail(&state.db_path, metric, range, split_by).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_usage_breakdown(
    range: UsageRange,
    state: State<'_, AppState>,
) -> Result<UsageBreakdown, String> {
    turn_usage_metrics::usage_breakdown(&state.db_path, range).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_session_cost(
    chat_session_id: String,
    state: State<'_, AppState>,
) -> Result<SessionCostSummary, String> {
    session_cost::session_cost(&state.db_path, &chat_session_id).map_err(|e| e.to_string())
}
