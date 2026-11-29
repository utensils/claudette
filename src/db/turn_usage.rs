//! Per-turn usage rows (`turn_usage`), keyed by assistant message id.

use rusqlite::types::Type;
use rusqlite::{OptionalExtension, Row, params};

use crate::model::{CostSource, TurnUsage};

use super::Database;

const COLUMNS: &str = "message_id, chat_session_id, workspace_id, repository_id, backend_id,
    backend_kind, harness, model, effort, input_tokens, output_tokens, cache_read_tokens,
    cache_creation_tokens, subagent_tokens, cost_usd, cost_source, duration_ms, created_at";

fn read(row: &Row<'_>) -> rusqlite::Result<TurnUsage> {
    let cost_source = row
        .get::<_, Option<String>>(15)?
        .map(|s| {
            s.parse::<CostSource>()
                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(15, Type::Text, Box::new(e)))
        })
        .transpose()?;
    Ok(TurnUsage {
        message_id: row.get(0)?,
        chat_session_id: row.get(1)?,
        workspace_id: row.get(2)?,
        repository_id: row.get(3)?,
        backend_id: row.get(4)?,
        backend_kind: row.get(5)?,
        harness: row.get(6)?,
        model: row.get(7)?,
        effort: row.get(8)?,
        input_tokens: row.get(9)?,
        output_tokens: row.get(10)?,
        cache_read_tokens: row.get(11)?,
        cache_creation_tokens: row.get(12)?,
        subagent_tokens: row.get(13)?,
        cost_usd: row.get(14)?,
        cost_source,
        duration_ms: row.get(16)?,
        created_at: row.get(17)?,
    })
}

/// `INSERT ... ON CONFLICT` for one usage row; `subagent` is the SQL for
/// the `subagent_tokens` value (`?14`, or a subquery on `?1`).
fn upsert_sql(subagent: &str) -> String {
    format!(
        "INSERT INTO turn_usage ({COLUMNS})
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, {subagent}, ?15, ?16,
                 ?17, ?18)
         ON CONFLICT(message_id) DO UPDATE SET
            chat_session_id = excluded.chat_session_id,
            workspace_id = excluded.workspace_id,
            repository_id = excluded.repository_id,
            backend_id = excluded.backend_id,
            backend_kind = excluded.backend_kind,
            harness = excluded.harness,
            model = excluded.model,
            effort = excluded.effort,
            input_tokens = excluded.input_tokens,
            output_tokens = excluded.output_tokens,
            cache_read_tokens = excluded.cache_read_tokens,
            cache_creation_tokens = excluded.cache_creation_tokens,
            subagent_tokens = excluded.subagent_tokens,
            cost_usd = excluded.cost_usd,
            cost_source = excluded.cost_source,
            duration_ms = excluded.duration_ms,
            created_at = excluded.created_at
         RETURNING subagent_tokens"
    )
}

macro_rules! upsert_params {
    ($u:expr) => {
        params![
            $u.message_id,
            $u.chat_session_id,
            $u.workspace_id,
            $u.repository_id,
            $u.backend_id,
            $u.backend_kind,
            $u.harness,
            $u.model,
            $u.effort,
            $u.input_tokens,
            $u.output_tokens,
            $u.cache_read_tokens,
            $u.cache_creation_tokens,
            $u.subagent_tokens,
            $u.cost_usd,
            $u.cost_source.map(|c| c.as_str()),
            $u.duration_ms,
            $u.created_at,
        ]
    };
}

impl Database {
    /// Insert or replace the usage row for one assistant message. A replay of
    /// the same turn overwrites every column, including `created_at`.
    pub fn upsert_turn_usage(&self, u: &TurnUsage) -> rusqlite::Result<()> {
        self.conn
            .query_row(&upsert_sql("?14"), upsert_params!(u), |_| Ok(()))
    }

    /// [`Self::upsert_turn_usage`], with `subagent_tokens` summed from the
    /// turn's tool activities inside the same statement (`u.subagent_tokens`
    /// is ignored), so an activity saved concurrently is either counted here
    /// or refreshes the row after it. Returns the stored sum.
    pub fn upsert_turn_usage_summing_subagents(
        &self,
        u: &TurnUsage,
    ) -> rusqlite::Result<Option<i64>> {
        self.conn.query_row(
            &upsert_sql(&format!("({})", TURN_SUBAGENT_TOKENS_SQL)),
            upsert_params!(u),
            |r| r.get(0),
        )
    }

