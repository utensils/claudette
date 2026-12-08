//! Drill-down queries behind the dashboard's metric tiles
//! (`get_metric_detail`). Kept out of `metrics.rs`, which is already large.
//!
//! Each metric uses exactly the window and live+deleted union of the
//! dashboard figure it drills into, so a detail's headline equals the tile:
//!
//! - **sessions**: [`MERGED_SESSIONS_CTE`] (live sessions, row-level deleted
//!   sessions, and frozen summaries of workspaces deleted before row-level
//!   rows were kept), `started_at` from the range's first local day up to
//!   the start of tomorrow. Matches `sessions_today`.
//! - **success**: the same union, ended sessions only, `started_at` from the
//!   range's first local day with no upper bound. Matches `success_rate_30d`.
//! - **commits / churn**: `agent_commits` plus `deleted_agent_commits`, by
//!   local `committed_at` date from the range's first day through today.
//!   Matches `commits_today` and `additions_7d` / `deletions_7d`. Like the
//!   dashboard, summary-only deleted workspaces (no row-level commits) add
//!   nothing here.
//!
//! What deleted data can contribute: summary rows count toward headlines,
//! daily series and per-repository splits, but they hold no per-session
//! rows, so they never appear in a list and a list's `total` can be below the
//! headline. Row-level deleted sessions and commits do appear in lists,
//! flagged `workspace_deleted` because the UI cannot open them.
//!
//! `range == None` means all time. Lists are still capped at [`LIST_LIMIT`]
//! rows; the all-time daily series covers at most [`MAX_ALL_SERIES_DAYS`]
//! days ending today (older days still count in headlines and splits).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;

use rusqlite::{Connection, params};

use super::{MERGED_SESSIONS_CTE, MetricsRange, start_utc_sql};
use crate::model::{
    ChurnCounts, ChurnDetail, CommitRow, CommitsDetail, DailyPoint, FailedSessionRow, MetricDetail,
    MetricKind, MetricSplit, RepoSplit, RowList, SessionRow, SessionsDetail, SuccessCounts,
    SuccessDetail,
};

/// Most rows any detail list returns.
pub const LIST_LIMIT: usize = 200;

/// Longest all-time daily series, in days.
pub const MAX_ALL_SERIES_DAYS: i64 = 3660;

#[derive(Debug)]
pub enum MetricDetailError {
    /// The metric's detail query does not exist yet.
    NotAvailable(MetricKind),
    /// The metric cannot be split this way.
    UnsupportedSplit {
        metric: MetricKind,
        split: MetricSplit,
    },
    Db(rusqlite::Error),
}

