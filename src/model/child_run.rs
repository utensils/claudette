use serde::{Deserialize, Serialize};

/// Lifecycle of a launcher-registered child run. Only `running` is open;
/// every other state is final, except that a launcher which turns out to be
/// alive may still finish a `lost` run. `lost` is inferred by the host (the
/// launcher's process or credential is gone), never sent by a launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildRunStatus {
    Running,
    Completed,
    Failed,
    Stopped,
    Lost,
}

impl ChildRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Lost => "lost",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "running" => Self::Running,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "stopped" => Self::Stopped,
            "lost" => Self::Lost,
            _ => return None,
        })
    }

    /// Statuses a launcher may report through `child_run.finish`.
    pub fn is_launcher_final(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Stopped)
    }
}

/// A durable run registered by `claudette agent run` from inside a chat.
/// `pid` is display-only: the host never signals or opens anything based on
/// it. `log_path` is assigned by the host under its data directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildRun {
    pub id: String,
    pub session_id: String,
    pub name: Option<String>,
    pub command: String,
    pub harness: Option<String>,
    pub pid: u32,
    pub status: ChildRunStatus,
    pub exit_code: Option<i32>,
    pub summary: Option<String>,
    /// Empty on rows from a paired machine, which never sends its paths.
    #[serde(default)]
    pub log_path: String,
    pub started_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
    pub stop_requested: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_run_status_round_trips_as_snake_case() {
        for status in [
            ChildRunStatus::Running,
            ChildRunStatus::Completed,
            ChildRunStatus::Failed,
            ChildRunStatus::Stopped,
            ChildRunStatus::Lost,
        ] {
            assert_eq!(ChildRunStatus::parse(status.as_str()), Some(status));
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::json!(status.as_str())
            );
        }
        assert_eq!(ChildRunStatus::parse("disconnected"), None);
    }
}
