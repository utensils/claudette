use std::collections::BTreeMap;

use claudette::model::{
    ChurnCounts, ChurnDetail, CommitSessionRow, CommitsDetail, DailyPoint, EndReasonCount,
    FailedSessionRow, MetricDetail, RepoSplit, RowList, SessionRow, SessionsDetail, SuccessDetail,
    WorkspaceLabel,
};

use super::mapping::{OTHER_KEY, UNPLACED_KEY, churn_pair};
use super::*;

fn day<T>(date: &str, value: T, splits: &[(&str, T)]) -> DailyPoint<T>
where
    T: Copy,
{
    DailyPoint {
        date: date.into(),
        value,
        splits: splits
            .iter()
            .map(|(k, v)| (k.to_string(), *v))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn repo<T>(id: &str, name: Option<&str>, value: T, share: f64) -> RepoSplit<T> {
    RepoSplit {
        repository_id: id.into(),
        name: name.map(str::to_string),
        value,
        share,
    }
}

fn session(id: &str, chat: Option<&str>, deleted: bool) -> SessionRow {
    SessionRow {
        agent_session_id: id.into(),
        chat_session_id: chat.map(str::to_string),
        workspace_id: Some("w1".into()),
        workspace_name: Some("alpha".into()),
        workspace_deleted: deleted,
        repository_id: "r1".into(),
        repository_name: Some("shop".into()),
        started_at: "2026-12-10T12:00:00Z".into(),
        ended_at: Some("2026-12-10T12:05:30Z".into()),
        turn_count: 4,
        completed_ok: false,
    }
}

fn commits_of(session: &str, commits: u64, adds: u64, dels: u64) -> CommitSessionRow {
    CommitSessionRow {
        agent_session_id: Some(session.into()),
        chat_session_id: Some("c1".into()),
        workspace_id: "w1".into(),
        workspace_name: Some("alpha".into()),
        workspace_deleted: false,
        repository_id: "r1".into(),
        repository_name: Some("shop".into()),
        day: "2026-12-11".into(),
        commits,
        additions: adds,
        deletions: dels,
        last_committed_at: "2026-12-11T12:00:00Z".into(),
    }
}

fn texts(row: &Row) -> Vec<Option<&str>> {
    row.cells
        .iter()
        .map(|c| c.as_ref().map(|c| c.text.as_str()))
        .collect()
}

#[test]
fn churn_formats_with_a_real_minus_sign() {
    assert_eq!(churn_text(12, true), "+12");
    assert_eq!(churn_text(3, false), "\u{2212}3");
    assert_eq!(churn_text(1_500, false), "\u{2212}1.5k");
    assert_eq!(churn_text(0, false), "0");
    assert!(!churn_text(3, false).contains('-'), "never an ASCII hyphen");
    assert_eq!(
        churn_pair(&ChurnCounts {
            additions: 40,
            deletions: 7
        }),
        "+40 \u{2212}7"
    );
}

#[test]
fn sessions_map_series_rows_and_repos() {
    let d = MetricDetail::Sessions(SessionsDetail {
        total: 5,
        daily: vec![
            day("2026-12-10", 3, &[("r1", 2), ("gone", 1)]),
            day("2026-12-11", 2, &[("r1", 2)]),
        ],
        repositories: vec![repo("r1", Some("shop"), 4, 0.8), repo("gone", None, 1, 0.2)],
        sessions: RowList {
            rows: vec![session("s1", Some("c1"), false), session("s2", None, false)],
            total: 9,
        },
    });
    let v = detail_view(&d, MetricSplit::None);
    assert_eq!(v.value, Some(("5".into(), Tone::Normal)));
    assert_eq!(v.series.len(), 1);
    assert_eq!(v.days[0].values, vec![3.0]);
    assert_eq!(v.legend, vec!["5"]);
    assert_eq!(v.row_total, 9);
    assert_eq!(v.rows[0].open, Some(("w1".into(), "c1".into())));
    assert_eq!(v.rows[0].date.as_deref(), Some("2026-12-10"));
    assert_eq!(
        texts(&v.rows[0])[..3],
        [Some("alpha"), Some("shop"), Some("4")]
    );
    // No chat: listed, not openable, with the reason.
    assert!(v.rows[1].open.is_none());
    assert!(v.rows[1].hint.is_some());
    let repos = v.after.unwrap();
    assert_eq!(repos.items.len(), 2);
    assert_eq!(repos.items[1].key, REMOVED_REPO_KEY);
    assert_eq!(repos.items[1].label, "Removed repository");

    let v = detail_view(&d, MetricSplit::Repository);
    let keys: Vec<_> = v.series.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["r1", REMOVED_REPO_KEY], "largest total first");
    assert_eq!(v.days[0].values, vec![2.0, 1.0]);
    assert_eq!(v.days[1].values, vec![2.0, 0.0]);
    assert_eq!(v.legend, vec!["4", "1"]);
}

#[test]
fn success_maps_rates_reasons_and_failed_rows() {
    let counts = |ok, ended| SuccessCounts {
        completed_ok: ok,
        ended,
        rate: 0.0,
    };
    let failed = |id: &str, reason: Option<&str>| FailedSessionRow {
        session: session(id, Some("c1"), false),
        end_reason: reason.map(str::to_string),
    };
    let mut detail = SuccessDetail {
        average: counts(2, 4),
        running_count: 1,
        daily: vec![
            day("2026-12-10", counts(2, 3), &[("r1", counts(2, 3))]),
            day("2026-12-11", counts(0, 1), &[("r1", counts(0, 1))]),
            day("2026-12-12", counts(0, 0), &[]),
        ],
        repositories: vec![repo("r1", Some("shop"), counts(2, 4), 1.0)],
        reasons: vec![],
        failed_sessions: RowList {
            rows: vec![failed("s1", None), failed("s2", None)],
            total: 2,
        },
    };
    let v = detail_view(&MetricDetail::Success(detail.clone()), MetricSplit::None);
    assert_eq!(v.value, Some(("50%".into(), Tone::Normal)));
    let ctx = v.context.unwrap();
    assert_eq!(ctx[0].0, "2 of 4 ended sessions finished cleanly");
    assert_eq!(ctx[1].0, "1 still running, not counted");
    assert!((v.days[0].values[0] - 66.666).abs() < 0.01);
    // A day where sessions ended but none finished is recorded at zero.
    assert!(v.days[1].recorded && v.days[1].values[0] == 0.0);
    assert!(!v.days[2].recorded);
    assert_eq!(v.average.as_ref().unwrap().1, "50% average");
    assert_eq!(v.chart_min_max, 100.0);
    assert_eq!(v.table_title, "Didn't finish cleanly");
    // Until sessions record a reason: no Why column, chips or breakdown.
    assert!(v.filters.is_none() && v.before.is_none());
    assert!(v.rows[0].cells[2].is_none());
    assert_eq!(v.rows[0].cells[5].as_ref().unwrap().text, "5m");
    assert_eq!(
        v.after.unwrap().items[0].value,
        "50% \u{b7} 2 of 4",
        "{{rate}} · {{clean}} of {{ended}}"
    );

    detail.failed_sessions.rows = vec![failed("s1", Some("error")), failed("s2", Some("limit"))];
    detail.reasons = vec![
        EndReasonCount {
            reason: "error".into(),
            count: 3,
        },
        EndReasonCount {
            reason: "limit".into(),
            count: 1,
        },
    ];
    let v = detail_view(&MetricDetail::Success(detail), MetricSplit::Repository);
    assert_eq!(v.series[0].label, "shop");
    assert_eq!(v.legend, vec!["50%"]);
    let f = v.filters.unwrap();
    assert_eq!(f.options[0], ("error".into(), "Error".into(), 1));
    let reasons = v.before.unwrap();
    assert_eq!(reasons.items[0].share, 0.75);
    assert_eq!(v.rows[1].filter.as_deref(), Some("limit"));
    assert_eq!(v.rows[1].cells[2].as_ref().unwrap().text, "Limit");
}

#[test]
fn commits_and_churn_color_counts_with_diff_tones() {
    let commits = MetricDetail::Commits(CommitsDetail {
        total: 2,
        daily: vec![day("2026-12-11", 2, &[("r1", 2)])],
        repositories: vec![repo("r1", Some("shop"), 2, 1.0)],
        commits: RowList::default(),
        sessions: RowList {
            rows: vec![commits_of("s1", 2, 10, 2)],
            total: 201,
        },
        workspaces: vec![],
    });
    let v = detail_view(&commits, MetricSplit::Repository);
    assert_eq!(v.value, Some(("2".into(), Tone::Normal)));
    assert_eq!(v.context.as_ref().unwrap()[0].0, "2 today");
    // One row per session and day, with how many commits it made.
    assert_eq!(v.rows[0].id, "w1|s1|2026-12-11|0");
    assert_eq!(v.rows[0].date.as_deref(), Some("2026-12-11"));
    assert_eq!(texts(&v.rows[0]), [Some("alpha"), Some("shop"), Some("2")]);
    assert_eq!(v.table_title, "Sessions");
    assert!(v.capped_note.unwrap().contains("1 most recent of 201"));

    let churn = MetricDetail::Churn(ChurnDetail {
        total: ChurnCounts {
            additions: 120,
            deletions: 30,
        },
        daily: vec![day(
            "2026-12-11",
            ChurnCounts {
                additions: 120,
                deletions: 30,
            },
            &[],
        )],
        repositories: vec![repo(
            "r1",
            Some("shop"),
            ChurnCounts {
                additions: 120,
                deletions: 30,
            },
            1.0,
        )],
        commits: RowList::default(),
        sessions: RowList {
            rows: vec![commits_of("s1", 1, 120, 30), commits_of("s2", 1, 0, 0)],
            total: 2,
        },
        workspaces: vec![],
    });
    let v = detail_view(&churn, MetricSplit::None);
    assert_eq!(v.value, Some(("+120".into(), Tone::Added)));
    let ctx = v.context.unwrap();
    assert_eq!(ctx[0], ("\u{2212}30 lines".into(), Tone::Removed));
    // Unsplit, lines added stack over lines removed.
    assert_eq!(v.days[0].values, vec![120.0, 30.0]);
    let labels: Vec<_> = v.series.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Added", "Removed"]);
    assert_eq!(v.rows[0].cells[2].as_ref().unwrap().tone, Tone::Added);
    assert_eq!(v.rows[0].cells[3].as_ref().unwrap().tone, Tone::Removed);
    assert_eq!(v.rows[1].cells[3].as_ref().unwrap().tone, Tone::Normal);
    assert_eq!(texts(&v.rows[0])[2..], [Some("+120"), Some("\u{2212}30")]);
    assert_eq!(v.after.unwrap().items[0].value, "+120 \u{2212}30");
}

fn sessions_split(value: u64, splits: &[(&str, u64)]) -> MetricDetail {
    MetricDetail::Sessions(SessionsDetail {
        total: value,
        daily: vec![day("2026-12-10", value, splits)],
        repositories: vec![],
        sessions: RowList::default(),
    })
}

#[test]
fn sessions_split_by_backend_and_model_keep_what_cannot_be_placed() {
    let d = sessions_split(6, &[("", 2), ("codex_native", 1), ("mine", 3)]);
    let v = detail_view(&d, MetricSplit::BackendKind);
    let series: Vec<_> = v
        .series
        .iter()
        .map(|s| (s.key.as_str(), s.label.as_str()))
        .collect();
    assert_eq!(
        series,
        [
            ("mine", "mine"),
            ("codex_native", "Codex"),
            (UNPLACED_KEY, "Unattributed"),
        ]
    );
    assert_eq!(v.days[0].values, vec![3.0, 1.0, 2.0]);
    let v = detail_view(&d, MetricSplit::Model);
    assert_eq!(v.series[1].label, "codex_native", "a model shows as stored");
}

#[test]
fn a_long_split_pools_the_smallest_into_other() {
    let five = [("a", 9), ("b", 8), ("c", 7), ("d", 6), ("e", 5)];
    let v = detail_view(&sessions_split(35, &five), MetricSplit::Model);
    assert_eq!(v.series.len(), 5, "five fit the swatches: no Other");

    let six = [&five[..], &[("f", 4)]].concat();
    let v = detail_view(&sessions_split(39, &six), MetricSplit::Model);
    let keys: Vec<_> = v.series.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["a", "b", "c", "d", OTHER_KEY]);
    assert_eq!(v.series[4].label, "Other");
    assert_eq!(v.days[0].values, vec![9.0, 8.0, 7.0, 6.0, 9.0]);
}