impl fmt::Display for MetricDetailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAvailable(metric) => {
                write!(f, "metric detail not available yet for '{metric}'")
            }
            Self::UnsupportedSplit { metric, split } => {
                write!(f, "metric '{metric}' cannot be split by '{split}'")
            }
            Self::Db(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MetricDetailError {}

impl From<rusqlite::Error> for MetricDetailError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

/// Drill-down for one dashboard metric over `range` (`None` = all time).
pub fn metric_detail(
    db_path: &Path,
    metric: MetricKind,
    range: Option<MetricsRange>,
    split_by: Option<MetricSplit>,
) -> Result<MetricDetail, MetricDetailError> {
    let split = validate_split(metric, split_by)?;
    let conn = Connection::open(db_path)?;
    metric_detail_with(&conn, metric, range, split)
}

/// `true` when the daily series should be split by repository.
fn validate_split(
    metric: MetricKind,
    split_by: Option<MetricSplit>,
) -> Result<bool, MetricDetailError> {
    match metric {
        MetricKind::Cost | MetricKind::Tokens => Err(MetricDetailError::NotAvailable(metric)),
        _ => match split_by {
            None | Some(MetricSplit::None) => Ok(false),
            Some(MetricSplit::Repository) => Ok(true),
            Some(split) => Err(MetricDetailError::UnsupportedSplit { metric, split }),
        },
    }
}

fn metric_detail_with(
    conn: &Connection,
    metric: MetricKind,
    range: Option<MetricsRange>,
    by_repo: bool,
) -> Result<MetricDetail, MetricDetailError> {
    Ok(match metric {
        MetricKind::Sessions => MetricDetail::Sessions(sessions_detail(conn, range, by_repo)?),
        MetricKind::Success => MetricDetail::Success(success_detail(conn, range, by_repo)?),
        MetricKind::Commits => MetricDetail::Commits(commits_detail(conn, range, by_repo)?),
        MetricKind::Churn => MetricDetail::Churn(churn_detail(conn, range, by_repo)?),
        MetricKind::Cost | MetricKind::Tokens => {
            return Err(MetricDetailError::NotAvailable(metric));
        }
    })
}

// ---- windows ---------------------------------------------------------------

/// `sessions_today`'s window on `started_at`.
fn session_window(range: Option<MetricsRange>) -> String {
    match range {
        Some(r) => format!(
            "started_at >= {} AND started_at < datetime('now', 'localtime', 'start of day', '+1 day', 'utc')",
            start_utc_sql(r.days_back())
        ),
        None => "1".to_string(),
    }
}

/// `success_rate_30d`'s window on `started_at` (no upper bound).
fn success_window(range: Option<MetricsRange>) -> String {
    match range {
        Some(r) => format!("started_at >= {}", start_utc_sql(r.days_back())),
        None => "1".to_string(),
    }
}

/// `commits_today`'s window on the local `committed_at` date.
fn commit_window(range: Option<MetricsRange>) -> String {
    match range {
        Some(r) => format!(
            "date(committed_at, 'localtime') >= date('now', 'localtime', '-{} days')
             AND date(committed_at, 'localtime') <= date('now', 'localtime')",
            r.days_back()
        ),
        None => "1".to_string(),
    }
}

const MERGED_COMMITS_CTE: &str = "
WITH merged_commits AS (
    SELECT commit_hash, workspace_id, repository_id, session_id, additions,
           deletions, files_changed, committed_at, 0 AS deleted
    FROM agent_commits
    UNION ALL
    SELECT commit_hash, workspace_id, repository_id, session_id, additions,
           deletions, files_changed, committed_at, 1 AS deleted
    FROM deleted_agent_commits
)
";

/// Live workspace name, else the name frozen when it was deleted.
const WORKSPACE_NAME_JOINS: &str = "
    LEFT JOIN workspaces w ON w.id = x.workspace_id
    LEFT JOIN (
        SELECT workspace_id, MAX(workspace_name) AS workspace_name
        FROM deleted_workspace_summaries
        GROUP BY workspace_id
    ) dw ON dw.workspace_id = x.workspace_id
    LEFT JOIN repositories r ON r.id = x.repository_id
";

// ---- bucketing -------------------------------------------------------------

/// A value that sums across rows and days.
trait Accum: Copy + Default {
    fn add(&mut self, other: Self);
    /// What the per-repository `share` divides.
    fn weight(&self) -> f64;
    /// Recompute derived fields after summing.
    fn finish(&mut self) {}
}

impl Accum for u64 {
    fn add(&mut self, other: Self) {
        *self += other;
    }
    fn weight(&self) -> f64 {
        *self as f64
    }
}

impl Accum for ChurnCounts {
    fn add(&mut self, other: Self) {
        self.additions += other.additions;
        self.deletions += other.deletions;
    }
    fn weight(&self) -> f64 {
        (self.additions + self.deletions) as f64
    }
}

impl Accum for SuccessCounts {
    fn add(&mut self, other: Self) {
        self.completed_ok += other.completed_ok;
        self.ended += other.ended;
    }
    fn weight(&self) -> f64 {
        self.ended as f64
    }
    fn finish(&mut self) {
        self.rate = if self.ended > 0 {
            self.completed_ok as f64 / self.ended as f64
        } else {
            0.0
        };
    }
}

struct Buckets<T> {
    total: T,
    daily: Vec<DailyPoint<T>>,
    repositories: Vec<RepoSplit<T>>,
}

/// Fold `(local date, repository id, value)` rows into a headline total, a
/// gap-filled daily series and a per-repository split (largest first). The
/// total and the split always cover every row; the series covers the days
/// from [`series_days`].
fn bucket<T: Accum>(
    conn: &Connection,
    range: Option<MetricsRange>,
    rows: Vec<(String, String, T)>,
    by_repo: bool,
) -> Result<Buckets<T>, rusqlite::Error> {
    let mut total = T::default();
    let mut per_day: HashMap<&str, DailyPoint<T>> = HashMap::new();
    let mut per_repo: BTreeMap<&str, T> = BTreeMap::new();
    for (day, repo, value) in &rows {
        total.add(*value);
        per_repo.entry(repo).or_default().add(*value);
        let point = per_day.entry(day).or_insert_with(|| DailyPoint {
            date: day.clone(),
            value: T::default(),
            splits: BTreeMap::new(),
        });
        point.value.add(*value);
        if by_repo {
            point.splits.entry(repo.clone()).or_default().add(*value);
        }
    }
    total.finish();

    let first = rows.iter().map(|(d, _, _)| d.as_str()).min();
    let last = rows.iter().map(|(d, _, _)| d.as_str()).max();
    let daily = series_days(conn, range, first, last)?
        .into_iter()
        .map(|date| {
            let mut point = per_day.remove(date.as_str()).unwrap_or(DailyPoint {
                date,
                value: T::default(),
                splits: BTreeMap::new(),
            });
            point.value.finish();
            point.splits.values_mut().for_each(Accum::finish);
            point
        })
        .collect();

    let names = repository_names(conn)?;
    let total_weight = total.weight();
    let mut repositories: Vec<RepoSplit<T>> = per_repo
        .into_iter()
        .map(|(id, mut value)| {
            value.finish();
            RepoSplit {
                repository_id: id.to_string(),
                name: names.get(id).cloned(),
                share: if total_weight > 0.0 {
                    value.weight() / total_weight
                } else {
                    0.0
                },
                value,
            }
        })
        .collect();
    // Stable: ties keep repository-id order from the BTreeMap.
    repositories.sort_by(|a, b| b.value.weight().total_cmp(&a.value.weight()));

    Ok(Buckets {
        total,
        daily,
        repositories,
    })
}

/// Local dates the daily series covers, oldest first. A range covers its
/// days through today (or the latest data day, if later). All-time covers
/// the first data day through today, at most [`MAX_ALL_SERIES_DAYS`] days,
/// and is empty when there is no data.
fn series_days(
    conn: &Connection,
    range: Option<MetricsRange>,
    first_data_day: Option<&str>,
    last_data_day: Option<&str>,
) -> Result<Vec<String>, rusqlite::Error> {
    let today: String = conn.query_row("SELECT date('now', 'localtime')", [], |r| r.get(0))?;
    let end = match last_data_day {
        Some(d) if d > today.as_str() => d.to_string(),
        _ => today,
    };
    let start: String = match (range, first_data_day) {
        (Some(r), _) => conn.query_row(
            "SELECT date('now', 'localtime', ?1)",
            [format!("-{} days", r.days_back())],
            |row| row.get(0),
        )?,
        (None, Some(first)) => {
            let floor: String = conn.query_row(
                "SELECT date(?1, ?2)",
                params![end, format!("-{} days", MAX_ALL_SERIES_DAYS - 1)],
                |row| row.get(0),
            )?;
            if first > floor.as_str() {
                first.to_string()
            } else {
                floor
            }
        }
        (None, None) => return Ok(Vec::new()),
    };
    let mut stmt = conn.prepare(
        "WITH RECURSIVE days(d) AS (
             SELECT ?1
             UNION ALL
             SELECT date(d, '+1 day') FROM days WHERE d < ?2
         )
         SELECT d FROM days",
    )?;
    stmt.query_map(params![start, end], |row| row.get(0))?
        .collect()
}

