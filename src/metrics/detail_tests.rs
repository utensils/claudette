use super::*;
use crate::db::Database;
use crate::metrics::dashboard_metrics_in_range;
use crate::model::{ChurnDetail, CommitsDetail, SessionsDetail, SuccessDetail};

const RANGES: [(MetricsRange, i64); 3] = [
    (MetricsRange::Today, 0),
    (MetricsRange::SevenDays, 6),
    (MetricsRange::ThirtyDays, 29),
];

fn setup_db() -> (tempfile::TempDir, std::path::PathBuf) {
    crate::metrics::tests::assert_holds_local_tz_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let _db = Database::open(&path).unwrap();
    (dir, path)
}

fn exec(conn: &Connection, sql: &str) {
    conn.execute_batch(sql).unwrap();
}

fn insert_repo(conn: &Connection, id: &str) {
    conn.execute(
        "INSERT INTO repositories (id, path, name, path_slug) VALUES (?1, ?2, ?3, ?3)",
        [id, &format!("/tmp/{id}"), &format!("{id}-name")],
    )
    .unwrap();
}

fn insert_workspace(conn: &Connection, ws_id: &str, repo_id: &str) {
    conn.execute(
        "INSERT INTO workspaces (id, repository_id, name, branch_name) VALUES (?1, ?2, ?1, ?1)",
        [ws_id, repo_id],
    )
    .unwrap();
}

/// A live session in `ws` / `repo` started at SQL expression `ts`.
/// `ended`: None = running, Some(ok) = ended at `ts` with that outcome.
fn session(conn: &Connection, id: &str, ws: &str, repo: &str, ts: &str, ended: Option<bool>) {
    let (ended_at, ok) = match ended {
        Some(ok) => (ts.to_string(), ok as i64),
        None => ("NULL".to_string(), 0),
    };
    exec(
        conn,
        &format!(
            "INSERT INTO agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, turn_count, completed_ok)
             VALUES ('{id}', '{ws}', '{repo}', {ts}, {ts}, {ended_at}, 4, {ok})"
        ),
    );
}

fn commit(conn: &Connection, table: &str, sha: &str, ws: &str, repo: &str, ts: &str, adds: i64) {
    exec(
        conn,
        &format!(
            "INSERT INTO {table} (commit_hash, workspace_id, repository_id, session_id, additions, deletions, files_changed, committed_at)
             VALUES ('{sha}', '{ws}', '{repo}', 's-{sha}', {adds}, 1, 1, {ts})"
        ),
    );
}

fn detail(path: &Path, m: MetricKind, range: Option<MetricsRange>) -> MetricDetail {
    metric_detail(path, m, range, None).unwrap()
}

fn sessions(
    path: &Path,
    range: Option<MetricsRange>,
    split: Option<MetricSplit>,
) -> SessionsDetail {
    match metric_detail(path, MetricKind::Sessions, range, split).unwrap() {
        MetricDetail::Sessions(d) => d,
        other => panic!("{other:?}"),
    }
}

fn success(path: &Path, range: Option<MetricsRange>, split: Option<MetricSplit>) -> SuccessDetail {
    match metric_detail(path, MetricKind::Success, range, split).unwrap() {
        MetricDetail::Success(d) => d,
        other => panic!("{other:?}"),
    }
}

fn commits(path: &Path, range: Option<MetricsRange>, split: Option<MetricSplit>) -> CommitsDetail {
    match metric_detail(path, MetricKind::Commits, range, split).unwrap() {
        MetricDetail::Commits(d) => d,
        other => panic!("{other:?}"),
    }
}

fn churn(path: &Path, range: Option<MetricsRange>, split: Option<MetricSplit>) -> ChurnDetail {
    match metric_detail(path, MetricKind::Churn, range, split).unwrap() {
        MetricDetail::Churn(d) => d,
        other => panic!("{other:?}"),
    }
}

fn start_of(back: i64) -> String {
    format!("datetime('now','localtime','start of day','-{back} days','utc')")
}
const END_OF_TODAY: &str = "datetime('now','localtime','start of day','+1 day','-1 seconds','utc')";
const START_OF_TOMORROW: &str = "datetime('now','localtime','start of day','+1 day','utc')";

