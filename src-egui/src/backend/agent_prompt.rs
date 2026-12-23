//! The Claudette MCP feature gates and the composed agent system prompt,
//! as each turn sends it:
//!
//! - The `claudette` MCP server is injected on every turn, whatever the
//!   toggles: it carries the always-on scheduling tools (`ScheduleWakeup`,
//!   `Cron*`, `Monitor`) next to the toggleable ones.
//! - `claudette_mcp_enabled` (Settings → Experimental, off unless the value
//!   is the literal `"true"`) decides whether the server lists and accepts
//!   the interaction tools (`ask_user`, `request_review`,
//!   `present_conclusion`, via `ServerFeatures::interaction`) and whether
//!   the prompt steers the agent toward them.
//! - `builtin_plugin:send_to_user:enabled` gates the attachment nudge;
//!   rich blocks and documents add their own sections.
//! - Factory subagents (a non-lead active run, or a reviewer session) get
//!   the factory routing note instead of the "ask the user" interaction
//!   nudge.
//!
//! The prompt is the bundled global prompt → harness rules → nudges →
//! repository instructions (`global_prompt::compose_system_prompt`).

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::{self, DocumentsNudge, McpNudgeOptions};
use claudette::db::Database;

/// Everything read from settings that shapes the Claudette MCP surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpFeatures {
    /// `claudette_mcp_enabled`.
    pub interaction: bool,
    pub send_to_user: bool,
    pub rich_blocks: bool,
    pub documents: DocumentsNudge,
    /// A factory subagent session (never addresses the human owner).
    pub factory_subagent: bool,
}

impl McpFeatures {
    /// Read the gates for one turn of `chat_session_id` on `harness`.
    pub fn read(db: &Database, chat_session_id: &str, harness: AgentBackendRuntimeHarness) -> Self {
        let factory_subagent = claudette::factory::orchestration::session_info(db, chat_session_id)
            .map(|info| {
                info.active_run
                    .as_ref()
                    .is_some_and(|r| r.role_kind != claudette::model::RoleKind::Lead)
                    || info.reviewer
            })
            .unwrap_or(false);
        Self {
            interaction: agent_mcp::claudette_mcp_enabled(db),
            send_to_user: agent_mcp::is_builtin_plugin_enabled(db, "send_to_user"),
            rich_blocks: agent_mcp::rich_blocks_enabled(db),
            documents: DocumentsNudge::from_settings(
                db,
                harness == AgentBackendRuntimeHarness::ClaudeCode,
            ),
            factory_subagent,
        }
    }
}

/// The nudge and the harness rules for `features`.
pub fn nudge_and_rules(
    harness: AgentBackendRuntimeHarness,
    features: &McpFeatures,
) -> (String, Option<String>) {
    if features.factory_subagent {
        return (
            agent_mcp::compose_factory_subagent_mcp_nudge_for_harness(
                harness,
                features.send_to_user,
                features.rich_blocks,
            ),
            agent_mcp::factory_subagent_rules(harness),
        );
    }
    (
        agent_mcp::compose_mcp_nudge_for_harness(
            harness,
            McpNudgeOptions {
                send_to_user: features.send_to_user,
                interaction: features.interaction,
                rich_blocks: features.rich_blocks,
                documents: features.documents,
            },
        ),
        agent_mcp::harness_mcp_rules_with_blocks(
            harness,
            features.interaction,
            features.rich_blocks,
        ),
    )
}

/// The full system prompt handed to the agent process.
pub fn compose(
    harness: AgentBackendRuntimeHarness,
    repo_instructions: Option<&str>,
    features: &McpFeatures,
) -> Option<String> {
    let (nudge, rules) = nudge_and_rules(harness, features);
    claudette::global_prompt::compose_system_prompt(
        repo_instructions,
        Some(nudge.as_str()),
        rules.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASK: &str = "mcp__claudette__ask_user";

    fn features(interaction: bool) -> McpFeatures {
        McpFeatures {
            interaction,
            send_to_user: true,
            rich_blocks: false,
            documents: DocumentsNudge::Off,
            factory_subagent: false,
        }
    }

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("t.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn the_flag_is_off_unless_literally_true() {
        let (_d, db) = db();
        let read = |db: &Database| {
            McpFeatures::read(db, "cs", AgentBackendRuntimeHarness::ClaudeCode).interaction
        };
        assert!(!read(&db));
        db.set_app_setting(agent_mcp::CLAUDETTE_MCP_SETTING, "1")
            .unwrap();
        assert!(!read(&db));
        db.set_app_setting(agent_mcp::CLAUDETTE_MCP_SETTING, "true")
            .unwrap();
        assert!(read(&db));
        db.set_app_setting(agent_mcp::CLAUDETTE_MCP_SETTING, "false")
            .unwrap();
        assert!(!read(&db));
    }

    #[test]
    fn interaction_steering_follows_the_flag() {
        let h = AgentBackendRuntimeHarness::ClaudeCode;
        let on = compose(h, Some("repo rules"), &features(true)).unwrap();
        let off = compose(h, Some("repo rules"), &features(false)).unwrap();
        assert!(on.contains(ASK), "the interaction nudge is steered when on");
        assert!(!off.contains(ASK), "and never mentioned when off");
        for prompt in [&on, &off] {
            // Scheduling rides the always-injected server either way.
            assert!(prompt.contains("ScheduleWakeup"));
            assert!(prompt.contains("repo rules"));
        }
    }

    #[test]
    fn antigravity_names_use_single_underscores() {
        let p = compose(
            AgentBackendRuntimeHarness::AntigravityAcp,
            None,
            &features(true),
        )
        .unwrap();
        assert!(!p.contains("mcp__claudette__"));
        assert!(p.contains("mcp_claudette_ask_user"));
    }

    #[test]
    fn factory_subagents_never_get_the_ask_the_user_nudge() {
        let f = McpFeatures {
            factory_subagent: true,
            ..features(true)
        };
        let (nudge, rules) = nudge_and_rules(AgentBackendRuntimeHarness::ClaudeCode, &f);
        assert!(!nudge.contains(ASK));
        assert!(rules.unwrap().contains("factory subagent"));
    }

    #[test]
    fn codex_gets_no_harness_rules() {
        let (_, rules) =
            nudge_and_rules(AgentBackendRuntimeHarness::CodexAppServer, &features(true));
        assert!(rules.is_none());
    }
}