fn repository_names(conn: &Connection) -> Result<HashMap<String, String>, rusqlite::Error> {
    let mut stmt = conn.prepare("SELECT id, name FROM repositories")?;
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

fn count(conn: &Connection, sql: &str) -> Result<u64, rusqlite::Error> {
    conn.query_row(sql, [], |row| row.get::<_, i64>(0).map(|n| n as u64))
}

// ---- sessions & success ----------------------------------------------------

/// Columns of a [`SessionRow`], read from `x` (a filtered `merged_sessions`)
/// joined with [`WORKSPACE_NAME_JOINS`].
const SESSION_ROW_COLUMNS: &str = "
    x.id,
    (SELECT cs.id FROM chat_sessions cs
     WHERE x.source = 'live'
       AND cs.workspace_id = x.workspace_id
       AND cs.session_id = x.id
     ORDER BY cs.status = 'active' DESC, cs.sort_order, cs.id
     LIMIT 1),
    x.workspace_id,
    COALESCE(w.name, dw.workspace_name),
    x.source = 'deleted',
    x.repository_id,
    r.name,
    strftime('%Y-%m-%dT%H:%M:%SZ', x.started_at),
    strftime('%Y-%m-%dT%H:%M:%SZ', x.ended_at),
    x.turn_count,
    x.completed_ok
";

fn session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        agent_session_id: row.get(0)?,
        chat_session_id: row.get(1)?,
        workspace_id: row.get(2)?,
        workspace_name: row.get(3)?,
        workspace_deleted: row.get(4)?,
        repository_id: row.get(5)?,
        repository_name: row.get(6)?,
        started_at: row.get(7)?,
        ended_at: row.get(8)?,
        turn_count: row.get::<_, i64>(9)?.max(0) as u64,
        completed_ok: row.get::<_, i64>(10)? != 0,
    })
}