#[test]
fn commits_split_by_workspace_name_even_deleted_ones() {
    let label = |id: &str, name: Option<&str>, deleted| WorkspaceLabel {
        workspace_id: id.into(),
        name: name.map(str::to_string),
        deleted,
    };
    let mut gone = commits_of("s9", 1, 1, 0);
    gone.workspace_deleted = true;
    let d = MetricDetail::Commits(CommitsDetail {
        total: 6,
        daily: vec![day("2026-12-11", 6, &[("w1", 3), ("w2", 2), ("w3", 1)])],
        repositories: vec![],
        commits: RowList::default(),
        sessions: RowList {
            rows: vec![gone],
            total: 1,
        },
        workspaces: vec![
            label("w1", Some("alpha"), false),
            label("w2", Some("beta"), true),
            label("w3", None, true),
        ],
    });
    let v = detail_view(&d, MetricSplit::Workspace);
    let labels: Vec<_> = v.series.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["alpha", "beta", "Deleted workspace"]);
    assert!(v.rows[0].open.is_none());
    assert!(v.rows[0].hint.as_ref().unwrap().contains("deleted"));
}

#[test]
fn cost_and_tokens_without_a_query() {
    let v = unavailable_view(MetricKind::Cost);
    assert!(v.unavailable.unwrap().starts_with("Cost per session"));
    let v = unavailable_view(MetricKind::Tokens);
    assert!(v.unavailable.is_none() && v.days.is_empty() && v.rows.is_empty());
    assert!(
        split_options(MetricKind::Cost)
            .iter()
            .any(|(s, _)| *s == MetricSplit::Model)
    );
    assert_eq!(split_options(MetricKind::Success)[0].0, MetricSplit::None);
    assert_eq!(
        split_options(MetricKind::Churn)[0].0,
        MetricSplit::Repository
    );
}

