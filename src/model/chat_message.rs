use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(dead_code)]
pub enum ChatRole {
    User,
    Assistant,
    System,
}

impl ChatRole {
    pub fn as_str(&self) -> &str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }
}

/// Returned when a string doesn't correspond to any known [`ChatRole`].
/// Surfacing the unknown value (instead of silently coercing) lets callers
/// detect corrupted DB rows or values written by a forward-version of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseChatRoleError(pub String);

impl std::fmt::Display for ParseChatRoleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown ChatRole value: {:?}", self.0)
    }
}

impl std::error::Error for ParseChatRoleError {}

impl std::str::FromStr for ChatRole {
    type Err = ParseChatRoleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            "system" => Ok(Self::System),
            other => Err(ParseChatRoleError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct ChatMessage {
    pub id: String,
    pub workspace_id: String,
    pub chat_session_id: String,
    pub role: ChatRole,
    pub content: String,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    pub created_at: String,
    #[serde(default)]
    pub thinking: Option<String>,
    /// Per-message input tokens reported by the CLI. NULL for historical rows.
    #[serde(default)]
    pub input_tokens: Option<i64>,
    /// Per-message output tokens reported by the CLI. NULL for historical rows.
    #[serde(default)]
    pub output_tokens: Option<i64>,
    /// Per-message cache-read input tokens (maps to `cache_read_input_tokens`
    /// in the Anthropic API). NULL for historical rows.
    #[serde(default)]
    pub cache_read_tokens: Option<i64>,
    /// Per-message cache-creation input tokens (maps to
    /// `cache_creation_input_tokens` in the Anthropic API). NULL for historical rows.
    #[serde(default)]
    pub cache_creation_tokens: Option<i64>,
    /// Id of the scheduled task (`agent_scheduled_tasks.id`) that injected this
    /// message, when it was fired by the scheduler rather than typed by the
    /// user. `None` for ordinary prompts. Drives the "Scheduled" affordance on
    /// the triggering user message; not a foreign key (the task may be deleted
    /// while its history remains).
    #[serde(default)]
    pub scheduled_task_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_message_deserializes_minimal_previous_release_json() {
        let json = r#"{
            "id": "m1",
            "workspace_id": "ws1",
            "chat_session_id": "s1",
            "role": "User",
            "content": "hello",
            "created_at": "2025-01-01T00:00:00Z"
        }"#;
        let m: ChatMessage = serde_json::from_str(json).expect("older message JSON should decode");
        assert!(m.thinking.is_none());
        assert!(m.input_tokens.is_none());
        assert!(m.scheduled_task_id.is_none());
    }
}