/// Listable sessions (summary rows have no id) matching `filter`: the newest
/// [`LIST_LIMIT`] by `order`, and how many matched.
fn session_list<T>(
    conn: &Connection,
    filter: &str,
    order: &str,
    map: impl Fn(SessionRow) -> T,
) -> Result<RowList<T>, rusqlite::Error> {
    let scope = format!("SELECT * FROM merged_sessions WHERE source != 'summary' AND {filter}");
    let total = count(
        conn,
        &format!("{MERGED_SESSIONS_CTE} SELECT COUNT(*) FROM ({scope})"),
    )?;
    let sql = format!(
        "{MERGED_SESSIONS_CTE}
         SELECT {SESSION_ROW_COLUMNS}
         FROM ({scope}) x
         {WORKSPACE_NAME_JOINS}
         ORDER BY {order}, x.id DESC
         LIMIT {LIST_LIMIT}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], session_row)?
        .map(|r| r.map(&map))
        .collect::<Result<_, _>>()?;
    Ok(RowList { rows, total })
}

fn sessions_detail(
    conn: &Connection,
    range: Option<MetricsRange>,
    by_repo: bool,
) -> Result<SessionsDetail, rusqlite::Error> {
    let window = session_window(range);
    let mut stmt = conn.prepare(&format!(
        "{MERGED_SESSIONS_CTE}
         SELECT date(started_at, 'localtime') AS d, repository_id, SUM(session_count)
         FROM merged_sessions
         WHERE {window}
         GROUP BY d, repository_id"
    ))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get::<_, i64>(2)?.max(0) as u64,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let b = bucket(conn, range, rows, by_repo)?;
    Ok(SessionsDetail {
        total: b.total,
        daily: b.daily,
        repositories: b.repositories,
        sessions: session_list(conn, &window, "x.started_at DESC", |s| s)?,
    })
}

fn success_detail(
    conn: &Connection,
    range: Option<MetricsRange>,
    by_repo: bool,
) -> Result<SuccessDetail, rusqlite::Error> {
    let window = success_window(range);
    // Running sessions (no `ended_at`) never reach the rate.
    let mut stmt = conn.prepare(&format!(
        "{MERGED_SESSIONS_CTE}
         SELECT date(started_at, 'localtime') AS d, repository_id,
                SUM(success_count), SUM(session_count)
         FROM merged_sessions
         WHERE ended_at IS NOT NULL AND {window}
         GROUP BY d, repository_id"
    ))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                SuccessCounts {
                    completed_ok: row.get::<_, i64>(2)?.max(0) as u64,
                    ended: row.get::<_, i64>(3)?.max(0) as u64,
                    rate: 0.0,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let b = bucket(conn, range, rows, by_repo)?;
    // Live sessions only, like `active_sessions`: a deleted workspace's
    // unended session is not running.
    let running_count = count(
        conn,
        &format!("SELECT COUNT(*) FROM agent_sessions WHERE ended_at IS NULL AND {window}"),
    )?;
    let failed_sessions = session_list(
        conn,
        &format!("ended_at IS NOT NULL AND NOT completed_ok AND {window}"),
        "x.ended_at DESC",
        |session| FailedSessionRow {
            session,
            end_reason: None,
        },
    )?;
    Ok(SuccessDetail {
        average: b.total,
        running_count,
        daily: b.daily,
        repositories: b.repositories,
        reasons: Vec::new(),
        failed_sessions,
    })
}

// ---- commits & churn -------------------------------------------------------

fn commit_buckets(
    conn: &Connection,
    range: Option<MetricsRange>,
) -> Result<Vec<(String, String, u64, ChurnCounts)>, rusqlite::Error> {
    let window = commit_window(range);
    let mut stmt = conn.prepare(&format!(
        "{MERGED_COMMITS_CTE}
         SELECT date(committed_at, 'localtime') AS d, repository_id,
                COUNT(*), COALESCE(SUM(additions), 0), COALESCE(SUM(deletions), 0)
         FROM merged_commits
         WHERE {window}
         GROUP BY d, repository_id"
    ))?;
    stmt.query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get::<_, i64>(2)?.max(0) as u64,
            ChurnCounts {
                additions: row.get::<_, i64>(3)?.max(0) as u64,
                deletions: row.get::<_, i64>(4)?.max(0) as u64,
            },
        ))
    })?
    .collect()
}

