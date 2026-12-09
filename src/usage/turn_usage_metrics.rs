//! Dashboard breakdown of `turn_usage` by harness, backend kind and model.

use std::path::Path;

use rusqlite::Connection;

use crate::model::usage_breakdown::{UNKNOWN_MODEL, UsageBreakdown, UsageBreakdownRow, UsageRange};

/// Group the turns recorded in `range` by (harness, backend kind, model).
pub fn usage_breakdown(
    db_path: &Path,
    range: UsageRange,
) -> Result<UsageBreakdown, rusqlite::Error> {
    let conn = Connection::open(db_path)?;
    usage_breakdown_with(&conn, range)
}

pub fn usage_breakdown_with(
    conn: &Connection,
    range: UsageRange,
) -> Result<UsageBreakdown, rusqlite::Error> {
    // `created_at` is stored as naive UTC (`YYYY-MM-DD HH:MM:SS`), so the raw
    // column is compared and `idx_turn_usage_created_at` stays usable.
    let mut stmt = conn.prepare(
        "SELECT harness, backend_kind, COALESCE(model, ?2) AS m,
                COUNT(*),
                COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0),
                COALESCE(SUM(cache_read_tokens), 0),
                COALESCE(SUM(cache_creation_tokens), 0),
                COALESCE(SUM(subagent_tokens), 0),
                SUM(cost_usd),
                COALESCE(SUM(CASE WHEN cost_source = 'estimated' THEN cost_usd END), 0.0) AS est,
                SUM(CASE WHEN cost_source = 'estimated' THEN 1 ELSE 0 END),
                SUM(CASE WHEN cost_usd IS NULL THEN 1 ELSE 0 END)
         FROM turn_usage
         WHERE created_at >= datetime('now', ?1)
         GROUP BY harness, backend_kind, m
         ORDER BY SUM(COALESCE(cost_usd, 0.0)) DESC,
                  SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)) DESC,
                  m ASC",
    )?;
    let rows = stmt
        .query_map(
            rusqlite::params![range.sqlite_modifier(), UNKNOWN_MODEL],
            |r| {
                Ok(UsageBreakdownRow {
                    harness: r.get(0)?,
                    backend_kind: r.get(1)?,
                    model: r.get(2)?,
                    turns: r.get(3)?,
                    input_tokens: r.get(4)?,
                    output_tokens: r.get(5)?,
                    cache_read_tokens: r.get(6)?,
                    cache_creation_tokens: r.get(7)?,
                    subagent_tokens: r.get(8)?,
                    cost: r.get(9)?,
                    estimated_cost: r.get(10)?,
                    estimated_turns: r.get(11)?,
                    unpriced_turns: r.get(12)?,
                })
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(UsageBreakdown { range, rows })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::model::{CostSource, TurnUsage};

    struct Fixture {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        db: Database,
        n: usize,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = Database::open(&path).unwrap();
        Fixture {
            _dir: dir,
            path,
            db,
            n: 0,
        }
    }

    /// A stored timestamp `modifier` before now, in the `datetime('now')` form.
    fn ago(f: &Fixture, modifier: &str) -> String {
        Connection::open(&f.path)
            .unwrap()
            .query_row("SELECT datetime('now', ?1)", [modifier], |r| r.get(0))
            .unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn put(
        f: &mut Fixture,
        harness: &str,
        kind: &str,
        model: Option<&str>,
        age: &str,
        tokens: i64,
        cost: Option<(f64, CostSource)>,
        subagent: Option<i64>,
    ) {
        f.n += 1;
        let created_at = ago(f, age);
        f.db.upsert_turn_usage(&TurnUsage {
            message_id: format!("m{}", f.n),
            chat_session_id: "s".into(),
            workspace_id: "w".into(),
            repository_id: None,
            backend_id: None,
            backend_kind: Some(kind.into()),
            harness: Some(harness.into()),
            model: model.map(str::to_string),
            effort: None,
            input_tokens: Some(tokens),
            output_tokens: Some(tokens * 2),
            cache_read_tokens: Some(1),
            cache_creation_tokens: Some(2),
            subagent_tokens: subagent,
            cost_usd: cost.map(|c| c.0),
            cost_source: cost.map(|c| c.1),
            duration_ms: None,
            created_at,
        })
        .unwrap();
    }

    #[test]
    fn empty_table_gives_no_rows() {
        let f = fixture();
        let b = usage_breakdown(&f.path, UsageRange::Month).unwrap();
        assert_eq!(b.range, UsageRange::Month);
        assert!(b.rows.is_empty());
    }

    #[test]
    fn groups_by_harness_backend_kind_and_model_and_sums() {
        let mut f = fixture();
        let r = Some((1.0, CostSource::Reported));
        put(
            &mut f,
            "claude_code",
            "anthropic",
            Some("opus"),
            "-1 hours",
            10,
            r,
            Some(5),
        );
        put(
            &mut f,
            "claude_code",
            "anthropic",
            Some("opus"),
            "-2 hours",
            20,
            r,
            None,
        );
        put(
            &mut f,
            "claude_code",
            "anthropic",
            Some("sonnet"),
            "-2 hours",
            5,
            r,
            None,
        );
        // Same model on another harness is its own group.
        put(
            &mut f,
            "codex_app_server",
            "codex_native",
            Some("opus"),
            "-2 hours",
            7,
            None,
            None,
        );
        let b = usage_breakdown(&f.path, UsageRange::Day).unwrap();
        assert_eq!(b.rows.len(), 3);
        let opus = b
            .rows
            .iter()
            .find(|x| x.harness.as_deref() == Some("claude_code") && x.model == "opus")
            .unwrap();
        assert_eq!(opus.backend_kind.as_deref(), Some("anthropic"));
        assert_eq!(opus.turns, 2);
        assert_eq!(opus.input_tokens, 30);
        assert_eq!(opus.output_tokens, 60);
        assert_eq!(opus.cache_read_tokens, 2);
        assert_eq!(opus.cache_creation_tokens, 4);
        assert_eq!(opus.subagent_tokens, 5);
        assert_eq!(opus.cost, Some(2.0));
        assert_eq!(opus.estimated_cost, 0.0);
        assert_eq!(opus.unpriced_turns, 0);
        let codex = b
            .rows
            .iter()
            .find(|x| x.harness.as_deref() == Some("codex_app_server"))
            .unwrap();
        assert_eq!((codex.turns, codex.cost), (1, None));
    }

    #[test]
    fn ranges_include_only_turns_inside_the_window() {
        let mut f = fixture();
        let r = Some((1.0, CostSource::Reported));
        // One row just inside and one just outside each window edge.
        for (model, age) in [
            ("in-24h", "-23 hours"),
            ("out-24h", "-25 hours"),
            ("in-7d", "-167 hours"),
            ("out-7d", "-169 hours"),
            ("in-30d", "-29 days"),
            ("out-30d", "-31 days"),
        ] {
            put(&mut f, "h", "k", Some(model), age, 1, r, None);
        }
        let models = |range| {
            let mut m: Vec<String> = usage_breakdown(&f.path, range)
                .unwrap()
                .rows
                .into_iter()
                .map(|x| x.model)
                .collect();
            m.sort();
            m
        };
        assert_eq!(models(UsageRange::Day), ["in-24h"]);
        assert_eq!(models(UsageRange::Week), ["in-24h", "in-7d", "out-24h"]);
        assert_eq!(
            models(UsageRange::Month),
            ["in-24h", "in-30d", "in-7d", "out-24h", "out-7d"]
        );
    }

    #[test]
    fn a_zero_dollar_estimate_still_counts_as_estimated() {
        let mut f = fixture();
        put(
            &mut f,
            "h",
            "k",
            Some("m"),
            "-1 hours",
            1,
            Some((0.0, CostSource::Estimated)),
            None,
        );
        let b = usage_breakdown(&f.path, UsageRange::Day).unwrap();
        assert_eq!(b.rows[0].estimated_cost, 0.0);
        assert_eq!(b.rows[0].estimated_turns, 1);
        assert_eq!(b.rows[0].unpriced_turns, 0);
    }

    #[test]
    fn null_model_groups_as_unknown_and_null_columns_sum_to_zero() {
        let mut f = fixture();
        put(&mut f, "h", "k", None, "-1 hours", 3, None, None);
        put(&mut f, "h", "k", None, "-1 hours", 4, None, None);
        let b = usage_breakdown(&f.path, UsageRange::Day).unwrap();
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0].model, "unknown");
        assert_eq!(b.rows[0].turns, 2);
        assert_eq!(b.rows[0].input_tokens, 7);
        assert_eq!(b.rows[0].cost, None);
        assert_eq!(b.rows[0].unpriced_turns, 2);
    }

    #[test]
    fn estimated_cost_is_the_estimated_part_of_the_total() {
        let mut f = fixture();
        put(
            &mut f,
            "h",
            "k",
            Some("m"),
            "-1 hours",
            1,
            Some((2.0, CostSource::Reported)),
            None,
        );
        put(
            &mut f,
            "h",
            "k",
            Some("m"),
            "-1 hours",
            1,
            Some((0.5, CostSource::Estimated)),
            None,
        );
        put(
            &mut f,
            "h",
            "k",
            Some("m"),
            "-1 hours",
            1,
            Some((0.25, CostSource::Estimated)),
            None,
        );
        put(&mut f, "h", "k", Some("m"), "-1 hours", 1, None, None);
        let b = usage_breakdown(&f.path, UsageRange::Day).unwrap();
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0].turns, 4);
        assert_eq!(b.rows[0].cost, Some(2.75));
        assert_eq!(b.rows[0].estimated_cost, 0.75);
        assert_eq!(b.rows[0].estimated_turns, 2);
        assert_eq!(b.rows[0].unpriced_turns, 1);
    }

    #[test]
    fn rows_are_ordered_by_cost_then_tokens() {
        let mut f = fixture();
        let r = |c| Some((c, CostSource::Reported));
        put(&mut f, "h", "k", Some("cheap"), "-1 hours", 1, r(0.1), None);
        put(&mut f, "h", "k", Some("dear"), "-1 hours", 1, r(5.0), None);
        put(
            &mut f,
            "h",
            "k",
            Some("free-big"),
            "-1 hours",
            100,
            None,
            None,
        );
        put(
            &mut f,
            "h",
            "k",
            Some("free-small"),
            "-1 hours",
            1,
            None,
            None,
        );
        let b = usage_breakdown(&f.path, UsageRange::Day).unwrap();
        let names: Vec<_> = b.rows.iter().map(|x| x.model.as_str()).collect();
        assert_eq!(names, ["dear", "cheap", "free-big", "free-small"]);
    }
}
