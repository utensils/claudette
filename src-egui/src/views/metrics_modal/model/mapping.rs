//! The per-metric halves of [`super`]: repository series, list rows and
//! one `DetailView` per core detail.

use std::collections::HashMap;

use claudette::model::{
    ChurnCounts, ChurnDetail, CommitSessionRow, CommitsDetail, DailyPoint, FailedSessionRow,
    MetricDetail, MetricKind, MetricSplit, RepoSplit, RowList, SessionRow, SessionsDetail,
    SuccessCounts, SuccessDetail, WorkspaceLabel,
};

use crate::format::{format_count, format_elapsed_compact};
use crate::i18n::{t, tf};

use super::{
    Cell, Day, DetailView, Filters, NS, REMOVED_REPO_KEY, Row, Series, ShareItem, ShareList, Tone,
    ValueFormat, churn_text, col, format_rate, instant, local_date, success_rate,
};

// --------------------------------------------------------- repo series

/// `repoSeriesKey`: a named repository keeps its id; every removed one
/// shares [`REMOVED_REPO_KEY`].
fn repo_key_of<T>(repos: &[RepoSplit<T>]) -> impl Fn(&str) -> String + '_ {
    move |id: &str| {
        if repos
            .iter()
            .any(|r| r.repository_id == id && r.name.is_some())
        {
            id.to_string()
        } else {
            REMOVED_REPO_KEY.to_string()
        }
    }
}

/// `mergeRemovedRepos`: named splits, then every removed one pooled.
fn merge_removed<T: Copy>(repos: &[RepoSplit<T>], merge: impl Fn(T, T) -> T) -> Vec<RepoSplit<T>> {
    let mut out: Vec<RepoSplit<T>> = repos.iter().filter(|r| r.name.is_some()).cloned().collect();
    let removed: Vec<&RepoSplit<T>> = repos.iter().filter(|r| r.name.is_none()).collect();
    if let Some(first) = removed.first() {
        out.push(RepoSplit {
            repository_id: REMOVED_REPO_KEY.into(),
            name: None,
            value: removed[1..]
                .iter()
                .fold(first.value, |acc, r| merge(acc, r.value)),
            share: removed.iter().map(|r| r.share).sum(),
        });
    }
    out
}

/// `splitKeysByTotal`: series keys by total, largest first (stable).
fn keys_by_total<T>(
    daily: &[DailyPoint<T>],
    size: impl Fn(&T) -> f64,
    key_of: &impl Fn(&str) -> String,
) -> Vec<String> {
    let mut totals: Vec<(String, f64)> = Vec::new();
    for day in daily {
        for (raw, v) in &day.splits {
            let key = key_of(raw);
            match totals.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 += size(v),
                None => totals.push((key, size(v))),
            }
        }
    }
    totals.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    totals.into_iter().map(|(k, _)| k).collect()
}

fn repo_label<T>(repos: &[RepoSplit<T>], key: &str) -> String {
    repos
        .iter()
        .find(|r| r.repository_id == key)
        .and_then(|r| r.name.clone())
        .unwrap_or_else(|| t(NS, "detail_success_repo_removed").to_string())
}

/// The series for what the split can't place: a blank key, or the part of a
/// day's value its splits don't cover.
pub const UNPLACED_KEY: &str = "__unplaced__";
/// The series every key past the largest few is pooled into.
pub const OTHER_KEY: &str = "__other__";
/// Most named series before the rest pool into "Other": with it they fill
/// the chart's five swatches without reusing one.
const MAX_NAMED: usize = 4;

type Stack = (Vec<Series>, Vec<Day>);

fn series(key: &str, label: impl Into<String>) -> Series {
    Series {
        key: key.into(),
        label: label.into(),
    }
}

fn day<T>(p: &DailyPoint<T>, values: Vec<f64>) -> Day {
    Day {
        date: p.date.clone(),
        values,
        recorded: false,
    }
}

/// One unsplit series: each day's whole value.
fn total_stack<T>(daily: &[DailyPoint<T>], label: &str, size: impl Fn(&T) -> f64) -> Stack {
    let days = daily.iter().map(|p| day(p, vec![size(&p.value)]));
    (vec![series("total", label)], days.collect())
}

