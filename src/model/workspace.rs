use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[allow(dead_code)]
pub enum AgentStatus {
    Running,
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

#[derive(Debug, Clone, PartialEq, Serialize)]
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

/// Why a workspace was put to sleep (`workspaces.sleep_reason`).
///
/// Kept when the workspace wakes, so a workspace woken for a scheduled run
/// returns to sleep with the reason it had. Only meaningful while the
/// workspace sleeps or is awake for a run (`woken_for_run_at` set).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SleepReason {
    /// Slept by hand (context menu, CLI). Every row from before this
    /// column existed reads `User`.
    #[default]
    User,
    /// Slept by the idle auto-sleep sweep.
    Auto,
}

impl SleepReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Auto => "auto",
        }
    }

    /// Parse a stored value. Unknown values (a newer release's reason read
    /// by an older one) degrade to `User` instead of failing the row, so
    /// one odd value can't break `list_workspaces` for the whole app.
    pub fn from_db(raw: &str) -> Self {
        match raw {
            "auto" => Self::Auto,
            "user" => Self::User,
            other => {
                tracing::warn!(
                    target: "claudette::db",
                    value = other,
                    "unknown workspaces.sleep_reason; treating as user"
                );
                Self::User
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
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
    pub sort_order: i32,
    /// Values supplied at workspace-create time for the repo's declared
    /// `required_inputs`. Keys mirror the schema's field keys; values are
    /// already coerced to strings on the way in. `None` when the repo had
    /// no inputs declared (the common case).
    pub input_values: Option<std::collections::HashMap<String, String>>,
    /// "Sleep" flag (`workspaces.sleeping`). A sleeping workspace is still
    /// `Active` and keeps its worktree, but background work for it (agent
    /// processes, terminals, SCM polling, branch reconcile) is stopped or
    /// skipped until the user opens it again. A scheduled task still fires:
    /// it wakes the workspace for the run only
    /// (`claudette::ops::scheduled_wake`).
    pub sleeping: bool,
    /// Why the workspace sleeps (`workspaces.sleep_reason`); see
    /// [`SleepReason`].
    ///
    /// `Workspace` only derives `Serialize`, so the `#[serde(default)]` on
    /// this field and the next has no effect here. A peer that deserializes
    /// this payload into its own type must default both fields itself: an
    /// older desktop or server sends neither.
    #[serde(default)]
    pub sleep_reason: SleepReason,
    /// When a sleeping workspace was woken only for a scheduled run
    /// (`workspaces.woken_for_run_at`, RFC 3339 UTC). `None` for a
    /// workspace that is awake for any other reason, or asleep. While set,
    /// the workspace returns to sleep after the run and background work
    /// stays off until the user opens it
    /// (`claudette::ops::run_wake::runs_background_work`).
    #[serde(default)]
    pub woken_for_run_at: Option<String>,
}