/// Rows exactly at the window's first local second (in), one second before
/// it (out), at today's last local second (in) and at the start of tomorrow
/// (out, except for success, whose dashboard window has no upper bound).
/// Each detail's headline must equal the dashboard tile it drills into.
#[test]
fn range_boundaries_match_dashboard_local_day_windows() {
    // Another metrics test flips the process-global TZ; hold its lock so the
    // boundaries cannot move mid-test, and force a non-UTC zone so CI (UTC)
    // still exercises the local-day conversion.
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    // Declared after the lock, so TZ is restored before the lock is released.
    #[cfg(unix)]
    let _tz = crate::metrics::tests::TzEnvGuard::override_with("America/Los_Angeles");
    for (range, back) in RANGES {
        let (_dir, path) = setup_db();
        let conn = Connection::open(&path).unwrap();
        insert_repo(&conn, "r");
        insert_workspace(&conn, "ws", "r");
        let start = start_of(back);
        let before = format!("datetime({start},'-1 seconds')");
        // (tag, timestamp, completed_ok, additions)
        for (tag, ts, ok, adds) in [
            ("start", start.as_str(), true, 1),
            ("before", before.as_str(), false, 1000),
            ("end", END_OF_TODAY, true, 10),
            ("after", START_OF_TOMORROW, false, 10000),
        ] {
            session(&conn, &format!("s-{tag}"), "ws", "r", ts, Some(ok));
            commit(
                &conn,
                "agent_commits",
                &format!("c-{tag}"),
                "ws",
                "r",
                ts,
                adds,
            );
        }
        let dash = dashboard_metrics_in_range(&path, Some(range)).unwrap();
        let days = back as usize + 1;

        let s = sessions(&path, Some(range), None);
        assert_eq!(s.total, 2, "{range:?} sessions");
        assert_eq!(s.total, dash.sessions_today as u64, "{range:?}");
        assert_eq!(s.sessions.total, 2);
        let mut ids: Vec<_> = s
            .sessions
            .rows
            .iter()
            .map(|r| r.agent_session_id.as_str())
            .collect();
        ids.sort();
        assert_eq!(ids, ["s-end", "s-start"], "{range:?}");
        assert_eq!(s.daily.len(), days, "{range:?} series covers the range");
        assert_eq!(s.daily.iter().map(|p| p.value).sum::<u64>(), 2);
        assert_eq!(
            s.daily.first().unwrap().value,
            if back == 0 { 2 } else { 1 }
        );

        // Success: start, end and after (no upper bound) are in; before is out.
        let ok = success(&path, Some(range), None);
        assert_eq!(
            (ok.average.completed_ok, ok.average.ended),
            (2, 3),
            "{range:?}"
        );
        assert!((ok.average.rate - dash.success_rate_30d as f64).abs() < 1e-6);
        assert_eq!(ok.failed_sessions.total, 1);
        assert_eq!(
            ok.failed_sessions.rows[0].session.agent_session_id,
            "s-after"
        );
        // Tomorrow's row counts in the headline but the series stops today.
        assert_eq!(ok.daily.iter().map(|p| p.value.ended).sum::<u64>(), 2);
        assert_eq!(ok.daily.len(), days, "{range:?} series ends today");

        let c = commits(&path, Some(range), None);
        assert_eq!(c.total, 2, "{range:?} commits");
        assert_eq!(c.total, dash.commits_today as u64);
        assert_eq!(c.commits.total, 2);
        assert_eq!(c.daily.len(), days);
        assert_eq!(c.daily.iter().map(|p| p.value).sum::<u64>(), 2);

        let ch = churn(&path, Some(range), None);
        assert_eq!(ch.total.additions, 11, "{range:?} churn");
        assert_eq!(
            (ch.total.additions, ch.total.deletions),
            (dash.additions_7d, dash.deletions_7d)
        );
        assert_eq!(ch.commits.total, 2);
        assert_eq!(ch.commits.rows[0].sha, "c-end", "largest churn first");
    }
}

/// Live rows, row-level deleted rows and summary-only deleted workspaces all
/// count, exactly as the dashboard counts them.
#[test]
fn live_and_deleted_data_are_both_counted() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_repo(&conn, "r2");
    insert_workspace(&conn, "ws", "r");
    session(&conn, "live", "ws", "r", "datetime('now')", Some(true));
    exec(
        &conn,
        "INSERT INTO deleted_agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, turn_count, completed_ok)
         VALUES ('dead', 'gone', 'r2', datetime('now'), datetime('now'), datetime('now'), 2, 0);
         INSERT INTO deleted_workspace_summaries (id, workspace_id, workspace_name, repository_id, workspace_created_at, sessions_started, sessions_completed, commits_made, total_additions, first_message_at, last_message_at)
         VALUES ('sum-gone', 'gone', 'gone-ws', 'r2', datetime('now'), 1, 0, 1, 5, datetime('now'), datetime('now')),
                ('sum-old', 'old', 'old-ws', 'r2', datetime('now'), 3, 2, 7, 70, datetime('now'), datetime('now'));",
    );
    commit(
        &conn,
        "agent_commits",
        "c-live",
        "ws",
        "r",
        "datetime('now')",
        3,
    );
    commit(
        &conn,
        "deleted_agent_commits",
        "c-dead",
        "gone",
        "r2",
        "datetime('now')",
        5,
    );

    for range in [
        Some(MetricsRange::Today),
        Some(MetricsRange::ThirtyDays),
        None,
    ] {
        // Summary 'sum-gone' is skipped (its rows are row-level); 'sum-old' adds 3.
        let s = sessions(&path, range, None);
        assert_eq!(s.total, 5, "{range:?}");
        assert_eq!(s.sessions.total, 2, "summary rows are not listable");
        let dead = s
            .sessions
            .rows
            .iter()
            .find(|r| r.agent_session_id == "dead")
            .unwrap();
        assert!(dead.workspace_deleted);
        assert_eq!(dead.workspace_name.as_deref(), Some("gone-ws"));
        let live = s
            .sessions
            .rows
            .iter()
            .find(|r| r.agent_session_id == "live")
            .unwrap();
        assert!(!live.workspace_deleted);
        assert_eq!(live.workspace_name.as_deref(), Some("ws"));
        assert_eq!(live.repository_name.as_deref(), Some("r-name"));
        let r2 = s
            .repositories
            .iter()
            .find(|r| r.repository_id == "r2")
            .unwrap();
        assert_eq!(r2.value, 4);

        let ok = success(&path, range, None);
        assert_eq!(
            (ok.average.completed_ok, ok.average.ended),
            (3, 5),
            "{range:?}"
        );
        assert_eq!(ok.failed_sessions.total, 1);
        assert!(ok.failed_sessions.rows[0].session.workspace_deleted);

        // Like `commits_today`: row-level deleted commits count, summary
        // `commits_made` does not.
        let c = commits(&path, range, None);
        assert_eq!(c.total, 2, "{range:?}");
        assert!(
            c.commits
                .rows
                .iter()
                .any(|r| r.sha == "c-dead" && r.workspace_deleted)
        );
        let ch = churn(&path, range, None);
        assert_eq!(ch.total.additions, 8, "{range:?}");

        if let Some(r) = range {
            let dash = dashboard_metrics_in_range(&path, Some(r)).unwrap();
            assert_eq!(s.total, dash.sessions_today as u64);
            assert!((ok.average.rate - dash.success_rate_30d as f64).abs() < 1e-6);
            assert_eq!(c.total, dash.commits_today as u64);
            assert_eq!(ch.total.additions, dash.additions_7d);
        }
    }
}

