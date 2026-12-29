//! The rows behind the dashboard's cost figure (`cost_30d_usd`): the turns in
//! `turn_usage` (estimates included), live chat messages from before turns
//! were recorded there, and the frozen totals of deleted workspaces none of
//! whose turns are (windowed by their last message). Kept in one place so
//! that anything else reading spend covers exactly the same rows, as the
//! split by model does.

use std::path::Path;

use rusqlite::Connection;

use super::range::{MetricsRange, start_utc_sql};
use crate::model::DashboardMetrics;
use crate::model::usage_breakdown::ModelCost;

/// Turns (aliased `tu`) recorded from `start` on. A `FROM` clause; the cost
/// column is `tu.cost_usd`.
pub(super) fn turn_cost_source(start: &str) -> String {
    format!("turn_usage tu WHERE tu.created_at >= {start}")
}

/// Live chat messages (aliased `m`) created from `start` on whose turn has
/// no `turn_usage` row. A `FROM` clause; the cost column is `m.cost_usd`.
pub(super) fn untracked_message_cost_source(start: &str) -> String {
    format!(
        "chat_messages m
         WHERE m.created_at >= {start}
           AND NOT EXISTS (SELECT 1 FROM turn_usage tu WHERE tu.message_id = m.id)"
    )
}

/// Deleted workspaces (aliased `d`) whose last message is from `start` on
/// and none of whose turns are in `turn_usage`. A `FROM` clause; the cost
/// column is `d.total_cost_usd`.
pub(super) fn deleted_cost_source(start: &str) -> String {
    format!(
        "deleted_workspace_summaries d
         WHERE d.last_message_at IS NOT NULL
           AND d.last_message_at >= {start}
           AND NOT EXISTS (SELECT 1 FROM turn_usage tu WHERE tu.workspace_id = d.workspace_id)"
    )
}

/// Dashboard metrics for `range` and its cost figure split by model, read
/// in one transaction so that a turn landing between the two reads cannot
/// make the split disagree with `cost_30d_usd`.
///
/// The split partitions the figure's own rows, so it sums to it (up to
/// floating-point rounding): each turn in `turn_usage` goes to the model it
/// recorded, estimated costs (Codex, Antigravity) included, and everything
/// else goes to the `None` row.
pub fn dashboard_metrics_with_cost_by_model(
    db_path: &Path,
    range: MetricsRange,
) -> Result<(DashboardMetrics, Vec<ModelCost>), rusqlite::Error> {
    let mut conn = Connection::open(db_path)?;
    let tx = conn.transaction()?;
    let metrics = super::dashboard_metrics_with(&tx, Some(range))?;
    let by_model = cost_by_model_with(&tx, range)?;
    tx.commit()?;
    Ok((metrics, by_model))
}

