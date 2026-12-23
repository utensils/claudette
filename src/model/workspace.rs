use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum AgentStatus {
    Running,
    #[default]
    Idle,
    IdleWithBackground,
    Stopped,
    /// Set while the CLI is context-compacting (~90s). Visually treated
    /// like Running (spinner + disabled input) but with a distinct label.
    Compacting,
    Error(String),
}

impl AgentStatus {
    pub fn label(&self) -> &str {
        match self {
            Self::Running => "Running",
            Self::Idle => "Idle",
            Self::IdleWithBackground => "IdleWithBackground",
            Self::Stopped => "Stopped",
            Self::Compacting => "Compacting",
            Self::Error(_) => "Error",
        }
    }
}

/// Whether code from a workspace's own files (scripts, env files, agent
/// config, git hooks) may run. No `Default`: every place that builds one has
/// to decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeTrust {
    Trusted,
    Untrusted,
}

impl CodeTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
        }
    }

    /// Fails closed: anything but the exact stored `trusted` is untrusted.
    pub fn from_stored(value: Option<&str>) -> Self {
        match value {
            Some("trusted") => Self::Trusted,
            _ => Self::Untrusted,
        }
    }

    /// A paired machine from before this field ran everything.
    fn unreported() -> Self {
        Self::Trusted
    }

    pub fn is_trusted(self) -> bool {
        self == Self::Trusted
    }

    pub fn is_untrusted(self) -> bool {
        self == Self::Untrusted
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WorkspaceStatus {
    Active,
    Archived,
}

impl WorkspaceStatus {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }
}

/// Returned when a string doesn't correspond to any known [`WorkspaceStatus`].
/// Surfacing the unknown value (instead of silently coercing) lets callers
/// detect corrupted DB rows or values written by a forward-version of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseWorkspaceStatusError(pub String);

impl std::fmt::Display for ParseWorkspaceStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown WorkspaceStatus value: {:?}", self.0)
    }
}

impl std::error::Error for ParseWorkspaceStatusError {}

impl std::str::FromStr for WorkspaceStatus {
    type Err = ParseWorkspaceStatusError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            other => Err(ParseWorkspaceStatusError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct Workspace {
    pub id: String,
    pub repository_id: String,
    pub name: String,
    pub branch_name: String,
    pub worktree_path: Option<String>,
    pub status: WorkspaceStatus,
    pub agent_status: AgentStatus,
    pub status_line: String,
    pub created_at: String,
    /// Per-repository display order for the sidebar. Persisted via the
    /// `workspaces.sort_order` column; reassigned by `reorder_workspaces`.
    #[serde(default)]
    pub sort_order: i32,
    /// Values supplied at workspace-create time for the repo's declared
    /// `required_inputs`. Keys mirror the schema's field keys; values are
    /// already coerced to strings on the way in. `None` when the repo had
    /// no inputs declared (the common case).
    #[serde(default)]
    pub input_values: Option<std::collections::HashMap<String, String>>,
    /// User-set "sleep" flag (`workspaces.sleeping`). A sleeping workspace
    /// is still `Active` and keeps its worktree, but background work for it
    /// (agent processes, terminals, SCM polling, branch reconcile, scheduled
    /// tasks) is stopped or skipped until the user opens it again.
    #[serde(default)]
    pub sleeping: bool,
    /// Whether code from the worktree's own files may run
    /// (`workspaces.code_trust`). See [`crate::code_trust`].
    #[serde(default = "CodeTrust::unreported")]
    pub code_trust: CodeTrust,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_deserializes_minimal_previous_release_json() {
        let json = r#"{
            "id": "ws1",
            "repository_id": "r1",
            "name": "feat",
            "branch_name": "feat",
            "worktree_path": "/tmp/ws1",
            "status": "Active",
            "agent_status": "Idle",
            "status_line": "",
            "created_at": "2025-01-01T00:00:00Z"
        }"#;
        let ws: Workspace = serde_json::from_str(json).expect("older workspace JSON should decode");
        assert_eq!(ws.sort_order, 0);
        assert!(ws.input_values.is_none());
        assert!(!ws.sleeping);
    }
}