#[test]
fn empty_db_returns_zeros_and_empty_lists() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    for (range, back) in RANGES {
        let days = back as usize + 1;
        let s = sessions(&path, Some(range), None);
        assert_eq!(s.total, 0);
        assert_eq!(s.daily.len(), days);
        assert!(s.daily.iter().all(|p| p.value == 0 && p.splits.is_empty()));
        assert!(s.repositories.is_empty() && s.sessions.rows.is_empty());
        assert_eq!(s.sessions.total, 0);

        let ok = success(&path, Some(range), None);
        assert_eq!(ok.average, SuccessCounts::default());
        assert_eq!(ok.running_count, 0);
        assert_eq!(ok.daily.len(), days);
        assert!(ok.failed_sessions.rows.is_empty() && ok.reasons.is_empty());

        let c = commits(&path, Some(range), None);
        assert_eq!((c.total, c.commits.total, c.daily.len()), (0, 0, days));
        let ch = churn(&path, Some(range), None);
        assert_eq!(ch.total, ChurnCounts::default());
        assert_eq!((ch.commits.total, ch.daily.len()), (0, days));
    }
    // All time on an empty database has no days to show.
    for m in [
        MetricKind::Sessions,
        MetricKind::Success,
        MetricKind::Commits,
        MetricKind::Churn,
    ] {
        let v = serde_json::to_value(detail(&path, m, None)).unwrap();
        assert_eq!(v["metric"], m.as_str());
        assert_eq!(v["daily"], serde_json::json!([]), "{m}");
    }
}

#[test]
fn split_by_repository_fills_daily_splits_and_shares() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "a");
    insert_repo(&conn, "b");
    insert_workspace(&conn, "wa", "a");
    insert_workspace(&conn, "wb", "b");
    session(&conn, "a1", "wa", "a", "datetime('now')", Some(true));
    session(&conn, "a2", "wa", "a", "datetime('now')", Some(false));
    session(&conn, "a3", "wa", "a", "datetime('now')", Some(true));
    session(&conn, "b1", "wb", "b", "datetime('now')", Some(true));
    commit(
        &conn,
        "agent_commits",
        "ca1",
        "wa",
        "a",
        "datetime('now')",
        9,
    );
    commit(
        &conn,
        "agent_commits",
        "ca2",
        "wa",
        "a",
        "datetime('now')",
        9,
    );
    commit(
        &conn,
        "agent_commits",
        "cb1",
        "wb",
        "b",
        "datetime('now')",
        2,
    );
    // Orphaned repository (removed since): still split, with no name.
    exec(
        &conn,
        "INSERT INTO deleted_agent_commits (commit_hash, workspace_id, repository_id, additions, deletions, files_changed, committed_at)
         VALUES ('cz', 'gone', 'zz', 0, 0, 0, datetime('now'))",
    );
    let range = Some(MetricsRange::SevenDays);
    let split = Some(MetricSplit::Repository);

    let s = sessions(&path, range, split);
    let today = s.daily.last().unwrap();
    assert_eq!(today.value, 4);
    assert_eq!(today.splits.get("a"), Some(&3));
    assert_eq!(today.splits.get("b"), Some(&1));
    assert_eq!(s.repositories[0].repository_id, "a", "largest first");
    assert_eq!(s.repositories[0].name.as_deref(), Some("a-name"));
    assert!((s.repositories[0].share - 0.75).abs() < 1e-9);
    assert!(s.daily[..6].iter().all(|p| p.splits.is_empty()));

    let ok = success(&path, range, split);
    let a = ok.daily.last().unwrap().splits["a"];
    assert_eq!((a.completed_ok, a.ended), (2, 3));
    assert!((a.rate - 2.0 / 3.0).abs() < 1e-9);
    let ra = ok
        .repositories
        .iter()
        .find(|r| r.repository_id == "a")
        .unwrap();
    assert!((ra.value.rate - 2.0 / 3.0).abs() < 1e-9);
    assert!((ra.share - 0.75).abs() < 1e-9);

    let c = commits(&path, range, split);
    assert_eq!(c.daily.last().unwrap().splits["a"], 2);
    let zz = c
        .repositories
        .iter()
        .find(|r| r.repository_id == "zz")
        .unwrap();
    assert_eq!(zz.name, None);
    let shares: f64 = c.repositories.iter().map(|r| r.share).sum();
    assert!((shares - 1.0).abs() < 1e-9, "shares cover every commit");

    let ch = churn(&path, range, split);
    assert_eq!(ch.daily.last().unwrap().splits["b"].additions, 2);
    assert_eq!(ch.repositories[0].repository_id, "a");

    // Without a split the series carries no per-repo values, but the
    // per-repository list is still returned.
    let plain = sessions(&path, range, Some(MetricSplit::None));
    assert!(plain.daily.iter().all(|p| p.splits.is_empty()));
    assert_eq!(plain.repositories.len(), 2);
}

