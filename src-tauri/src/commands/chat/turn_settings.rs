//! The desktop's side of `claudette::chat_turn_settings`: record what each
//! turn runs with, and report it on `get_chat_snapshot`.

use claudette::agent::AgentSettings;
use claudette::chat_turn_settings::ChatTurnSettings;

use crate::state::AppState;

/// Record the plan mode, model and backend a turn of `chat_session_id` runs
/// with, as `send_chat_message` resolved them (the same values it emits in
/// `chat-turn-settings`).
pub(crate) fn record(state: &AppState, chat_session_id: &str, settings: &AgentSettings) {
    state.turn_settings.record_turn(
        chat_session_id,
        settings.plan_mode,
        settings.model.as_deref(),
        settings.backend_runtime.backend_id.as_deref(),
    );
}

/// What the snapshot reports for `chat_session_id`; `None` when unknown.
pub(crate) fn report(state: &AppState, chat_session_id: &str) -> Option<ChatTurnSettings> {
    state.turn_settings.report(chat_session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::agent_backends::{
        resolve_backend_request_defaults, resolve_backend_runtime,
    };
    use claudette::agent::AgentSettings;
    use claudette::chat::{RequestedFlags, SessionFlags, persistent_session_flags_drifted};
    use claudette::db::Database;
    use claudette::permissions::tools_for_level;

    fn state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path).unwrap();
        // A different global default, so a send that names no model would
        // visibly move the session off the one it runs on.
        db.set_app_setting("default_model", "opus").unwrap();
        drop(db);
        let registry = claudette::plugin_runtime::PluginRegistry::discover(dir.path());
        let state = AppState::new(db_path, dir.path().join("worktrees"), registry);
        (dir, state)
    }

    /// The settings `send_chat_message` builds from its `backend_id`,
    /// `model` and `plan_mode` params: the same two resolvers, in the same
    /// order, and `plan_mode.unwrap_or(false)` (`send.rs`).
    async fn resolve(
        state: &AppState,
        backend_id: Option<&str>,
        model: Option<&str>,
        plan_mode: Option<bool>,
    ) -> AgentSettings {
        let db = Database::open(&state.db_path).unwrap();
        let (backend_id, model) = resolve_backend_request_defaults(&db, backend_id, model).unwrap();
        let backend_runtime =
            resolve_backend_runtime(state, backend_id.as_deref(), model.as_deref())
                .await
                .unwrap();
        AgentSettings {
            model,
            plan_mode: plan_mode.unwrap_or(false),
            backend_runtime,
            ..Default::default()
        }
    }

    /// The drift check `send_chat_message` runs against the process the
    /// first turn spawned (same level, no other flag changed).
    fn drifted(spawned: &AgentSettings, next: &AgentSettings) -> bool {
        let tools = tools_for_level("full");
        persistent_session_flags_drifted(
            SessionFlags {
                plan_mode: spawned.plan_mode,
                allowed_tools: &tools,
                exited_plan: false,
                fast_mode: false,
                disable_1m_context: false,
                backend_hash: &spawned.backend_runtime.hash,
                additional_dirs: &[],
            },
            RequestedFlags {
                plan_mode: next.plan_mode,
                allowed_tools: &tools,
                fast_mode: false,
                disable_1m_context: false,
                backend_hash: &next.backend_runtime.hash,
                additional_dirs: &[],
            },
        )
    }

    /// A session in plan mode on Haiku (sent from the desktop). The phone
    /// reads the snapshot's `turn_settings` and sends them back with a plain
    /// message: the turn runs in plan mode on Haiku and the process is kept.
    #[tokio::test]
    async fn a_phone_message_sent_with_the_reported_settings_keeps_plan_mode_and_model() {
        let (_dir, state) = state();
        let desktop = resolve(&state, Some("anthropic"), Some("haiku"), Some(true)).await;
        record(&state, "c1", &desktop);

        let reported = serde_json::to_value(report(&state, "c1")).unwrap();
        assert_eq!(
            reported,
            serde_json::json!({"plan_mode": true, "model": "haiku", "backend_id": "anthropic"})
        );

        // The phone's params, from the reported values.
        let phone = resolve(
            &state,
            reported["backend_id"].as_str(),
            reported["model"].as_str(),
            reported["plan_mode"].as_bool(),
        )
        .await;
        assert!(phone.plan_mode);
        assert_eq!(phone.model.as_deref(), Some("haiku"));
        assert!(!drifted(&desktop, &phone));

        // Without them (an older phone, or a host that reports nothing) the
        // same message leaves plan mode on the default model.
        let bare = resolve(&state, None, None, None).await;
        assert!(!bare.plan_mode);
        assert_eq!(bare.model.as_deref(), Some("opus"));
        assert!(drifted(&desktop, &bare));
    }

    /// An approved plan is reported as plan mode off, so the phone's next
    /// message is not sent in plan mode.
    #[tokio::test]
    async fn an_approved_plan_is_reported_as_plan_mode_off() {
        use crate::commands::chat::interaction::submit_approval_response_core;
        use crate::state::PendingPermission;

        let (_dir, state) = state();
        let desktop = resolve(&state, Some("anthropic"), Some("haiku"), Some(true)).await;
        record(&state, "c1", &desktop);
        {
            // A Codex plan card: approvable without a live process.
            let mut session = crate::commands::chat::interaction::tests::test_session("c1");
            session.pending_permissions.insert(
                "plan-1".into(),
                PendingPermission {
                    child_owned: false,
                    request_id: "synthetic-codex-plan-plan-1".into(),
                    tool_name: "ExitPlanMode".into(),
                    original_input: serde_json::json!({"codexSyntheticPlan": true}),
                },
            );
            state.agents.write().await.insert("c1".into(), session);
        }

        submit_approval_response_core(None, &state, "c1", "plan-1", true, None, None, false)
            .await
            .unwrap();

        let reported = report(&state, "c1").unwrap();
        assert_eq!(reported.plan_mode, Some(false));
        assert_eq!(reported.model, Some(Some("haiku".into())));
    }

    /// The two wiring points no unit test reaches (both need a running app):
    /// `send_chat_message` records the settings it resolved before the drift
    /// check, and `get_chat_snapshot` reports them.
    #[test]
    fn the_send_path_records_and_the_snapshot_reports() {
        let send = include_str!("send.rs");
        let built = send.find("let agent_settings = AgentSettings {").unwrap();
        let recorded = send
            .find("super::turn_settings::record(state.inner(), &chat_session_id, &agent_settings);")
            .unwrap();
        let drift = send[built..]
            .find("persistent_session_flags_drifted(")
            .unwrap()
            + built;
        assert!(built < recorded && recorded < drift);

        let ipc = include_str!("../../ipc.rs");
        let handler = &ipc[ipc.find("async fn handle_get_chat_snapshot(").unwrap()..];
        let handler = &handler[..handler.find("\n}\n").unwrap()];
        assert!(
            handler.contains(
                "crate::commands::chat::turn_settings::report(&state, &chat_session_id);"
            )
        );

        // A desktop toolbar choice (an `app_settings` write or delete) too.
        let settings = include_str!("../settings.rs");
        let body = |name: &str| {
            let from = &settings[settings.find(name).unwrap()..];
            &from[..from.find("\n}\n").unwrap()]
        };
        // Both writers, the command's and Claudette Chat's, share the effects.
        for writer in ["fn set_app_setting(", "fn set_app_setting_inner("] {
            assert!(body(writer).contains("apply_app_setting_side_effects(key, value, "));
        }
        assert!(
            body("fn apply_app_setting_side_effects(")
                .contains("state.turn_settings.setting_changed(&key, Some(&value));")
        );
        let delete = &settings[settings.find("pub async fn delete_app_setting(").unwrap()..];
        assert!(
            delete[..delete.find("\n}\n").unwrap()]
                .contains("state.turn_settings.setting_changed(&key, None);")
        );
    }

    /// A denied plan keeps plan mode on: the agent revises and stays read-only.
    #[tokio::test]
    async fn a_denied_plan_keeps_plan_mode_on() {
        use crate::commands::chat::interaction::submit_approval_response_core;
        use crate::state::PendingPermission;

        let (_dir, state) = state();
        let desktop = resolve(&state, Some("anthropic"), Some("haiku"), Some(true)).await;
        record(&state, "c1", &desktop);
        {
            let mut session = crate::commands::chat::interaction::tests::test_session("c1");
            session.pending_permissions.insert(
                "plan-1".into(),
                PendingPermission {
                    child_owned: false,
                    request_id: "synthetic-codex-plan-plan-1".into(),
                    tool_name: "ExitPlanMode".into(),
                    original_input: serde_json::json!({"codexSyntheticPlan": true}),
                },
            );
            state.agents.write().await.insert("c1".into(), session);
        }

        submit_approval_response_core(None, &state, "c1", "plan-1", false, None, None, false)
            .await
            .unwrap();

        assert_eq!(report(&state, "c1").unwrap().plan_mode, Some(true));
    }
}
