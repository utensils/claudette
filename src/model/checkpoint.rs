use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationCheckpoint {
    pub id: String,
    pub workspace_id: String,
    pub chat_session_id: String,
    pub message_id: String,
    pub commit_hash: Option<String>,
    /// Whether this checkpoint has file snapshot data in the `checkpoint_files`
    /// table. When true, rollback restores files from SQLite instead of git.
    pub has_file_state: bool,
    pub turn_index: i32,
    pub message_count: i32,
    pub created_at: String,
}

/// A single file captured in a checkpoint snapshot.
///
/// Storage is content-addressed via [`Self::blob_sha256`] — persisted rows
/// written after #940 / #942 dedupe hold only the sha; the bytes live once
/// in `checkpoint_blobs` keyed by that hash. [`Self::content`] carries
/// materialized file bytes at API boundaries: write callers pass bytes here
/// so the DB layer can upsert the blob, and read callers receive bytes here
/// after the DB layer joins through `checkpoint_blobs`. The column is stored
/// inline only for legacy rows that have not been backfilled yet.
#[derive(Debug, Clone)]
pub struct CheckpointFile {
    pub id: String,
    pub checkpoint_id: String,
    pub file_path: String,
    /// Materialized file bytes for restore or blob insertion. Persisted inline
    /// only for un-backfilled legacy rows.
    pub content: Option<Vec<u8>>,
    /// Hex sha256 of the file's raw bytes; references `checkpoint_blobs.sha256`.
    /// `None` only for un-backfilled legacy rows.
    pub blob_sha256: Option<String>,
    pub file_mode: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnToolActivity {
    pub id: String,
    pub checkpoint_id: String,
    pub tool_use_id: String,
    pub tool_name: String,
    pub input_json: String,
    pub result_text: String,
    pub summary: String,
    pub sort_order: i32,
    /// Number of assistant text messages in this turn after which the tool
    /// activity should render. Zero means before the first assistant message.
    pub assistant_message_ordinal: i32,
    pub agent_task_id: Option<String>,
    pub agent_description: Option<String>,
    pub agent_last_tool_name: Option<String>,
    pub agent_tool_use_count: Option<i32>,
    pub agent_status: Option<String>,
    pub agent_tool_calls_json: String,
    #[serde(default = "empty_json_array")]
    pub agent_thinking_blocks_json: String,
    #[serde(default)]
    pub agent_result_text: Option<String>,
    /// Serialized `Vec<claudette::agent::WorkflowProgressEntry>` — the
    /// phase/agent tree of a `Workflow` tool run. `"[]"` for every other
    /// tool. Defaulted on deserialize so activity payloads persisted before
    /// the column existed still load.
    #[serde(default = "empty_json_array")]
    pub workflow_progress_json: String,
    /// Subagent token total from the CLI's task usage. `None` for non-Agent
    /// tools and rows persisted before the column existed.
    #[serde(default)]
    pub agent_total_tokens: Option<i64>,
    /// Subagent wall-clock duration from the CLI's task usage.
    #[serde(default)]
    pub agent_duration_ms: Option<i64>,
    /// The model id on the subagent's chip. `None` for non-Agent tools,
    /// rows saved before the column existed, and agents nothing named.
    #[serde(default)]
    pub agent_model: Option<String>,
    /// Which rule chose `agent_model`: `input`, `definition`, `parent` or
    /// `provider`.
    #[serde(default)]
    pub agent_model_source: Option<String>,
    /// The context window the CLI reported for `agent_model`.
    #[serde(default)]
    pub agent_context_window: Option<i64>,
}

fn empty_json_array() -> String {
    "[]".to_string()
}

/// Grouped checkpoint + activities for loading completed turns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletedTurnData {
    pub checkpoint_id: String,
    pub message_id: String,
    pub turn_index: i32,
    pub message_count: i32,
    pub commit_hash: Option<String>,
    pub activities: Vec<TurnToolActivity>,
}
