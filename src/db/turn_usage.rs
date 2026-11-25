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

impl Database {
    /// Insert or replace the usage row for one assistant message. A replay of
    /// the same turn overwrites every column, including `created_at`.
    pub fn upsert_turn_usage(&self, u: &TurnUsage) -> rusqlite::Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO turn_usage ({COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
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
                    created_at = excluded.created_at"
            ),
            params![
                u.message_id,
                u.chat_session_id,
                u.workspace_id,
                u.repository_id,
                u.backend_id,
                u.backend_kind,
                u.harness,
                u.model,
                u.effort,
                u.input_tokens,
                u.output_tokens,
                u.cache_read_tokens,
                u.cache_creation_tokens,
                u.subagent_tokens,
                u.cost_usd,
                u.cost_source.map(|c| c.as_str()),
                u.duration_ms,
                u.created_at,
            ],
        )?;
        Ok(())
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
}