    pub fn get_turn_usage(&self, message_id: &str) -> rusqlite::Result<Option<TurnUsage>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM turn_usage WHERE message_id = ?1"),
                [message_id],
                read,
            )
            .optional()
    }

    /// Every usage row of the given sessions, oldest first. Each row once,
    /// however often its session is listed.
    pub fn list_turn_usage_for_sessions(
        &self,
        chat_session_ids: &[String],
    ) -> rusqlite::Result<Vec<TurnUsage>> {
        let ids = serde_json::Value::from(chat_session_ids.to_vec()).to_string();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM turn_usage
             WHERE chat_session_id IN (SELECT value FROM json_each(?1))
             ORDER BY created_at, message_id"
        ))?;
        stmt.query_map([ids], read)?.collect()
    }

    /// `created_at` of a persisted chat message, or `None` when no such
    /// message exists. A turn's usage row takes its time from its message.
    pub fn chat_message_created_at(&self, message_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT created_at FROM chat_messages WHERE id = ?1",
                [message_id],
                |r| r.get(0),
            )
            .optional()
    }

    /// Summed `[input, output, cache_read, cache_creation]` token columns of
    /// the given chat messages. Each sum is `None` when no message recorded
    /// that column, like SQL `SUM`.
    pub fn chat_message_token_totals(
        &self,
        message_ids: &[String],
    ) -> rusqlite::Result<[Option<i64>; 4]> {
        let mut totals = [None; 4];
        let mut stmt = self.conn.prepare(
            "SELECT input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens
               FROM chat_messages WHERE id = ?1",
        )?;
        for id in message_ids {
            let Some(row) = stmt
                .query_row([id], |r| {
                    Ok([r.get::<_, Option<i64>>(0)?, r.get(1)?, r.get(2)?, r.get(3)?])
                })
                .optional()?
            else {
                continue;
            };
            for (total, value) in totals.iter_mut().zip(row) {
                if let Some(v) = value {
                    *total = Some(total.unwrap_or(0) + v);
                }
            }
        }
        Ok(totals)
    }

    /// Sum of `turn_tool_activities.agent_total_tokens` over the turn whose
    /// checkpoint is anchored at `message_id`. `None` when the turn has no
    /// activity reporting subagent tokens.
    pub fn turn_subagent_tokens(&self, message_id: &str) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row(TURN_SUBAGENT_TOKENS_SQL, [message_id], |r| r.get(0))
    }

    /// Recompute `subagent_tokens` on the usage row of the turn checkpointed
    /// as `checkpoint_id`. Tool activities are saved after the turn's usage
    /// row is written, so this runs when they land. Returns rows updated;
    /// zero is normal (no usage row for that turn).
    pub fn refresh_turn_usage_subagent_tokens_for_checkpoint(
        &self,
        checkpoint_id: &str,
    ) -> rusqlite::Result<usize> {
        self.conn
            .execute(&refresh_for_checkpoint_sql(), [checkpoint_id])
    }

    /// Recompute `subagent_tokens` on the usage row of the turn holding the
    /// `Agent` activity `tool_use_id` in `chat_session_id`, after a late
    /// subagent update. Session-scoped for the same reason as
    /// `update_turn_agent_activity`: forks copy `tool_use_id` verbatim.
    pub fn refresh_turn_usage_subagent_tokens_for_agent_activity(
        &self,
        chat_session_id: &str,
        tool_use_id: &str,
    ) -> rusqlite::Result<usize> {
        self.conn.execute(
            &refresh_for_agent_activity_sql(),
            params![tool_use_id, chat_session_id],
        )
    }
}

/// The subagent token sum of the turn anchored at `?1`. Finds the
/// checkpoint through `idx_conversation_checkpoints_message`.
const TURN_SUBAGENT_TOKENS_SQL: &str = "SELECT SUM(ta.agent_total_tokens)
       FROM turn_tool_activities ta
       JOIN conversation_checkpoints cp ON cp.id = ta.checkpoint_id
      WHERE cp.message_id = ?1";

