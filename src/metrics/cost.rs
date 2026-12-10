//! The rows behind the dashboard's cost figure (`cost_30d_usd`): live chat
//! messages, plus the frozen totals of deleted workspaces (windowed by their
//! last message). Kept in one place so that anything else reading spend
//! covers exactly the same rows.

/// Live chat messages (aliased `cm`) created from `start` on. A `FROM`
/// clause; the cost column is `cm.cost_usd`.
pub(super) fn live_cost_source(start: &str) -> String {
    format!("chat_messages cm WHERE cm.created_at >= {start}")
}

/// Deleted workspaces whose last message is from `start` on. A `FROM`
/// clause; the cost column is `total_cost_usd`.
pub(super) fn deleted_cost_source(start: &str) -> String {
    format!(
        "deleted_workspace_summaries
         WHERE last_message_at IS NOT NULL
           AND last_message_at >= {start}"
    )
}