/// Commits in the range: the first [`LIST_LIMIT`] by `order`, and how many
/// matched.
fn commit_list(
    conn: &Connection,
    range: Option<MetricsRange>,
    order: &str,
) -> Result<RowList<CommitRow>, rusqlite::Error> {
    let scope = format!(
        "SELECT * FROM merged_commits WHERE {}",
        commit_window(range)
    );
    let total = count(
        conn,
        &format!("{MERGED_COMMITS_CTE} SELECT COUNT(*) FROM ({scope})"),
    )?;
    let sql = format!(
        "{MERGED_COMMITS_CTE}
         SELECT x.commit_hash, x.session_id,
                (SELECT cs.id FROM chat_sessions cs
                 WHERE x.deleted = 0
                   AND cs.workspace_id = x.workspace_id
                   AND cs.session_id = x.session_id
                 ORDER BY cs.status = 'active' DESC, cs.sort_order, cs.id
                 LIMIT 1),
                x.workspace_id,
                COALESCE(w.name, dw.workspace_name), x.deleted,
                x.repository_id, r.name,
                strftime('%Y-%m-%dT%H:%M:%SZ', x.committed_at),
                x.additions, x.deletions, x.files_changed
         FROM ({scope}) x
         {WORKSPACE_NAME_JOINS}
         ORDER BY {order}, x.workspace_id, x.commit_hash
         LIMIT {LIST_LIMIT}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(CommitRow {
                sha: row.get(0)?,
                agent_session_id: row.get(1)?,
                chat_session_id: row.get(2)?,
                workspace_id: row.get(3)?,
                workspace_name: row.get(4)?,
                workspace_deleted: row.get::<_, i64>(5)? != 0,
                repository_id: row.get(6)?,
                repository_name: row.get(7)?,
                committed_at: row.get(8)?,
                additions: row.get::<_, i64>(9)?.max(0) as u64,
                deletions: row.get::<_, i64>(10)?.max(0) as u64,
                files_changed: row.get::<_, i64>(11)?.max(0) as u64,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(RowList { rows, total })
}

fn commits_detail(
    conn: &Connection,
    range: Option<MetricsRange>,
    by_repo: bool,
) -> Result<CommitsDetail, rusqlite::Error> {
    let rows = commit_buckets(conn, range)?
        .into_iter()
        .map(|(d, repo, n, _)| (d, repo, n))
        .collect();
    let b = bucket(conn, range, rows, by_repo)?;
    Ok(CommitsDetail {
        total: b.total,
        daily: b.daily,
        repositories: b.repositories,
        commits: commit_list(conn, range, "julianday(x.committed_at) DESC")?,
    })
}

fn churn_detail(
    conn: &Connection,
    range: Option<MetricsRange>,
    by_repo: bool,
) -> Result<ChurnDetail, rusqlite::Error> {
    let rows = commit_buckets(conn, range)?
        .into_iter()
        .map(|(d, repo, _, churn)| (d, repo, churn))
        .collect();
    let b = bucket(conn, range, rows, by_repo)?;
    Ok(ChurnDetail {
        total: b.total,
        daily: b.daily,
        repositories: b.repositories,
        commits: commit_list(
            conn,
            range,
            "(x.additions + x.deletions) DESC, julianday(x.committed_at) DESC",
        )?,
    })
}

#[cfg(test)]
#[path = "detail_tests.rs"]
mod tests;