/// Correlated subquery: the subagent token sum for the `turn_usage` row
/// being updated.
const SUBAGENT_SUM: &str = "SELECT SUM(ta.agent_total_tokens)
       FROM turn_tool_activities ta
       JOIN conversation_checkpoints cp ON cp.id = ta.checkpoint_id
      WHERE cp.message_id = turn_usage.message_id";

fn refresh_for_checkpoint_sql() -> String {
    format!(
        "UPDATE turn_usage SET subagent_tokens = ({SUBAGENT_SUM})
          WHERE message_id IN (
                SELECT message_id FROM conversation_checkpoints WHERE id = ?1)"
    )
}

fn refresh_for_agent_activity_sql() -> String {
    format!(
        "UPDATE turn_usage SET subagent_tokens = ({SUBAGENT_SUM})
          WHERE message_id IN (
                SELECT cp.message_id
                  FROM turn_tool_activities ta
                  JOIN conversation_checkpoints cp ON cp.id = ta.checkpoint_id
                 WHERE ta.tool_use_id = ?1 AND cp.chat_session_id = ?2)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(id: &str) -> TurnUsage {
        TurnUsage {
            message_id: id.into(),
            chat_session_id: "s1".into(),
            workspace_id: "w1".into(),
            repository_id: Some("r1".into()),
            backend_id: Some("anthropic".into()),
            backend_kind: Some("anthropic".into()),
            harness: Some("claude".into()),
            model: Some("opus".into()),
            effort: Some("high".into()),
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: Some(5),
            cache_creation_tokens: Some(6),
            subagent_tokens: Some(7),
            cost_usd: Some(0.25),
            cost_source: Some(CostSource::Reported),
            duration_ms: Some(1200),
            created_at: "2026-11-25T00:00:00Z".into(),
        }
    }

    #[test]
    fn turn_usage_round_trips_and_upsert_replaces() {
        // No foreign keys: rows need no workspace or session to exist.
        let db = Database::open_in_memory().unwrap();
        let first = usage("m1");
        db.upsert_turn_usage(&first).unwrap();
        assert_eq!(db.get_turn_usage("m1").unwrap(), Some(first.clone()));
        assert!(db.get_turn_usage("m2").unwrap().is_none());

        let replay = TurnUsage {
            output_tokens: Some(40),
            cost_usd: None,
            cost_source: None,
            ..first
        };
        db.upsert_turn_usage(&replay).unwrap();
        assert_eq!(db.get_turn_usage("m1").unwrap(), Some(replay));
    }

    /// The `detail` column of `EXPLAIN QUERY PLAN` for `sql`.
    fn plan(db: &Database, sql: &str) -> Vec<String> {
        let mut stmt = db
            .conn()
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let n = stmt.parameter_count();
        let args: Vec<&dyn rusqlite::ToSql> =
            (0..n).map(|_| &"x" as &dyn rusqlite::ToSql).collect();
        stmt.query_map(args.as_slice(), |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    /// No plan line reads a whole table.
    fn no_scan(plan: &[String]) -> bool {
        !plan.iter().any(|l| l.starts_with("SCAN "))
    }

    #[test]
    fn the_subagent_token_sums_find_their_checkpoint_by_index() {
        let db = Database::open_in_memory().unwrap();
        let sqls = [
            TURN_SUBAGENT_TOKENS_SQL.to_string(),
            refresh_for_checkpoint_sql(),
            refresh_for_agent_activity_sql(),
        ];
        for sql in &sqls {
            let p = plan(&db, sql);
            assert!(no_scan(&p), "{sql}\n{p:?}");
        }
        for sql in &sqls[..2] {
            let p = plan(&db, sql);
            assert!(
                p.iter()
                    .any(|l| l.contains("idx_conversation_checkpoints_message")),
                "{sql}\n{p:?}"
            );
        }
        // Without the index, the per-turn sums scan every checkpoint.
        db.conn()
            .execute_batch("DROP INDEX idx_conversation_checkpoints_message")
            .unwrap();
        for sql in &sqls[..2] {
            assert!(!no_scan(&plan(&db, sql)), "{sql}");
        }
    }
}