/// A summed metric's stacked days by the keys in each day's `splits`.
/// `key_of` folds raw keys together first (every removed repository into
/// one). Whatever the splits leave of a day's value goes to one
/// "unattributed" series, so every day's stack adds up to its value.
fn split_stack<T>(
    daily: &[DailyPoint<T>],
    size: impl Fn(&T) -> f64,
    key_of: impl Fn(&str) -> String,
    label: impl Fn(&str) -> String,
) -> Stack {
    let fold = |raw: &str| {
        if raw.is_empty() {
            String::new()
        } else {
            key_of(raw)
        }
    };
    let mut named = keys_by_total(daily, &size, &fold);
    named.retain(|k| !k.is_empty());
    if named.len() > MAX_NAMED + 1 {
        named.truncate(MAX_NAMED);
    }
    let (other, unplaced) = (named.len(), named.len() + 1);
    let mut days: Vec<Day> = daily
        .iter()
        .map(|p| {
            let mut values = vec![0.0; named.len() + 2];
            let mut placed = 0.0;
            for (raw, v) in &p.splits {
                let (key, n) = (fold(raw), size(v));
                if key.is_empty() || n <= 0.0 {
                    continue;
                }
                values[named.iter().position(|k| *k == key).unwrap_or(other)] += n;
                placed += n;
            }
            values[unplaced] = (size(&p.value) - placed).max(0.0);
            day(p, values)
        })
        .collect();
    let mut all: Vec<Series> = named.iter().map(|k| series(k, label(k))).collect();
    all.push(series(OTHER_KEY, t(NS, "detail_series_other")));
    all.push(series(UNPLACED_KEY, t(NS, "detail_series_unattributed")));
    // The two pools only show when something fell in them.
    for i in [unplaced, other] {
        if days.iter().all(|d| d.values[i] == 0.0) {
            all.remove(i);
            for d in &mut days {
                d.values.remove(i);
            }
        }
    }
    (all, days)
}

/// [`split_stack`] by repository.
fn repo_stack<T>(
    daily: &[DailyPoint<T>],
    repos: &[RepoSplit<T>],
    size: impl Fn(&T) -> f64,
) -> Stack {
    split_stack(daily, size, repo_key_of(repos), |k| repo_label(repos, k))
}

/// [`split_stack`] by workspace.
fn workspace_stack<T>(
    daily: &[DailyPoint<T>],
    workspaces: &[WorkspaceLabel],
    size: impl Fn(&T) -> f64,
) -> Stack {
    split_stack(daily, size, str::to_string, |k| {
        workspaces
            .iter()
            .find(|w| w.workspace_id == k)
            .and_then(|w| w.name.clone())
            .unwrap_or_else(|| t(NS, "detail_workspace_deleted").to_string())
    })
}

/// Product names for the backend kinds Claudette ships; any other kind shows
/// as stored. Names, so not translated.
fn backend_name(kind: &str) -> String {
    match kind {
        "anthropic" => "Claude",
        "ollama" => "Ollama",
        "openai_api" => "OpenAI API",
        "codex_subscription" => "Codex subscription",
        "codex_native" => "Codex",
        "antigravity" => "Antigravity",
        "custom_anthropic" => "Custom (Anthropic API)",
        "custom_openai" => "Custom (OpenAI API)",
        "custom_acp" => "Custom (ACP)",
        other => other,
    }
    .to_string()
}

fn legend_sums(days: &[Day], n: usize, format: ValueFormat) -> Vec<String> {
    (0..n)
        .map(|i| {
            format.format(
                days.iter()
                    .map(|d| d.values.get(i).copied().unwrap_or(0.0).max(0.0))
                    .sum(),
            )
        })
        .collect()
}

// ------------------------------------------------------------- rows

/// Why a row can't open: its workspace is gone, or its chat moved on.
const HINTS: [&str; 2] = ["detail_hint_deleted", "detail_hint_unlinked"];
const FAILED_HINTS: [&str; 2] = [
    "detail_success_hint_deleted",
    "detail_success_hint_unlinked",
];