/// Most expensive first, then by model id; a model with no cost is listed,
/// the `None` row only when it has cost.
fn cost_by_model_with(
    conn: &Connection,
    range: MetricsRange,
) -> Result<Vec<ModelCost>, rusqlite::Error> {
    let start = start_utc_sql(range.days_back());
    let sql = format!(
        "SELECT model, COALESCE(SUM(cost), 0) FROM (
             SELECT NULLIF(tu.model, '') AS model, tu.cost_usd AS cost FROM {turns}
             UNION ALL
             SELECT NULL, m.cost_usd FROM {untracked}
             UNION ALL
             SELECT NULL, d.total_cost_usd FROM {deleted}
         )
         GROUP BY model",
        turns = turn_cost_source(&start),
        untracked = untracked_message_cost_source(&start),
        deleted = deleted_cost_source(&start),
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt
        .query_map([], |r| {
            Ok(ModelCost {
                model: r.get(0)?,
                cost_usd: r.get(1)?,
            })
        })?
        .filter(|row| !matches!(row, Ok(ModelCost { model: None, cost_usd }) if *cost_usd == 0.0))
        .collect::<Result<Vec<_>, _>>()?;
    rows.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then_with(|| match (&a.model, &b.model) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::metrics::tests::local_tz_lock;
    use crate::model::{CostSource, TurnUsage};

    struct Db {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        session: String,
    }

    fn setup() -> Db {
        use crate::db::test_support::{make_repo, make_workspace};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = Database::open(&path).unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "w1"))
            .unwrap();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        Db {
            _dir: dir,
            path,
            session,
        }
    }

    /// A message `at` (an SQL timestamp expression) costing `cost`.
    fn message(db: &Db, id: &str, cost: Option<f64>, at: &str) {
        Connection::open(&db.path)
            .unwrap()
            .execute(
                &format!(
                    "INSERT INTO chat_messages (id, workspace_id, chat_session_id, role, content, cost_usd, created_at)
                     VALUES (?1, 'w1', ?2, 'assistant', '', ?3, {at})"
                ),
                rusqlite::params![id, db.session, cost],
            )
            .unwrap();
    }

    /// The turn whose cost sits on `message_id`, as `turn_usage` records it:
    /// at its message's time, or now when the message is gone.
    fn turn(db: &Db, message_id: &str, model: Option<&str>, cost: Option<(f64, CostSource)>) {
        Database::open(&db.path)
            .unwrap()
            .upsert_turn_usage(&TurnUsage {
                message_id: message_id.into(),
                chat_session_id: db.session.clone(),
                workspace_id: "w1".into(),
                repository_id: None,
                backend_id: None,
                backend_kind: None,
                harness: None,
                model: model.map(str::to_string),
                effort: None,
                input_tokens: Some(1),
                output_tokens: Some(1),
                cache_read_tokens: None,
                cache_creation_tokens: None,
                subagent_tokens: None,
                cost_usd: cost.map(|c| c.0),
                cost_source: cost.map(|c| c.1),
                duration_ms: None,
                created_at: String::new(),
            })
            .unwrap();
        Connection::open(&db.path)
            .unwrap()
            .execute(
                "UPDATE turn_usage SET created_at = COALESCE(
                     (SELECT created_at FROM chat_messages WHERE id = ?1), datetime('now'))
                 WHERE message_id = ?1",
                [message_id],
            )
            .unwrap();
    }

    fn deleted_summary(db: &Db, id: &str, cost: f64, at: &str) {
        Connection::open(&db.path)
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO deleted_workspace_summaries (id, workspace_id, workspace_name, repository_id, workspace_created_at, total_cost_usd, last_message_at)
                 VALUES ('{id}', 'gone-{id}', 'g', 'r1', datetime('now','-90 days'), {cost}, {at});"
            ))
            .unwrap();
    }

    fn split(db: &Db, range: MetricsRange) -> (f64, Vec<(Option<String>, f64)>) {
        let (m, rows) = dashboard_metrics_with_cost_by_model(&db.path, range).unwrap();
        (
            m.cost_30d_usd,
            rows.into_iter().map(|r| (r.model, r.cost_usd)).collect(),
        )
    }

    fn sum(rows: &[(Option<String>, f64)]) -> f64 {
        rows.iter().map(|r| r.1).sum()
    }

    /// The split partitions the dashboard's cost figure (#1448): turns go to
    /// their model, estimated ones and ones whose message is gone included;
    /// a model with no cost is listed at $0, whatever its message says;
    /// turns with no model, messages with no per-turn row and deleted
    /// workspaces with none go to the `None` row; a deleted workspace whose
    /// turns are recorded counts once, by those.
    #[test]
    fn the_split_sums_to_the_dashboard_cost_in_each_range() {
        let _tz = local_tz_lock();
        let db = setup();
        let now = "datetime('now')";
        message(&db, "opus", Some(1.5), now);
        turn(
            &db,
            "opus",
            Some("claude-opus-5-5"),
            Some((1.5, CostSource::Reported)),
        );
        // Codex: an estimate in `turn_usage` only.
        message(&db, "codex", None, now);
        turn(
            &db,
            "codex",
            Some("gpt-6.2-sol"),
            Some((0.4, CostSource::Estimated)),
        );
        message(&db, "nomodel", Some(0.25), now);
        turn(&db, "nomodel", None, Some((0.25, CostSource::Reported)));
        // Before per-turn usage: no `turn_usage` row.
        message(&db, "old", Some(0.5), now);
        // A user message carries no cost.
        message(&db, "prompt", None, now);
        deleted_summary(&db, "d1", 2.0, now);
        // A local model: no known cost, and a stale one on its message.
        message(&db, "local", Some(9.99), now);
        turn(&db, "local", Some("qwen"), None);
        // A deleted workspace whose turns are still recorded.
        deleted_summary(&db, "d2", 4.0, now);
        turn(
            &db,
            "d2-turn",
            Some("claude-fable-5-2"),
            Some((4.0, CostSource::Reported)),
        );
        Connection::open(&db.path)
            .unwrap()
            .execute(
                "UPDATE turn_usage SET workspace_id = 'gone-d2' WHERE message_id = 'd2-turn'",
                [],
            )
            .unwrap();
        // A per-turn row whose message was rolled back.
        turn(
            &db,
            "rolled-back",
            Some("claude-opus-5-5"),
            Some((9.0, CostSource::Reported)),
        );
        // Older than either window.
        message(&db, "ancient", Some(100.0), "datetime('now', '-40 days')");
        turn(
            &db,
            "ancient",
            Some("claude-haiku-5-5"),
            Some((100.0, CostSource::Reported)),
        );
        // Ten days ago: in 30 days only.
        message(&db, "sonnet", Some(3.0), "datetime('now', '-10 days')");
        turn(
            &db,
            "sonnet",
            Some("claude-sonnet-5-5"),
            Some((3.0, CostSource::Reported)),
        );

        let (total, rows) = split(&db, MetricsRange::Today);
        assert!((total - 17.65).abs() < 1e-9, "{total}");
        assert!((sum(&rows) - total).abs() < 1e-9, "{rows:?} vs {total}");
        assert_eq!(
            rows,
            [
                (Some("claude-opus-5-5".into()), 10.5),
                (Some("claude-fable-5-2".into()), 4.0),
                (None, 2.75),
                (Some("gpt-6.2-sol".into()), 0.4),
                (Some("qwen".into()), 0.0),
            ]
        );

        let (total, rows) = split(&db, MetricsRange::ThirtyDays);
        assert!((total - 20.65).abs() < 1e-9, "{total}");
        assert!((sum(&rows) - total).abs() < 1e-9, "{rows:?} vs {total}");
        assert!(rows.contains(&(Some("claude-sonnet-5-5".into()), 3.0)));
        assert!(
            !rows
                .iter()
                .any(|r| r.0.as_deref() == Some("claude-haiku-5-5"))
        );
    }

    /// No spend: no rows, and a $0 figure. A message with no cost and no
    /// model adds no `None` row.
    #[test]
    fn an_empty_range_has_no_rows() {
        let _tz = local_tz_lock();
        let db = setup();
        assert_eq!(split(&db, MetricsRange::Today), (0.0, vec![]));
        message(&db, "prompt", None, "datetime('now')");
        assert_eq!(split(&db, MetricsRange::Today), (0.0, vec![]));
    }

    /// The split uses the figure's window: local calendar days, here under
    /// a zone where local midnight is not UTC midnight. A turn one second
    /// before today's local start counts in 30 days, not today.
    #[test]
    #[cfg(unix)]
    fn the_split_starts_at_local_midnight_like_the_figure() {
        let _tz = local_tz_lock();
        let _zone = crate::metrics::tests::TzEnvGuard::override_with("America/Los_Angeles");
        let offset_hours: f64 = Connection::open_in_memory()
            .unwrap()
            .query_row(
                "SELECT (julianday('now', 'localtime') - julianday('now')) * 24.0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(offset_hours.abs() > 0.5, "the zone override did not take");

        let db = setup();
        let start = "datetime('now', 'localtime', 'start of day', 'utc')";
        message(&db, "in", Some(1.0), start);
        turn(
            &db,
            "in",
            Some("in-model"),
            Some((1.0, CostSource::Reported)),
        );
        message(
            &db,
            "out",
            Some(10.0),
            &format!("datetime({start}, '-1 seconds')"),
        );
        turn(
            &db,
            "out",
            Some("out-model"),
            Some((10.0, CostSource::Reported)),
        );

        let (total, rows) = split(&db, MetricsRange::Today);
        assert_eq!(total, 1.0);
        assert_eq!(rows, [(Some("in-model".into()), 1.0)]);
        let (total, rows) = split(&db, MetricsRange::ThirtyDays);
        assert_eq!(total, 11.0);
        assert_eq!(rows.len(), 2);
    }
}
