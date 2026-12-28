//! Per-workspace usage totals (chats, tokens, cost) for the sidebar and
//! workspace cards, optionally limited to a [`MetricsRange`] window.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::range::{MetricsRange, start_utc_sql};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceUsageTotals {
    pub workspace_id: String,
    /// Active (non-archived) chats. With a range: active chats that have at
    /// least one message in the window. Deleted-workspace summaries do not
    /// retain per-chat rows, so they contribute 0.
    pub chat_count: u32,
    /// Input plus output tokens.
    pub total_tokens: u64,
    pub cost_usd: f64,
}

/// Totals for each requested workspace id. Live chat messages are merged with
/// `deleted_workspace_summaries` (the same merge the dashboard cost metrics
/// use; windowed by `last_message_at`). Ids that match neither a workspace nor
/// a deleted summary are absent from the map.
pub fn workspace_usage_totals(
    db_path: &Path,
    workspace_ids: &[String],
    range: Option<MetricsRange>,
) -> Result<HashMap<String, WorkspaceUsageTotals>, rusqlite::Error> {
    let conn = Connection::open(db_path)?;
    workspace_usage_totals_with(&conn, workspace_ids, range)
}

fn workspace_usage_totals_with(
    conn: &Connection,
    ids: &[String],
    range: Option<MetricsRange>,
) -> Result<HashMap<String, WorkspaceUsageTotals>, rusqlite::Error> {
    let mut result: HashMap<String, WorkspaceUsageTotals> = HashMap::new();
    if ids.is_empty() {
        return Ok(result);
    }
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let params: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    let since = range.map(|r| start_utc_sql(r.days_back()));

    // Known ids: live workspaces and deleted summaries.
    let known_sql = format!(
        "SELECT id FROM workspaces WHERE id IN ({placeholders})
         UNION
         SELECT workspace_id FROM deleted_workspace_summaries WHERE workspace_id IN ({placeholders})"
    );
    // The IN list appears twice in `known_sql`, so bind the ids twice.
    let doubled: Vec<&dyn rusqlite::ToSql> = params.iter().chain(params.iter()).copied().collect();
    let mut known_stmt = conn.prepare(&known_sql)?;
    let known: HashSet<String> = known_stmt
        .query_map(doubled.as_slice(), |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    for id in known {
        result.insert(
            id.clone(),
            WorkspaceUsageTotals {
                workspace_id: id,
                ..Default::default()
            },
        );
    }

    let chat_sql = match &since {
        None => format!(
            "SELECT workspace_id, COUNT(*) FROM chat_sessions
             WHERE status = 'active' AND workspace_id IN ({placeholders})
             GROUP BY workspace_id"
        ),
        Some(s) => format!(
            "SELECT cs.workspace_id, COUNT(*) FROM chat_sessions cs
             WHERE cs.status = 'active' AND cs.workspace_id IN ({placeholders})
               AND EXISTS (
                   SELECT 1 FROM chat_messages m
                   WHERE m.chat_session_id = cs.id AND m.created_at >= {s}
               )
             GROUP BY cs.workspace_id"
        ),
    };
    let mut stmt = conn.prepare(&chat_sql)?;
    for row in stmt.query_map(params.as_slice(), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u32))
    })? {
        let (id, n) = row?;
        if let Some(slot) = result.get_mut(&id) {
            slot.chat_count = n;
        }
    }

    let (live_window, tu_window, deleted_window) = match &since {
        Some(s) => (
            format!("AND m.created_at >= {s}"),
            format!("AND created_at >= {s}"),
            format!("AND d.last_message_at IS NOT NULL AND d.last_message_at >= {s}"),
        ),
        None => (String::new(), String::new(), String::new()),
    };
    // Authoritative per-turn usage (reported Claude deltas, estimated Codex /
    // Antigravity / gateway costs, NULL for Ollama/local).
    let turn_usage_sql = format!(
        "SELECT workspace_id,
                COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)), 0),
                COALESCE(SUM(cost_usd), 0)
         FROM turn_usage
         WHERE workspace_id IN ({placeholders}) {tu_window}
         GROUP BY workspace_id"
    );
    // Legacy chat_messages rows recorded before `turn_usage` existed.
    // Excluding rows whose `id` exists in `turn_usage` prevents double-counting
    // modern turns and ensures `turn_usage`'s cost (including NULL for local
    // backends) wins over any raw `chat_messages.cost_usd`.
    let live_sql = format!(
        "SELECT m.workspace_id,
                COALESCE(SUM(COALESCE(m.input_tokens, 0) + COALESCE(m.output_tokens, 0)), 0),
                COALESCE(SUM(m.cost_usd), 0)
         FROM chat_messages m
         WHERE m.workspace_id IN ({placeholders}) {live_window}
           AND NOT EXISTS (SELECT 1 FROM turn_usage tu WHERE tu.message_id = m.id)
         GROUP BY m.workspace_id"
    );
    // Frozen summaries for workspaces deleted before `turn_usage` existed.
    // `turn_usage` outlives deleted workspaces, so skip summaries whose
    // workspace already has `turn_usage` rows.
    let deleted_sql = format!(
        "SELECT d.workspace_id,
                COALESCE(SUM(COALESCE(d.total_input_tokens, 0) + COALESCE(d.total_output_tokens, 0)), 0),
                COALESCE(SUM(d.total_cost_usd), 0)
         FROM deleted_workspace_summaries d
         WHERE d.workspace_id IN ({placeholders}) {deleted_window}
           AND NOT EXISTS (SELECT 1 FROM turn_usage tu WHERE tu.workspace_id = d.workspace_id)
         GROUP BY d.workspace_id"
    );
    for sql in [turn_usage_sql, live_sql, deleted_sql] {
        let mut stmt = conn.prepare(&sql)?;
        for row in stmt.query_map(params.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? as u64,
                row.get::<_, f64>(2)?,
            ))
        })? {
            let (id, tokens, cost) = row?;
            if let Some(slot) = result.get_mut(&id) {
                slot.total_tokens += tokens;
                slot.cost_usd += cost;
            }
        }
    }
    Ok(result)
}