/// `rowTarget`: a row opens only when its chat and workspace still exist.
fn target(
    chat: Option<&str>,
    workspace: Option<&str>,
    deleted: bool,
    [gone, unlinked]: [&'static str; 2],
) -> (Option<(String, String)>, Option<String>) {
    match (chat, workspace) {
        (Some(c), Some(w)) if !deleted => (Some((w.to_string(), c.to_string())), None),
        _ => {
            let key = if deleted || workspace.is_none() {
                gone
            } else {
                unlinked
            };
            (None, Some(t(NS, key).to_string()))
        }
    }
}

fn workspace_cell(name: Option<&str>) -> Option<Cell> {
    Cell::text(name.unwrap_or(t(NS, "detail_success_workspace_deleted")))
}

fn repo_cell(name: Option<&str>) -> Option<Cell> {
    Cell::text(name.unwrap_or(t(NS, "detail_success_repo_removed")))
}

fn session_row(r: &SessionRow, hints: [&'static str; 2]) -> Row {
    let (open, hint) = target(
        r.chat_session_id.as_deref(),
        r.workspace_id.as_deref(),
        r.workspace_deleted,
        hints,
    );
    Row {
        id: r.agent_session_id.clone(),
        date: local_date(&r.started_at),
        filter: None,
        cells: vec![
            workspace_cell(r.workspace_name.as_deref()),
            repo_cell(r.repository_name.as_deref()),
            Cell::text(format_count(r.turn_count as f64)),
            Cell::text(instant(&r.started_at)),
        ],
        open,
        hint,
    }
}

/// One session's commits on one day; `counts` are the metric's own columns.
fn commit_session_row(r: &CommitSessionRow, counts: Vec<Option<Cell>>) -> Row {
    let (open, hint) = target(
        r.chat_session_id.as_deref(),
        Some(&r.workspace_id),
        r.workspace_deleted,
        HINTS,
    );
    let mut cells = vec![
        workspace_cell(r.workspace_name.as_deref()),
        repo_cell(r.repository_name.as_deref()),
    ];
    cells.extend(counts);
    Row {
        // A session can commit on several days, and in no recorded session.
        id: format!(
            "{}|{}|{}|{}",
            r.workspace_id,
            r.agent_session_id.as_deref().unwrap_or(""),
            r.day,
            u8::from(r.workspace_deleted)
        ),
        date: Some(r.day.clone()),
        filter: None,
        cells,
        open,
        hint,
    }
}

/// "Showing the N … of M": what the backend's row cap left out.
fn capped<T>(key: &'static str, list: &RowList<T>) -> Option<String> {
    Some(tf(
        NS,
        key,
        &[("shown", &list.rows.len()), ("total", &list.total)],
    ))
}

/// The end reasons Claudette names; any other shows as stored.
pub fn reason_label(reason: &str) -> String {
    let key = match reason {
        "error" => "detail_success_reason_error",
        "stopped" => "detail_success_reason_stopped",
        "no_reply" => "detail_success_reason_no_reply",
        "limit" => "detail_success_reason_limit",
        "rolled_back" => "detail_success_reason_rolled_back",
        "interrupted" => "detail_success_reason_interrupted",
        other => return other.to_string(),
    };
    t(NS, key).to_string()
}

fn failed_row(r: &FailedSessionRow, with_reasons: bool) -> Row {
    let s = &r.session;
    let mut row = session_row(s, FAILED_HINTS);
    let reason = r
        .end_reason
        .as_deref()
        .filter(|e| with_reasons && !e.is_empty());
    let length = s.ended_at.as_deref().and_then(|end| {
        let a = chrono::DateTime::parse_from_rfc3339(&s.started_at).ok()?;
        let b = chrono::DateTime::parse_from_rfc3339(end).ok()?;
        let secs = (b - a).num_seconds();
        (secs >= 0).then(|| format_elapsed_compact(secs as u64))
    });
    row.filter = reason.map(str::to_string);
    row.cells = vec![
        workspace_cell(s.workspace_name.as_deref()),
        repo_cell(s.repository_name.as_deref()),
        reason.and_then(|r| Cell::text(reason_label(r))),
        Cell::text(format_count(s.turn_count as f64)),
        Cell::text(instant(&s.started_at)),
        length.and_then(Cell::text),
        s.ended_at.as_deref().and_then(|e| Cell::text(instant(e))),
    ];
    row
}

// ---------------------------------------------------------- per metric

fn sessions_view(d: &SessionsDetail, split: MetricSplit) -> DetailView {
    let mut v = DetailView::empty(ValueFormat::Count);
    let repos = merge_removed(&d.repositories, |a, b| a + b);
    let size = |n: &u64| *n as f64;
    let (series, days) = match split {
        MetricSplit::Repository => repo_stack(&d.daily, &d.repositories, size),
        MetricSplit::Model => split_stack(&d.daily, size, str::to_string, str::to_string),
        MetricSplit::BackendKind => split_stack(&d.daily, size, str::to_string, backend_name),
        _ => total_stack(&d.daily, t(NS, "metric_sessions"), size),
    };
    v.legend = legend_sums(&days, series.len(), v.format);
    v.series = series;
    v.days = days;
    v.value = Some((format_count(d.total as f64), Tone::Normal));
    v.columns = vec![
        col("session", false),
        col("repository", false),
        col("turns", true),
        col("started", false),
    ];
    let rows = d.sessions.rows.iter();
    v.rows = rows.map(|r| session_row(r, HINTS)).collect();
    v.row_total = d.sessions.total;
    v.capped_note = capped("detail_sessions_rows_capped", &d.sessions);
    v.after = repo_shares(&repos, |n| format_count(*n as f64));
    v
}

fn repo_shares<T>(repos: &[RepoSplit<T>], value: impl Fn(&T) -> String) -> Option<ShareList> {
    (!repos.is_empty()).then(|| ShareList {
        title: t(NS, "detail_cost_repos_title"),
        items: repos
            .iter()
            .map(|r| ShareItem {
                key: r.repository_id.clone(),
                label: repo_label(repos, &r.repository_id),
                value: value(&r.value),
                share: r.share,
            })
            .collect(),
    })
}

fn success_view(d: &SuccessDetail, by_repo: bool) -> DetailView {
    let mut v = DetailView::empty(ValueFormat::Percent);
    let repos = merge_removed(&d.repositories, |a, b| {
        let completed_ok = a.completed_ok + b.completed_ok;
        let ended = a.ended + b.ended;
        SuccessCounts {
            completed_ok,
            ended,
            rate: if ended > 0 {
                completed_ok as f64 / ended as f64
            } else {
                0.0
            },
        }
    });
    if by_repo {
        let key_of = repo_key_of(&d.repositories);
        let keys = keys_by_total(&d.daily, |c| c.ended as f64, &key_of);
        v.series = keys
            .iter()
            .map(|k| Series {
                key: k.clone(),
                label: repo_label(&repos, k),
            })
            .collect();
        v.days = d
            .daily
            .iter()
            .map(|p| {
                let mut values = vec![0.0; keys.len()];
                if p.value.ended > 0 {
                    for (id, c) in &p.splits {
                        let key = key_of(id);
                        if let Some(i) = keys.iter().position(|k| *k == key) {
                            values[i] += c.completed_ok as f64 / p.value.ended as f64 * 100.0;
                        }
                    }
                }
                Day {
                    date: p.date.clone(),
                    values,
                    recorded: p.value.ended > 0,
                }
            })
            .collect();
        let rates: HashMap<&str, f64> = repos
            .iter()
            .map(|r| (r.repository_id.as_str(), success_rate(&r.value)))
            .collect();
        v.legend = keys
            .iter()
            .map(|k| format_rate(rates.get(k.as_str()).copied().unwrap_or(0.0)))
            .collect();
    } else {
        v.series = vec![Series {
            key: "rate".into(),
            label: t(NS, "detail_success_series_rate").into(),
        }];
        v.days = d
            .daily
            .iter()
            .map(|p| Day {
                date: p.date.clone(),
                values: vec![if p.value.ended > 0 {
                    success_rate(&p.value) * 100.0
                } else {
                    0.0
                }],
                recorded: p.value.ended > 0,
            })
            .collect();
        v.legend = vec![format_rate(success_rate(&d.average))];
    }

    let avg = success_rate(&d.average);
    let mut context = vec![(
        tf(
            NS,
            "detail_success_context_ended",
            &[
                ("clean", &format_count(d.average.completed_ok as f64)),
                ("ended", &format_count(d.average.ended as f64)),
            ],
        ),
        Tone::Muted,
    )];
    if d.running_count > 0 {
        context.push((
            tf(
                NS,
                "detail_success_context_running",
                &[("count", &format_count(d.running_count as f64))],
            ),
            Tone::Muted,
        ));
    }
    v.value = Some((format_rate(avg), Tone::Normal));
    v.context = Some(context);
    v.average = (d.average.ended > 0).then(|| {
        (
            avg * 100.0,
            tf(
                NS,
                "detail_success_average",
                &[("value", &format_rate(avg))],
            ),
        )
    });
    v.chart_min_max = 100.0;

    let failed = &d.failed_sessions.rows;
    let with_reasons = failed
        .iter()
        .any(|r| r.end_reason.as_deref().is_some_and(|e| !e.is_empty()));
    v.columns = vec![
        col("session", false),
        col("repository", false),
        col("why", false),
        col("turns", true),
        col("started", false),
        col("length", true),
        col("ended", false),
    ];
    v.rows = failed.iter().map(|r| failed_row(r, with_reasons)).collect();
    v.row_total = d.failed_sessions.total;
    v.capped_note = Some(tf(
        NS,
        "detail_success_rows_capped",
        &[
            ("shown", &failed.len()),
            ("total", &d.failed_sessions.total),
        ],
    ));
    v.table_title = t(NS, "detail_success_table_title");
    if with_reasons {
        let mut counts: Vec<(String, u64)> = Vec::new();
        for r in failed {
            if let Some(e) = r.end_reason.as_deref().filter(|e| !e.is_empty()) {
                match counts.iter_mut().find(|(k, _)| k == e) {
                    Some(slot) => slot.1 += 1,
                    None => counts.push((e.to_string(), 1)),
                }
            }
        }
        v.filters = Some(Filters {
            all_label: t(NS, "detail_success_filter_all"),
            options: counts
                .into_iter()
                .map(|(value, n)| {
                    let label = reason_label(&value);
                    (value, label, n)
                })
                .collect(),
        });
        let total: u64 = d.reasons.iter().map(|r| r.count).sum();
        if !d.reasons.is_empty() {
            v.before = Some(ShareList {
                title: t(NS, "detail_success_reasons_title"),
                items: d
                    .reasons
                    .iter()
                    .map(|r| ShareItem {
                        key: r.reason.clone(),
                        label: reason_label(&r.reason),
                        value: format_count(r.count as f64),
                        share: if total > 0 {
                            r.count as f64 / total as f64
                        } else {
                            0.0
                        },
                    })
                    .collect(),
            });
        }
    }
    v.after = (!repos.is_empty()).then(|| ShareList {
        title: t(NS, "detail_success_repos_title"),
        items: repos
            .iter()
            .map(|r| ShareItem {
                key: r.repository_id.clone(),
                label: repo_label(&repos, &r.repository_id),
                value: tf(
                    NS,
                    "detail_success_repo_rate",
                    &[
                        ("rate", &format_rate(success_rate(&r.value))),
                        ("clean", &format_count(r.value.completed_ok as f64)),
                        ("ended", &format_count(r.value.ended as f64)),
                    ],
                ),
                share: success_rate(&r.value),
            })
            .collect(),
    });
    v
}

fn commits_view(d: &CommitsDetail, split: MetricSplit) -> DetailView {
    let mut v = DetailView::empty(ValueFormat::Count);
    let repos = merge_removed(&d.repositories, |a, b| a + b);
    let size = |n: &u64| *n as f64;
    let (series, days) = match split {
        MetricSplit::Repository => repo_stack(&d.daily, &d.repositories, size),
        MetricSplit::Workspace => workspace_stack(&d.daily, &d.workspaces, size),
        _ => total_stack(&d.daily, t(NS, "metric_commits"), size),
    };
    v.legend = legend_sums(&days, series.len(), v.format);
    v.series = series;
    v.days = days;
    v.value = Some((format_count(d.total as f64), Tone::Normal));
    let today = d.daily.last().map_or(0, |p| p.value);
    v.context = Some(vec![(
        tf(
            NS,
            "detail_context_today",
            &[("value", &format_count(today as f64))],
        ),
        Tone::Muted,
    )]);
    v.columns = vec![
        col("session", false),
        col("repository", false),
        col("commits", true),
    ];
    let rows = d.sessions.rows.iter();
    v.rows = rows
        .map(|r| commit_session_row(r, vec![Cell::text(format_count(r.commits as f64))]))
        .collect();
    v.row_total = d.sessions.total;
    v.capped_note = capped("detail_commits_rows_capped", &d.sessions);
    v.after = repo_shares(&repos, |n| format_count(*n as f64));
    v
}

/// `+a −d` for one churn pair (share-list values and the legend).
pub fn churn_pair(c: &ChurnCounts) -> String {
    format!(
        "{} {}",
        churn_text(c.additions, true),
        churn_text(c.deletions, false)
    )
}

/// Unsplit, each day stacks lines added over lines removed; split, a segment
/// is a repository's or workspace's added plus removed lines.
fn churn_view(d: &ChurnDetail, split: MetricSplit) -> DetailView {
    let mut v = DetailView::empty(ValueFormat::Count);
    let repos = merge_removed(&d.repositories, |a, b| ChurnCounts {
        additions: a.additions + b.additions,
        deletions: a.deletions + b.deletions,
    });
    let lines = |c: &ChurnCounts| (c.additions + c.deletions) as f64;
    let (series, days) = match split {
        MetricSplit::Repository => repo_stack(&d.daily, &d.repositories, lines),
        MetricSplit::Workspace => workspace_stack(&d.daily, &d.workspaces, lines),
        _ => {
            let days = d.daily.iter().map(|p| {
                let v = &p.value;
                day(p, vec![v.additions as f64, v.deletions as f64])
            });
            let all = vec![
                series("added", t(NS, "detail_col_added")),
                series("removed", t(NS, "detail_col_removed")),
            ];
            (all, days.collect())
        }
    };
    v.legend = legend_sums(&days, series.len(), v.format);
    v.series = series;
    v.days = days;
    v.value = Some((
        churn_text(d.total.additions, true),
        if d.total.additions > 0 {
            Tone::Added
        } else {
            Tone::Normal
        },
    ));
    v.context = Some(vec![(
        tf(
            NS,
            "tile_churn_context",
            &[("deletions", &churn_text(d.total.deletions, false))],
        ),
        if d.total.deletions > 0 {
            Tone::Removed
        } else {
            Tone::Muted
        },
    )]);
    v.columns = vec![
        col("session", false),
        col("repository", false),
        col("added", true),
        col("removed", true),
    ];
    let rows = d.sessions.rows.iter();
    v.rows = rows
        .map(|r| {
            let counts = vec![
                Cell::churn(r.additions, true),
                Cell::churn(r.deletions, false),
            ];
            commit_session_row(r, counts)
        })
        .collect();
    v.row_total = d.sessions.total;
    v.capped_note = capped("detail_churn_rows_capped", &d.sessions);
    v.after = repo_shares(&repos, churn_pair);
    v
}

/// The view for a loaded detail. `split` is the split it was read with.
pub fn detail_view(d: &MetricDetail, split: MetricSplit) -> DetailView {
    let by_repo = split == MetricSplit::Repository;
    match d {
        MetricDetail::Sessions(d) => sessions_view(d, split),
        MetricDetail::Success(d) => success_view(d, by_repo),
        MetricDetail::Commits(d) => commits_view(d, split),
        MetricDetail::Churn(d) => churn_view(d, split),
        // The core does not answer these yet; `unavailable_view` covers them.
        MetricDetail::Cost(_) => unavailable_view(MetricKind::Cost),
        MetricDetail::Tokens(_) => unavailable_view(MetricKind::Tokens),
    }
}

/// When the core has no query for the metric. Cost says so (React's
/// `detail_cost_unavailable`); tokens, which React leaves on an empty
/// placeholder, reads as an empty range.
pub fn unavailable_view(kind: MetricKind) -> DetailView {
    match kind {
        MetricKind::Cost => {
            let mut v = DetailView::empty(ValueFormat::Cost);
            v.unavailable = Some(t(NS, "detail_cost_unavailable"));
            v
        }
        _ => {
            let mut v = DetailView::empty(ValueFormat::Count);
            v.columns = vec![
                col("session", false),
                col("repository", false),
                col("input", true),
                col("output", true),
                col("cached", true),
            ];
            v
        }
    }
}