#[test]
fn success_excludes_running_sessions_and_counts_them() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    session(&conn, "ok", "ws", "r", "datetime('now')", Some(true));
    session(&conn, "bad", "ws", "r", "datetime('now')", Some(false));
    session(&conn, "run1", "ws", "r", "datetime('now')", None);
    session(&conn, "run2", "ws", "r", "datetime('now')", None);
    // A running session older than the window is not counted.
    session(
        &conn,
        "run-old",
        "ws",
        "r",
        "datetime('now','-40 days')",
        None,
    );
    // A deleted workspace's unended session is not running.
    exec(
        &conn,
        "INSERT INTO deleted_agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, turn_count, completed_ok)
         VALUES ('dead-run', 'gone', 'r', datetime('now'), datetime('now'), 1, 0)",
    );

    let ok = success(&path, Some(MetricsRange::SevenDays), None);
    assert_eq!(ok.running_count, 2);
    assert_eq!((ok.average.completed_ok, ok.average.ended), (1, 2));
    assert!((ok.average.rate - 0.5).abs() < 1e-9);
    let today = ok.daily.last().unwrap().value;
    assert_eq!((today.completed_ok, today.ended), (1, 2));
    assert_eq!(
        ok.failed_sessions.total, 1,
        "running sessions are not failures"
    );
    assert_eq!(ok.failed_sessions.rows[0].session.agent_session_id, "bad");
    assert_eq!(ok.failed_sessions.rows[0].end_reason, None);

    let all = success(&path, None, None);
    assert_eq!(all.running_count, 3);
    assert_eq!(all.average.ended, 2);
}

#[test]
fn lists_are_capped_and_report_the_full_count() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    let n = LIST_LIMIT + 1;
    // One moment for all rows: the clock can move on between two inserts.
    let now: String = conn
        .query_row("SELECT datetime('now')", [], |r| r.get(0))
        .unwrap();
    for i in 0..n {
        let ts = format!("datetime('{now}', '-{i} seconds')");
        session(&conn, &format!("s{i:03}"), "ws", "r", &ts, Some(false));
        commit(
            &conn,
            "agent_commits",
            &format!("c{i:03}"),
            "ws",
            "r",
            &ts,
            i as i64,
        );
    }
    for range in [Some(MetricsRange::ThirtyDays), None] {
        let s = sessions(&path, range, None);
        assert_eq!(
            (s.sessions.rows.len(), s.sessions.total),
            (LIST_LIMIT, n as u64)
        );
        assert_eq!(s.sessions.rows[0].agent_session_id, "s000", "newest first");
        let ok = success(&path, range, None);
        assert_eq!(ok.failed_sessions.rows.len(), LIST_LIMIT);
        assert_eq!(ok.failed_sessions.total, n as u64);
        let c = commits(&path, range, None);
        assert_eq!(
            (c.commits.rows.len(), c.commits.total),
            (LIST_LIMIT, n as u64)
        );
        assert_eq!(c.commits.rows[0].sha, "c000", "newest first");
        let ch = churn(&path, range, None);
        assert_eq!(
            (ch.commits.rows.len(), ch.commits.total),
            (LIST_LIMIT, n as u64)
        );
        assert_eq!(
            ch.commits.rows[0].sha,
            format!("c{:03}", n - 1),
            "largest first"
        );
    }
}

#[test]
fn all_time_series_starts_at_first_data_day_and_is_bounded() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    session(
        &conn,
        "old",
        "ws",
        "r",
        "datetime('now','-100 days')",
        Some(true),
    );
    session(&conn, "new", "ws", "r", "datetime('now')", Some(true));
    let s = sessions(&path, None, None);
    assert_eq!(s.total, 2);
    assert!((100..=102).contains(&s.daily.len()), "{}", s.daily.len());
    assert_eq!(s.daily.first().unwrap().value, 1);

    session(
        &conn,
        "ancient",
        "ws",
        "r",
        "datetime('now','-20 years')",
        Some(true),
    );
    let s = sessions(&path, None, None);
    assert_eq!(s.total, 3, "old rows still count in the headline");
    assert_eq!(s.daily.len() as i64, MAX_ALL_SERIES_DAYS);
}

