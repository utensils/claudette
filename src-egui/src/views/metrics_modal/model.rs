//! Pure mapping from the core `MetricDetail` to what the modal paints:
//! headline, stacked daily series, share lists and the session table. It covers the success, session and table details, plus the sessions, commits and churn details
//! the core already answers.

use claudette::model::{MetricKind, MetricSplit, SuccessCounts};

use crate::format::{format_churn, format_cost, format_count};
use crate::i18n::{t, tf};

mod mapping;
pub use mapping::{detail_view, unavailable_view};

const NS: &str = "dashboard";

/// The one series key every removed repository shares (`REMOVED_REPO_KEY`).
pub const REMOVED_REPO_KEY: &str = "removed-repository";

/// How a cell, a context line or the headline is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    /// `--diff-added-text`.
    Added,
    /// `--diff-removed-text`.
    Removed,
}

/// How chart values read in legends and day tooltips (`formatValue`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueFormat {
    Count,
    /// Daily values are percentages: 67 reads "67%".
    Percent,
    Cost,
}

impl ValueFormat {
    pub fn format(self, n: f64) -> String {
        match self {
            Self::Count => format_count(n),
            Self::Percent => format_rate(n / 100.0),
            Self::Cost => format_cost(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub key: &'static str,
    pub label: &'static str,
    /// Right-aligned mono figures.
    pub numeric: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub text: String,
    pub tone: Tone,
}

impl Cell {
    fn text(s: impl Into<String>) -> Option<Self> {
        let s = s.into();
        (!s.trim().is_empty()).then_some(Self {
            text: s,
            tone: Tone::Normal,
        })
    }

    fn churn(n: u64, added: bool) -> Option<Self> {
        Some(Self {
            text: churn_text(n, added),
            tone: match (n, added) {
                (0, _) => Tone::Normal,
                (_, true) => Tone::Added,
                (_, false) => Tone::Removed,
            },
        })
    }
}

/// One list row. `cells` line up with the view's `columns`; `None` is an
/// empty cell (drawn as a dash, and a column empty in every row is hidden).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    /// Local `YYYY-MM-DD`, for the chart's day filter.
    pub date: Option<String>,
    /// The row's value for the filter chips.
    pub filter: Option<String>,
    pub cells: Vec<Option<Cell>>,
    /// `(workspace_id, chat_session_id)` when the session can be opened.
    pub open: Option<(String, String)>,
    /// Why an unopenable row can't be opened.
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    pub date: String,
    /// One value per series, in series order.
    pub values: Vec<f64>,
    /// The day has data even if every value is zero.
    pub recorded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShareItem {
    pub key: String,
    pub label: String,
    pub value: String,
    /// Bar length in `[0, 1]`.
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShareList {
    pub title: &'static str,
    pub items: Vec<ShareItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Filters {
    pub all_label: &'static str,
    /// `(value, label, count)`.
    pub options: Vec<(String, String, u64)>,
}

/// Everything the frame draws for one range and split (`MetricDetailData`).
#[derive(Debug, Clone, PartialEq)]
pub struct DetailView {
    /// Header number; `None` falls back to the dashboard's figure.
    pub value: Option<(String, Tone)>,
    /// Context lines under the number; `None` falls back like `value`.
    pub context: Option<Vec<(String, Tone)>>,
    pub series: Vec<Series>,
    pub days: Vec<Day>,
    /// Legend figure per series, in series order.
    pub legend: Vec<String>,
    /// Dashed average line: value and label.
    pub average: Option<(f64, String)>,
    /// Lowest top for the chart's scale (100 for a rate).
    pub chart_min_max: f64,
    pub format: ValueFormat,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// Rows that matched before the backend capped `rows`.
    pub row_total: u64,
    pub capped_note: Option<String>,
    pub table_title: &'static str,
    pub filters: Option<Filters>,
    /// Between the chart and the list.
    pub before: Option<ShareList>,
    /// After the list.
    pub after: Option<ShareList>,
    /// No data source yet: the chart slot shows this and no list is drawn.
    pub unavailable: Option<&'static str>,
}

impl DetailView {
    fn empty(format: ValueFormat) -> Self {
        Self {
            value: None,
            context: None,
            series: Vec::new(),
            days: Vec::new(),
            legend: Vec::new(),
            average: None,
            chart_min_max: 0.0,
            format,
            columns: Vec::new(),
            rows: Vec::new(),
            row_total: 0,
            capped_note: None,
            table_title: t(NS, "detail_table_title"),
            filters: None,
            before: None,
            after: None,
            unavailable: None,
        }
    }
}

// ------------------------------------------------------------ formatting

/// `formatChurn`: "+12" / "−3" with a real U+2212 minus; zero has no sign.
pub fn churn_text(n: u64, added: bool) -> String {
    format_churn(n as f64, added)
}

/// `formatRate`: a rate in `[0, 1]` as a whole percentage.
pub fn format_rate(rate: f64) -> String {
    let r = if rate.is_finite() {
        rate.clamp(0.0, 1.0)
    } else {
        0.0
    };
    format!("{}%", (r * 100.0).round() as i64)
}

fn success_rate(c: &SuccessCounts) -> f64 {
    if c.ended > 0 {
        c.completed_ok as f64 / c.ended as f64
    } else {
        0.0
    }
}

fn parse_utc(iso: &str) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.with_timezone(&chrono::Local))
}

/// `localDate`: the local `YYYY-MM-DD` of an RFC3339 timestamp.
pub fn local_date(iso: &str) -> Option<String> {
    parse_utc(iso).map(|d| d.format("%Y-%m-%d").to_string())
}

/// `monthDay().instant`: "Dec 19" in local time.
fn instant(iso: &str) -> String {
    parse_utc(iso).map_or_else(|| iso.to_string(), |d| d.format("%b %-d").to_string())
}

// ---------------------------------------------------------- config

/// The modal's range picker (`DETAIL_RANGES`): `None` is "All".
pub fn ranges() -> [(Option<claudette::metrics::MetricsRange>, &'static str); 4] {
    use claudette::metrics::MetricsRange as R;
    [
        (Some(R::Today), t(NS, "range_today")),
        (Some(R::SevenDays), t(NS, "range_7d")),
        (Some(R::ThirtyDays), t(NS, "range_30d")),
        (None, t(NS, "range_all")),
    ]
}

/// "Split by" choices: what `get_metric_detail` accepts for the metric,
/// first one the default. Cost keeps React's list even though the core
/// answers "not available" for every split.
pub fn split_options(kind: MetricKind) -> Vec<(MetricSplit, &'static str)> {
    let none = (MetricSplit::None, t(NS, "detail_success_split_none"));
    let repo = (MetricSplit::Repository, t(NS, "detail_split_repository"));
    match kind {
        MetricKind::Success => vec![none, repo],
        MetricKind::Sessions => vec![
            repo,
            (MetricSplit::BackendKind, t(NS, "detail_split_backend")),
            (MetricSplit::Model, t(NS, "detail_split_model")),
            none,
        ],
        MetricKind::Commits | MetricKind::Churn => vec![
            repo,
            (MetricSplit::Workspace, t(NS, "detail_split_workspace")),
            none,
        ],
        MetricKind::Cost => vec![
            (MetricSplit::Model, t(NS, "detail_split_model")),
            (MetricSplit::BackendKind, t(NS, "detail_split_backend")),
            repo,
            (MetricSplit::Effort, t(NS, "detail_split_effort")),
        ],
        MetricKind::Tokens => vec![
            (MetricSplit::Model, t(NS, "detail_split_model")),
            (MetricSplit::BackendKind, t(NS, "detail_split_backend")),
            repo,
        ],
    }
}

pub fn title(kind: MetricKind) -> &'static str {
    match kind {
        MetricKind::Sessions => t(NS, "metric_sessions"),
        MetricKind::Success => t(NS, "metric_success"),
        MetricKind::Commits => t(NS, "metric_commits"),
        MetricKind::Churn => t(NS, "metric_churn"),
        MetricKind::Cost => t(NS, "metric_cost"),
        MetricKind::Tokens => t(NS, "metric_tokens"),
    }
}

fn col(key: &'static str, numeric: bool) -> Column {
    let label = match key {
        "session" => t(NS, "detail_col_session"),
        "repository" => t(NS, "detail_col_repository"),
        "why" => t(NS, "detail_col_why"),
        "turns" => t(NS, "detail_col_turns"),
        "started" => t(NS, "detail_col_started"),
        "length" => t(NS, "detail_col_length"),
        "ended" => t(NS, "detail_col_ended"),
        "added" => t(NS, "detail_col_added"),
        "removed" => t(NS, "detail_col_removed"),
        "input" => t(NS, "detail_col_input"),
        "output" => t(NS, "detail_col_output"),
        "cached" => t(NS, "detail_col_cached"),
        "models" => t(NS, "detail_col_models"),
        "cost_source" => t(NS, "detail_col_cost_source"),
        "cost" => t(NS, "detail_col_cost"),
        _ => t(NS, "detail_col_commits"),
    };
    Column {
        key,
        label,
        numeric,
    }
}

/// `metricHeadline`: the tile's number and context from the dashboard's
/// metrics, which describe the dashboard's range only.
pub fn headline(
    kind: MetricKind,
    m: Option<&claudette::model::DashboardMetrics>,
) -> ((String, Tone), Vec<(String, Tone)>) {
    let muted = |s: String| vec![(s, Tone::Muted)];
    let n = |v: f64| format_count(v);
    match kind {
        MetricKind::Sessions => (
            (n(m.map_or(0.0, |m| m.sessions_today as f64)), Tone::Normal),
            muted(tf(
                NS,
                "tile_sessions_context",
                &[("count", &m.map_or(0, |m| m.active_sessions))],
            )),
        ),
        MetricKind::Success => (
            (
                format_rate(m.map_or(0.0, |m| m.success_rate_30d as f64)),
                Tone::Normal,
            ),
            muted(t(NS, "tile_success_context").to_string()),
        ),
        MetricKind::Commits => {
            let today = m
                .and_then(|m| m.commits_daily_14d.last().copied())
                .unwrap_or(0);
            (
                (n(m.map_or(0.0, |m| m.commits_today as f64)), Tone::Normal),
                muted(tf(
                    NS,
                    "detail_context_today",
                    &[("value", &n(today as f64))],
                )),
            )
        }
        MetricKind::Churn => {
            let adds = m.map_or(0, |m| m.additions_7d);
            let dels = m.map_or(0, |m| m.deletions_7d);
            (
                (
                    churn_text(adds, true),
                    if adds > 0 { Tone::Added } else { Tone::Normal },
                ),
                vec![(
                    tf(
                        NS,
                        "tile_churn_context",
                        &[("deletions", &churn_text(dels, false))],
                    ),
                    if dels > 0 { Tone::Removed } else { Tone::Muted },
                )],
            )
        }
        MetricKind::Cost => {
            let today = m
                .and_then(|m| m.cost_daily_30d.last().copied())
                .unwrap_or(0.0);
            (
                (format_cost(m.map_or(0.0, |m| m.cost_30d_usd)), Tone::Normal),
                muted(tf(
                    NS,
                    "detail_context_today",
                    &[("value", &format_cost(today))],
                )),
            )
        }
        MetricKind::Tokens => {
            let input = m.map_or(0, |m| m.total_input_tokens_30d) as f64;
            let output = m.map_or(0, |m| m.total_output_tokens_30d) as f64;
            let mut ctx = tf(
                NS,
                "tile_tokens_context",
                &[("input", &n(input)), ("output", &n(output))],
            );
            if input + output > 0.0 {
                let pct = (m.map_or(0.0, |m| m.cache_hit_rate_30d as f64) * 100.0).round() as i64;
                ctx.push_str(&tf(NS, "tile_tokens_cached", &[("percent", &pct)]));
            }
            ((n(input + output), Tone::Normal), muted(ctx))
        }
    }
}

// -------------------------------------------------------------- table

/// Rows for the selected day and filter chip (`rowsForDay` + `rowsForFilter`).
pub fn filtered_rows<'a>(rows: &'a [Row], day: Option<&str>, filter: Option<&str>) -> Vec<&'a Row> {
    rows.iter()
        .filter(|r| day.is_none_or(|d| r.date.as_deref() == Some(d)))
        .filter(|r| filter.is_none_or(|f| r.filter.as_deref() == Some(f)))
        .collect()
}

/// `visibleColumns`: indices of columns with a value in at least one row.
pub fn visible_columns(columns: &[Column], rows: &[&Row]) -> Vec<usize> {
    (0..columns.len())
        .filter(|i| {
            rows.iter()
                .any(|r| r.cells.get(*i).is_some_and(Option::is_some))
        })
        .collect()
}

fn csv_field(text: &str, guard: bool) -> String {
    let guarded = if guard && text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if guarded.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// `toCsv`: RFC 4180, header first, CRLF lines. Text cells that would run
/// as a spreadsheet formula get a leading quote; figures are left alone.
pub fn to_csv(columns: &[Column], shown: &[usize], rows: &[&Row]) -> String {
    let header = shown
        .iter()
        .map(|i| csv_field(columns[*i].label, true))
        .collect::<Vec<_>>()
        .join(",");
    let mut lines = vec![header];
    for r in rows {
        lines.push(
            shown
                .iter()
                .map(|i| {
                    let cell = r.cells.get(*i).and_then(Option::as_ref);
                    let guard =
                        cell.is_some_and(|c| c.tone == Tone::Normal) && !columns[*i].numeric;
                    csv_field(cell.map_or("", |c| c.text.as_str()), guard)
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines.join("\r\n")
}

/// The y-axis top: the tallest day or the average, at least `floor`, never 0.
pub fn chart_max(days: &[Day], average: Option<f64>, floor: f64) -> f64 {
    let tallest = days
        .iter()
        .map(|d| d.values.iter().filter(|v| v.is_finite() && **v > 0.0).sum())
        .fold(0.0_f64, f64::max);
    let top = tallest.max(average.filter(|a| a.is_finite()).unwrap_or(0.0));
    let top = if top > 0.0 { top } else { 1.0 };
    top.max(floor)
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
