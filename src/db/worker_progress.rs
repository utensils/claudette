//! Checkpoint progress from a long-lived process. Both forks and restarted
//! processes can reuse a tool id. Only the original row belongs to the sender.
use super::{AgentActivityUpdate, Database};
use crate::agent::WorkflowProgressEntry;
use rusqlite::params;

pub struct WorkerProgress<'a> {
    pub task_id: Option<&'a str>,
    pub description: Option<&'a str>,
    pub last_tool: Option<&'a str>,
    pub tree: &'a [WorkflowProgressEntry],
    pub meta: &'a AgentActivityUpdate,
}

impl Database {
    /// Apply a snapshot to the exact row returned by the checkpoint writer.
    /// Preserve the tool input, original result and fields supplied by other
    /// sources, such as the child transcript or a subagent stop hook.
    pub fn update_worker_progress(
        &self,
        checkpoint: &str,
        row: &str,
        progress: WorkerProgress<'_>,
    ) -> rusqlite::Result<usize> {
        let tree = (!progress.tree.is_empty())
            .then(|| serde_json::to_string(progress.tree))
            .transpose()
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let m = progress.meta;
        let changed = self.conn.execute(
            "UPDATE turn_tool_activities
                SET agent_task_id = COALESCE(?3,agent_task_id),
                    agent_description = COALESCE(?4,agent_description),
                    agent_last_tool_name = COALESCE(?5,agent_last_tool_name),
                    workflow_progress_json = COALESCE(?6,workflow_progress_json),
                    agent_status = COALESCE(?7,agent_status),
                    agent_result_text = COALESCE(?8,agent_result_text),
                    agent_tool_use_count = COALESCE(?9,agent_tool_use_count),
                    agent_total_tokens = COALESCE(?10,agent_total_tokens),
                    agent_duration_ms = COALESCE(?11,agent_duration_ms),
                    agent_model = COALESCE(?12,agent_model),
                    agent_model_source = COALESCE(?13,agent_model_source),
                    agent_context_window = COALESCE(?14,agent_context_window),
                    agent_tool_calls_json = COALESCE(?15,agent_tool_calls_json),
                    agent_thinking_blocks_json = COALESCE(?16,agent_thinking_blocks_json)
              WHERE id = ?1 AND checkpoint_id = ?2 AND tool_name IN ('Workflow','Agent','Task')",
            params![
                row,
                checkpoint,
                progress.task_id,
                progress.description,
                progress.last_tool,
                tree,
                m.agent_status,
                m.agent_result_text,
                m.agent_tool_use_count,
                m.agent_total_tokens,
                m.agent_duration_ms,
                m.agent_model,
                m.agent_model_source,
                m.agent_context_window,
                m.agent_tool_calls_json,
                m.agent_thinking_blocks_json,
            ],
        )?;
        // Either this refresh sees the usage row, or the recorder's
        // upsert_turn_usage_summing_subagents sees the updated activity.
        if changed > 0
            && m.agent_total_tokens.is_some()
            && let Err(e) = self.refresh_turn_usage_subagent_tokens_for_checkpoint(checkpoint)
        {
            tracing::warn!(error = %e, "could not refresh subagent token sum");
        }
        Ok(changed)
    }
}