const FAR_FUTURE: &str = "'2100-01-01 00:00:00'";
const ANCIENT: &str = "datetime('now','-20 years')";

/// A database with a row today, one 20 years ago and one in 2100, for every
/// metric, in two repositories.
fn far_rows_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_repo(&conn, "old");
    insert_workspace(&conn, "ws", "r");
    insert_workspace(&conn, "wo", "old");
    for (tag, ws, repo, ts) in [
        ("now", "ws", "r", "datetime('now')"),
        ("ancient", "wo", "old", ANCIENT),
        ("future", "ws", "r", FAR_FUTURE),
    ] {
        session(&conn, &format!("s-{tag}"), ws, repo, ts, Some(false));
        commit(&conn, "agent_commits", &format!("c-{tag}"), ws, repo, ts, 5);
    }
    (dir, path)
}

fn today(path: &Path) -> String {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT date('now','localtime')", [], |r| r.get(0))
        .unwrap()
}

/// A row dated 2100 must not stretch any series past today, ranged or all
/// time. Success's open-ended window still counts it in the headline, so the
/// headline keeps matching the dashboard.
#[test]
fn far_future_rows_never_stretch_the_series_past_today() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = far_rows_db();
    let today = today(&path);
    let ranges = RANGES.map(|(r, back)| (Some(r), Some(back as usize + 1)));
    for (range, days) in ranges.into_iter().chain([(None, None)]) {
        let s = sessions(&path, range, None);
        let ok = success(&path, range, None);
        let c = commits(&path, range, None);
        let ch = churn(&path, range, None);
        let lasts = [
            (s.daily.len(), s.daily.last().map(|p| p.date.clone())),
            (ok.daily.len(), ok.daily.last().map(|p| p.date.clone())),
            (c.daily.len(), c.daily.last().map(|p| p.date.clone())),
            (ch.daily.len(), ch.daily.last().map(|p| p.date.clone())),
        ];
        for (len, last) in lasts {
            assert_eq!(last.as_deref(), Some(today.as_str()), "{range:?}");
            if let Some(days) = days {
                assert_eq!(len, days, "{range:?}");
            }
        }
        if let Some(r) = range {
            let dash = dashboard_metrics_in_range(&path, Some(r)).unwrap();
            assert_eq!(ok.average.ended, 2, "{r:?} future session counts");
            assert!((ok.average.rate - dash.success_rate_30d as f64).abs() < 1e-6);
            assert_eq!(s.total, dash.sessions_today as u64);
            assert_eq!(c.total, dash.commits_today as u64);
            assert_eq!(ch.total.additions, dash.additions_7d);
            assert_eq!(ok.daily.iter().map(|p| p.value.ended).sum::<u64>(), 1);
        }
    }
}

/// All time: history older than the series and rows after today count in
/// the headline and per-repository totals, but the daily query never reads
/// them, for every metric.
#[test]
fn all_time_history_outside_the_series_counts_without_daily_points() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = far_rows_db();
    let conn = Connection::open(&path).unwrap();
    let today = today(&path);
    let (start, end) = {
        let window = session_window(None);
        let src = Source {
            cte: MERGED_SESSIONS_CTE,
            table: "merged_sessions",
            day: SESSION_DAY,
            filter: &window,
            values: "SUM(session_count)",
        };
        series_window(&conn, None, &src).unwrap().unwrap()
    };
    assert_eq!(end, today);
    let ancient: String = conn
        .query_row(&format!("SELECT date({ANCIENT},'localtime')"), [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(start > ancient, "series floor is after the ancient row");

    // The daily fetch itself returns only days inside the window.
    let session_w = session_window(None);
    let success_w = format!("ended_at IS NOT NULL AND {}", success_window(None));
    let commit_w = commit_window(None);
    let sources = [
        Source {
            cte: MERGED_SESSIONS_CTE,
            table: "merged_sessions",
            day: SESSION_DAY,
            filter: &session_w,
            values: "SUM(session_count)",
        },
        Source {
            cte: MERGED_SESSIONS_CTE,
            table: "merged_sessions",
            day: SESSION_DAY,
            filter: &success_w,
            values: "SUM(session_count)",
        },
        commit_source(&commit_w, "COUNT(*)"),
        commit_source(&commit_w, "COALESCE(SUM(additions), 0)"),
    ];
    for src in &sources {
        let (start, end) = series_window(&conn, None, src).unwrap().unwrap();
        let rows =
            daily_rows(&conn, src, Some("x.repository_id"), &start, &end, &read_u64).unwrap();
        let days: Vec<&str> = rows.iter().map(|(d, _, _)| d.as_str()).collect();
        assert_eq!(days, [today.as_str()], "{}", src.filter);
        assert!(rows.iter().all(|(_, repo, _)| repo.as_deref() == Some("r")));
        // Totals still see all three rows, in both repositories (each
        // commit adds 5 lines).
        let per_row = if src.values.contains("additions") {
            5
        } else {
            1
        };
        let totals = repo_totals(&conn, src, &read_u64).unwrap();
        let expected = vec![("old".to_string(), per_row), ("r".to_string(), 2 * per_row)];
        assert_eq!(totals, expected, "{}", src.filter);
    }

    // And through the public call: headline and split include the old and
    // future rows, the series holds only today's.
    let s = sessions(&path, None, None);
    assert_eq!(s.total, 3);
    assert_eq!(s.daily.iter().map(|p| p.value).sum::<u64>(), 1);
    assert_eq!(s.daily.len() as i64, MAX_ALL_SERIES_DAYS);
    let old = s.repositories.iter().find(|r| r.repository_id == "old");
    assert_eq!(old.map(|r| r.value), Some(1));
    let ok = success(&path, None, None);
    assert_eq!(ok.average.ended, 3);
    assert_eq!(ok.daily.iter().map(|p| p.value.ended).sum::<u64>(), 1);
    let c = commits(&path, None, None);
    assert_eq!(c.total, 3);
    assert_eq!(c.daily.iter().map(|p| p.value).sum::<u64>(), 1);
    let ch = churn(&path, None, None);
    assert_eq!(ch.total.additions, 15);
    assert_eq!(ch.daily.iter().map(|p| p.value.additions).sum::<u64>(), 5);
    assert_eq!(
        ch.repositories
            .iter()
            .map(|r| r.value.additions)
            .sum::<u64>(),
        15
    );
}

/// Only rows after today: there is nothing to chart all-time, and no bogus
/// future day.
#[test]
fn all_time_series_is_empty_when_every_row_is_after_today() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    session(&conn, "f", "ws", "r", FAR_FUTURE, Some(true));
    commit(&conn, "agent_commits", "cf", "ws", "r", FAR_FUTURE, 1);
    let ok = success(&path, None, None);
    assert_eq!(ok.average.ended, 1);
    assert!(ok.daily.is_empty());
    assert!(sessions(&path, None, None).daily.is_empty());
    assert!(commits(&path, None, None).daily.is_empty());
    assert!(churn(&path, None, None).daily.is_empty());
}