#[test]
fn table_filters_columns_and_csv() {
    let d = MetricDetail::Churn(ChurnDetail {
        total: ChurnCounts::default(),
        daily: vec![],
        repositories: vec![],
        commits: RowList::default(),
        workspaces: vec![],
        sessions: RowList {
            rows: vec![commits_of("a", 1, 5, 1), {
                let mut c = commits_of("b", 1, 2, 0);
                c.day = "2026-12-12".into();
                c.workspace_name = Some("=cmd, \"x\"".into());
                c
            }],
            total: 2,
        },
    });
    let v = detail_view(&d, MetricSplit::None);
    let all = filtered_rows(&v.rows, None, None);
    assert_eq!(all.len(), 2);
    let one = filtered_rows(&v.rows, Some("2026-12-12"), None);
    assert_eq!(one.len(), 1);
    let shown = visible_columns(&v.columns, &all);
    assert_eq!(shown, vec![0, 1, 2, 3]);
    let csv = to_csv(&v.columns, &shown, &one);
    assert_eq!(
        csv,
        "Session,Repository,Added,Removed\r\n\"'=cmd, \"\"x\"\"\",shop,+2,0"
    );
    // A column empty in every row is hidden.
    let mut rows = v.rows.clone();
    for r in &mut rows {
        r.cells[1] = None;
    }
    let refs: Vec<&Row> = rows.iter().collect();
    assert_eq!(visible_columns(&v.columns, &refs), vec![0, 2, 3]);
}

#[test]
fn chart_scale_floors_and_never_zero() {
    let days = vec![Day {
        date: "d".into(),
        values: vec![2.0, 3.0],
        recorded: false,
    }];
    assert_eq!(chart_max(&days, None, 0.0), 5.0);
    assert_eq!(chart_max(&days, Some(9.0), 0.0), 9.0);
    assert_eq!(chart_max(&days, None, 100.0), 100.0);
    assert_eq!(chart_max(&[], None, 0.0), 1.0);
}
