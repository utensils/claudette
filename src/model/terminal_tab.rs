use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TerminalTabKind {
    #[default]
    Pty,
}

/// Metadata for a terminal tab. The actual PTY process state is
/// ephemeral and managed by the Tauri backend.
#[derive(Debug, Clone, Serialize)]
#[allow(dead_code)]
pub struct TerminalTab {
    pub id: i64,
    pub workspace_id: String,
    pub title: String,
    #[serde(default)]
    pub kind: TerminalTabKind,
    pub is_script_output: bool,
    pub sort_order: i32,
    pub created_at: String,
}