#[test]
fn cost_and_tokens_are_not_available_yet() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    for m in [MetricKind::Cost, MetricKind::Tokens] {
        for split in [
            None,
            Some(MetricSplit::Model),
            Some(MetricSplit::Repository),
        ] {
            let err = metric_detail(&path, m, Some(MetricsRange::Today), split).unwrap_err();
            assert!(
                matches!(err, MetricDetailError::NotAvailable(k) if k == m),
                "{err:?}"
            );
            assert!(err.to_string().contains("not available"), "{err}");
        }
    }
}

/// Which splits each metric accepts: every metric takes none and
/// repository; sessions add model and backend kind; commits and churn add
/// workspace. Everything else is rejected, effort included.
#[test]
fn metrics_accept_only_their_own_splits() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let accepts = |m: MetricKind, split: MetricSplit| match split {
        MetricSplit::None | MetricSplit::Repository => true,
        MetricSplit::Model | MetricSplit::BackendKind => m == MetricKind::Sessions,
        MetricSplit::Workspace => matches!(m, MetricKind::Commits | MetricKind::Churn),
        MetricSplit::Effort => false,
    };
    for m in [
        MetricKind::Sessions,
        MetricKind::Success,
        MetricKind::Commits,
        MetricKind::Churn,
    ] {
        for split in [
            MetricSplit::None,
            MetricSplit::Repository,
            MetricSplit::Model,
            MetricSplit::BackendKind,
            MetricSplit::Effort,
            MetricSplit::Workspace,
        ] {
            let result = metric_detail(&path, m, None, Some(split));
            if accepts(m, split) {
                assert!(result.is_ok(), "{m} by {split}: {result:?}");
            } else {
                let err = result.unwrap_err();
                assert!(
                    matches!(err, MetricDetailError::UnsupportedSplit { metric, split: s } if metric == m && s == split),
                    "{m} by {split}: {err:?}"
                );
            }
        }
    }
}

fn turn(conn: &Connection, msg: &str, chat: &str, ws: &str, model: &str, backend: &str, ts: &str) {
    exec(
        conn,
        &format!(
            "INSERT INTO turn_usage (message_id, chat_session_id, workspace_id, repository_id, backend_kind, model, created_at)
             VALUES ('{msg}', '{chat}', '{ws}', 'r', '{backend}', '{model}', {ts})"
        ),
    );
}

