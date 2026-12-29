//! Per-chat-session spend and token totals.
//!
//! Reads `turn_usage` first (reported Claude deltas, estimated Codex /
//! Antigravity / gateway costs, and NULL for local Ollama turns) and adds any
//! legacy pre-`turn_usage` `chat_messages` rows whose `id` is not in
//! `turn_usage`. That gives one consistent "This session" number for the
//! composer's context popover without double-counting modern turns or dropping
//! historical ones.

use std::path::Path;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// Spend and token summary for a single chat session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCostSummary {
    /// Total USD spent in this chat session (reported + estimated), or `None`
    /// when no priced turns exist (empty session, local/Ollama backend, or
    /// unpriced models only).
    pub cost_usd: Option<f64>,
    /// True when at least one priced turn in this session used a list-price
    /// estimate (`cost_source = 'estimated'`).
    pub has_estimated: bool,
    /// Number of recorded turns in this session with no known price.
    pub unpriced_turns: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_tokens: i64,
}

pub fn session_cost(
    db_path: &Path,
    chat_session_id: &str,
) -> Result<SessionCostSummary, rusqlite::Error> {
    let conn = Connection::open(db_path)?;
    session_cost_with(&conn, chat_session_id)
}

pub fn session_cost_with(
    conn: &Connection,
    chat_session_id: &str,
) -> Result<SessionCostSummary, rusqlite::Error> {
    let (
        tu_turns,
        tu_cost,
        tu_estimated_turns,
        tu_unpriced_turns,
        tu_input,
        tu_output,
        tu_cache_read,
        tu_cache_creation,
    ): (i64, Option<f64>, i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT
            COUNT(*),
            SUM(cost_usd),
            COALESCE(SUM(CASE WHEN cost_source = 'estimated' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN cost_usd IS NULL THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_creation_tokens), 0)
         FROM turn_usage
         WHERE chat_session_id = ?1",
        params![chat_session_id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        },
    )?;

    // Legacy turns recorded before `turn_usage` existed: `chat_messages.cost_usd`
    // is written only on a turn's anchor assistant message (the same id used as
    // `turn_usage.message_id`), so `NOT EXISTS` cleanly deduplicates modern
    // turns without dropping historical spend.
    let (legacy_cost, legacy_input, legacy_output, legacy_cache_read, legacy_cache_creation): (
        Option<f64>,
        i64,
        i64,
        i64,
        i64,
    ) = conn.query_row(
        "SELECT
            SUM(m.cost_usd),
            COALESCE(SUM(m.input_tokens), 0),
            COALESCE(SUM(m.output_tokens), 0),
            COALESCE(SUM(m.cache_read_tokens), 0),
            COALESCE(SUM(m.cache_creation_tokens), 0)
         FROM chat_messages m
         WHERE m.chat_session_id = ?1
           AND m.role = 'assistant'
           AND NOT EXISTS (
               SELECT 1 FROM turn_usage tu WHERE tu.message_id = m.id
           )",
        params![chat_session_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;

    let cost_usd = match (tu_cost, legacy_cost) {
        (Some(a), Some(b)) => Some(a + b),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };

    // Only fall back to `chat_messages` token sums when the session has no
    // `turn_usage` rows at all; in multi-message modern turns, non-anchor
    // assistant rows in `chat_messages` are already rolled into the turn's
    // `turn_usage` row.
    let (input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens) = if tu_turns > 0 {
        (tu_input, tu_output, tu_cache_read, tu_cache_creation)
    } else {
        (
            legacy_input,
            legacy_output,
            legacy_cache_read,
            legacy_cache_creation,
        )
    };

    Ok(SessionCostSummary {
        cost_usd,
        has_estimated: tu_estimated_turns > 0,
        unpriced_turns: tu_unpriced_turns,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::model::{ChatMessage, ChatRole, CostSource, TurnUsage};

    fn insert_msg(db: &Database, id: &str, session: &str, cost: Option<f64>, input: Option<i64>) {
        db.conn()
            .execute_batch("PRAGMA foreign_keys = OFF;")
            .unwrap();
        db.insert_chat_message(&ChatMessage {
            id: id.into(),
            workspace_id: "w1".into(),
            chat_session_id: session.into(),
            role: ChatRole::Assistant,
            content: "ok".into(),
            cost_usd: cost,
            duration_ms: Some(100),
            created_at: String::new(),
            thinking: None,
            input_tokens: input,
            output_tokens: Some(10),
            cache_read_tokens: None,
            cache_creation_tokens: None,
            scheduled_task_id: None,
            author: None,
        })
        .unwrap();
    }

    fn insert_tu(
        db: &Database,
        id: &str,
        session: &str,
        cost: Option<f64>,
        source: Option<CostSource>,
    ) {
        db.upsert_turn_usage(&TurnUsage {
            message_id: id.into(),
            chat_session_id: session.into(),
            workspace_id: "w1".into(),
            repository_id: None,
            backend_id: None,
            backend_kind: Some("anthropic".into()),
            harness: Some("claude_code".into()),
            model: Some("claude-sonnet-5".into()),
            effort: None,
            input_tokens: Some(100),
            output_tokens: Some(50),
            cache_read_tokens: Some(1000),
            cache_creation_tokens: Some(200),
            subagent_tokens: None,
            cost_usd: cost,
            cost_source: source,
            duration_ms: Some(100),
            created_at: "2026-12-01 00:00:00".into(),
        })
        .unwrap();
    }

    #[test]
    fn prefers_turn_usage_over_chat_messages_without_double_counting() {
        let db = Database::open_in_memory().unwrap();
        // Legacy turn before turn_usage existed.
        insert_msg(&db, "old", "s1", Some(0.50), Some(100));
        // Modern Claude turn present in both tables (must be counted once).
        insert_msg(&db, "m1", "s1", Some(0.25), Some(100));
        insert_tu(&db, "m1", "s1", Some(0.25), Some(CostSource::Reported));
        // Modern Codex turn with estimated cost in turn_usage only.
        insert_msg(&db, "m2", "s1", None, Some(100));
        insert_tu(&db, "m2", "s1", Some(0.15), Some(CostSource::Estimated));
        // Modern Ollama turn whose bogus chat_messages.cost_usd is overridden by NULL turn_usage.
        insert_msg(&db, "m3", "s1", Some(9.99), Some(100));
        insert_tu(&db, "m3", "s1", None, None);

        let summary = session_cost_with(db.conn(), "s1").unwrap();
        assert!((summary.cost_usd.unwrap() - 0.90).abs() < 1e-9);
        assert!(summary.has_estimated);
        assert_eq!(summary.unpriced_turns, 1);
        assert_eq!(summary.input_tokens, 300);
        assert_eq!(summary.output_tokens, 150);
        assert_eq!(summary.cache_read_tokens, 3000);
        assert_eq!(summary.cache_creation_tokens, 600);
    }

    #[test]
    fn empty_or_local_only_session_returns_none_cost() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(
            session_cost_with(db.conn(), "empty").unwrap().cost_usd,
            None
        );

        insert_msg(&db, "local1", "s-local", Some(1.23), Some(50));
        insert_tu(&db, "local1", "s-local", None, None);
        let local = session_cost_with(db.conn(), "s-local").unwrap();
        assert_eq!(local.cost_usd, None);
        assert_eq!(local.unpriced_turns, 1);
    }
}