/// Split by model or backend, each session counts once, under the most
/// frequent model or backend of its chat's turns within the session; a
/// session no turn can be tied to, and every deleted session, falls under
/// the blank key. Each day's splits add up to its value.
#[test]
fn sessions_split_by_model_and_backend_from_their_chats_turns() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    exec(
        &conn,
        "INSERT INTO chat_sessions (id, workspace_id, session_id, name, sort_order, status) VALUES
             ('chat-a', 'ws', 'sess-a', 'A', 0, 'active'),
             ('chat-b', 'ws', 'sess-b', 'B', 1, 'active');",
    );
    // Everything at `now`, so the rows stay on today's local date at any hour.
    let now = "datetime('now')";
    // sess-a: two opus turns and one sonnet turn, plus an older turn of the
    // same chat from long before the session, which must not count.
    session(&conn, "sess-a", "ws", "r", now, None);
    turn(&conn, "a1", "chat-a", "ws", "opus", "anthropic", now);
    turn(&conn, "a2", "chat-a", "ws", "opus", "anthropic", now);
    turn(&conn, "a3", "chat-a", "ws", "sonnet", "anthropic", now);
    turn(
        &conn,
        "a-old",
        "chat-a",
        "ws",
        "gpt",
        "codex_native",
        "datetime('now', '-1 days')",
    );
    // sess-b: one codex turn.
    session(&conn, "sess-b", "ws", "r", now, Some(true));
    turn(&conn, "b1", "chat-b", "ws", "gpt", "codex_native", now);
    // A session no chat points at (its chat moved on): unattributed, even
    // though another chat's turns fall in its time.
    session(&conn, "sess-old", "ws", "r", now, Some(true));
    // A deleted workspace's session: unattributed.
    exec(
        &conn,
        "INSERT INTO deleted_agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, turn_count, completed_ok)
         VALUES ('sess-gone', 'gone', 'r', datetime('now'), datetime('now'), datetime('now'), 1, 1)",
    );
    let range = Some(MetricsRange::Today);

    let by_model = sessions(&path, range, Some(MetricSplit::Model));
    assert_eq!(by_model.total, 4);
    let today = by_model.daily.last().unwrap();
    assert_eq!(today.value, 4);
    let want: BTreeMap<String, u64> = [("opus", 1), ("gpt", 1), ("", 2)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    assert_eq!(today.splits, want);

    let by_backend = sessions(&path, range, Some(MetricSplit::BackendKind));
    let today = by_backend.daily.last().unwrap();
    let want: BTreeMap<String, u64> = [("anthropic", 1), ("codex_native", 1), ("", 2)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    assert_eq!(today.splits, want);
    for p in by_model.daily.iter().chain(by_backend.daily.iter()) {
        assert_eq!(p.splits.values().sum::<u64>(), p.value, "{p:?}");
    }
    // The repository split and the headline don't depend on the split.
    assert_eq!(
        by_model.repositories,
        sessions(&path, range, None).repositories
    );
}

/// Split by workspace, commits and churn key each day by workspace and name
/// every key, deleted workspaces included; the session list groups commits
/// by workspace, agent session and day.
#[test]
fn commits_split_by_workspace_and_list_per_session_and_day() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    insert_workspace(&conn, "ws2", "r");
    let now = "datetime('now')";
    commit(&conn, "agent_commits", "c1", "ws", "r", now, 3);
    commit(&conn, "agent_commits", "c2", "ws", "r", now, 4);
    commit(&conn, "agent_commits", "c3", "ws2", "r", now, 10);
    exec(
        &conn,
        "UPDATE agent_commits SET session_id = 'sess' WHERE commit_hash IN ('c1', 'c2');
         INSERT INTO deleted_workspace_summaries (id, workspace_id, workspace_name, repository_id, workspace_created_at)
         VALUES ('sum', 'gone', 'gone-name', 'r', datetime('now'));",
    );
    commit(&conn, "deleted_agent_commits", "c4", "gone", "r", now, 1);
    let range = Some(MetricsRange::Today);

    let c = commits(&path, range, Some(MetricSplit::Workspace));
    let today = c.daily.last().unwrap();
    let want: BTreeMap<String, u64> = [("ws", 2), ("ws2", 1), ("gone", 1)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    assert_eq!(today.splits, want);
    let labels: Vec<(&str, Option<&str>, bool)> = c
        .workspaces
        .iter()
        .map(|w| (w.workspace_id.as_str(), w.name.as_deref(), w.deleted))
        .collect();
    assert_eq!(
        labels,
        [
            ("gone", Some("gone-name"), true),
            ("ws", Some("ws"), false),
            ("ws2", Some("ws2"), false),
        ]
    );
    // Not split by workspace: no labels.
    assert!(commits(&path, range, None).workspaces.is_empty());

    assert_eq!(c.sessions.total, 3);
    let grouped = c
        .sessions
        .rows
        .iter()
        .find(|r| r.agent_session_id.as_deref() == Some("sess"))
        .unwrap();
    assert_eq!(
        (grouped.commits, grouped.additions, grouped.deletions),
        (2, 7, 2)
    );
    assert_eq!(grouped.day, today.date);
    let newest: String = conn
        .query_row(
            "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', MAX(committed_at)) FROM agent_commits WHERE session_id = 'sess'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(grouped.last_committed_at, newest);
    let gone = c
        .sessions
        .rows
        .iter()
        .find(|r| r.workspace_id == "gone")
        .unwrap();
    assert!(gone.workspace_deleted && gone.chat_session_id.is_none());

    let ch = churn(&path, range, Some(MetricSplit::Workspace));
    let today = ch.daily.last().unwrap();
    assert_eq!(
        today.splits["ws"],
        ChurnCounts {
            additions: 7,
            deletions: 2
        }
    );
    // Largest first.
    assert_eq!(ch.sessions.rows[0].workspace_id, "ws2");
}

/// Rows carry the backend id as `agent_session_id` and resolve the
/// conversation to open (`chat_sessions.id`) separately; unresolvable rows
/// get `chat_session_id: None` instead of a backend id.
#[test]
fn rows_resolve_the_owning_chat_session_separately_from_the_backend_id() {
    let _tz_lock = crate::metrics::tests::local_tz_lock();
    let (_dir, path) = setup_db();
    let conn = Connection::open(&path).unwrap();
    insert_repo(&conn, "r");
    insert_workspace(&conn, "ws", "r");
    insert_workspace(&conn, "other", "r");
    exec(
        &conn,
        // The archived copy is inserted first, sorts first (sort_order 0) and
        // has the smaller id, so only the active-over-archived ordering makes
        // chat-main win.
        "INSERT INTO chat_sessions (id, workspace_id, session_id, name, sort_order, status) VALUES
             ('chat-archived-copy', 'ws', 'backend-now', 'Old', 0, 'archived'),
             ('chat-main', 'ws', 'backend-now', 'Main', 1, 'active'),
             ('chat-other', 'other', 'backend-elsewhere', 'Other', 0, 'active');",
    );
    let now = "datetime('now')";
    // Current backend id of chat-main.
    session(&conn, "backend-now", "ws", "r", now, Some(false));
    // An earlier backend id: chat-main has since moved on, so no mapping.
    session(&conn, "backend-before-clear", "ws", "r", now, Some(false));
    // Same backend id as a chat in another workspace: must not resolve to it.
    session(&conn, "backend-elsewhere", "ws", "r", now, Some(false));
    // A deleted workspace's frozen row never resolves.
    exec(
        &conn,
        "INSERT INTO deleted_agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, turn_count, completed_ok)
         VALUES ('backend-gone', 'gone', 'r', datetime('now'), datetime('now'), datetime('now'), 1, 0)",
    );
    commit(&conn, "agent_commits", "c-now", "ws", "r", now, 1);
    exec(
        &conn,
        "UPDATE agent_commits SET session_id = 'backend-now' WHERE commit_hash = 'c-now';
         INSERT INTO agent_commits (commit_hash, workspace_id, repository_id, session_id, additions, deletions, files_changed, committed_at)
         VALUES ('c-old', 'ws', 'r', 'backend-before-clear', 1, 1, 1, datetime('now')),
                ('c-none', 'ws', 'r', NULL, 1, 1, 1, datetime('now')),
                -- Live commit whose backend id belongs to a chat in another
                -- workspace: must not resolve to it.
                ('c-elsewhere', 'ws', 'r', 'backend-elsewhere', 1, 1, 1, datetime('now'));
         INSERT INTO deleted_agent_commits (commit_hash, workspace_id, repository_id, session_id, additions, deletions, files_changed, committed_at)
         VALUES ('c-gone', 'gone', 'r', 'backend-now', 1, 1, 1, datetime('now'));",
    );
    // Frozen rows whose workspace id and backend id do match a live chat
    // (only possible if a workspace id were reused) still never resolve: the
    // UI cannot open a deleted workspace's row.
    exec(
        &conn,
        "INSERT INTO chat_sessions (id, workspace_id, session_id, name, sort_order, status)
         VALUES ('chat-frozen', 'ws', 'backend-frozen', 'Frozen', 2, 'active');
         INSERT INTO deleted_agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, turn_count, completed_ok)
         VALUES ('backend-frozen', 'ws', 'r', datetime('now'), datetime('now'), datetime('now'), 1, 0);
         INSERT INTO deleted_agent_commits (commit_hash, workspace_id, repository_id, session_id, additions, deletions, files_changed, committed_at)
         VALUES ('c-frozen', 'ws', 'r', 'backend-now', 1, 1, 1, datetime('now'));",
    );
    let range = Some(MetricsRange::Today);
    let want = |id: &str| -> Option<&'static str> {
        match id {
            "backend-now" | "c-now" => Some("chat-main"),
            _ => None,
        }
    };

    let s = sessions(&path, range, None);
    assert_eq!(s.sessions.total, 5);
    for row in &s.sessions.rows {
        assert_eq!(
            row.chat_session_id.as_deref(),
            want(&row.agent_session_id),
            "{row:?}"
        );
    }
    let failed = success(&path, range, None).failed_sessions;
    for row in &failed.rows {
        let id = &row.session.agent_session_id;
        assert_eq!(row.session.chat_session_id.as_deref(), want(id), "{id}");
    }
    let failed_ids: Vec<&str> = failed
        .rows
        .iter()
        .map(|r| r.session.agent_session_id.as_str())
        .collect();
    assert!(failed_ids.contains(&"backend-now"), "{failed_ids:?}");
    let c = commits(&path, range, None);
    assert_eq!(c.commits.total, 6);
    let shas: Vec<&str> = c.commits.rows.iter().map(|r| r.sha.as_str()).collect();
    assert!(
        shas.contains(&"c-now") && shas.contains(&"c-elsewhere"),
        "{shas:?}"
    );
    for row in c
        .commits
        .rows
        .iter()
        .chain(churn(&path, range, None).commits.rows.iter())
    {
        assert_eq!(row.chat_session_id.as_deref(), want(&row.sha), "{row:?}");
    }
    let now_row = c.commits.rows.iter().find(|r| r.sha == "c-now").unwrap();
    assert_eq!(now_row.agent_session_id.as_deref(), Some("backend-now"));

    let v = serde_json::to_value(detail(&path, MetricKind::Sessions, range)).unwrap();
    let row = &v["sessions"]["rows"][0];
    assert!(row.get("agentSessionId").is_some() && row.get("chatSessionId").is_some());
    assert!(row.get("sessionId").is_none());
}
