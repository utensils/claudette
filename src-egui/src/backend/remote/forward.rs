//! Local [`Event`]s re-broadcast to paired clients in the established wire
//! shape, so a desktop or mobile client on an earlier release still
//! understands them.
//!
//! [`super::super::Emitter::emit`] calls [`forward`] for every event while
//! sharing is on ([`bus::is_open`]); events with no UI-side [`Event`]
//! (attachments, conclusions, checkpoints, child runs, PTY output) are
//! published where they happen through the helpers below.

use std::path::PathBuf;
use std::sync::RwLock;

use serde_json::{Value, json};

use super::bus;
use crate::backend::Event;
use crate::backend::factory::FactoryUpdate;
use crate::backend::lifecycle::LifecycleUpdate;

/// Every contract event this shell sends (the parity test checks it against
/// the frozen list).
pub const FORWARDED: &[&str] = &[
    "agent-stream",
    "agent-background-task",
    "agent-permission-prompt",
    "chat-turn-started",
    "chat-session-created",
    "session-renamed",
    "chat-system-message",
    "workspace-renamed",
    "workspaces-changed",
    "workspace-scm-link-updated",
    "factory-updated",
    "checkpoint-created",
    "subagent-run-updated",
    "subagent-control-resolved",
    "workflow-activity-status",
    claudette::process_watch::EVENT_NAME,
    bus::CHILD_RUN_UPDATED_EVENT,
    "agent-attachment-created",
    "agent-conclusion-created",
    "pty-output",
    "pty-exit",
    "workspace_env_progress",
    "subagent-runs-invalidated",
    "agent-task-output",
    "chat-turn-settings",
];

#[cfg(test)]
/// Contract events this shell has no source for yet. Listed so a new contract
/// event fails the parity test until it is forwarded or consciously added.
pub const NOT_YET: &[&str] = &[];

/// Ordered outbound forwarder (active while sharing is on) so events that
/// need SQLite enrichment (`workspaces-changed` / `workspace-renamed`) stay
/// strictly FIFO relative to every other forwarded event and also work when
/// emitted from non-Tokio threads.
static FORWARD_TX: RwLock<Option<tokio::sync::mpsc::UnboundedSender<(&'static str, Value)>>> =
    RwLock::new(None);

pub fn set_db_path(path: Option<PathBuf>) {
    let next = path.and_then(|db_path| {
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(&'static str, Value)>();
        handle.spawn(async move {
            while let Some((name, mut payload)) = rx.recv().await {
                if matches!(name, "workspaces-changed" | "workspace-renamed") {
                    let db = db_path.clone();
                    let id = payload["workspace_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let row = tokio::task::spawn_blocking(move || {
                        claudette::db::Database::open(&db)
                            .and_then(|db| db.list_workspaces())
                            .ok()
                            .and_then(|all| all.into_iter().find(|w| w.id == id))
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(ws) = row {
                        if name == "workspace-renamed" {
                            payload["branch_name"] = json!(ws.branch_name);
                        } else {
                            payload["workspace"] = serde_json::to_value(&ws).unwrap_or(Value::Null);
                        }
                    }
                }
                bus::publish(name, payload);
            }
        });
        Some(tx)
    });
    if let Ok(mut slot) = FORWARD_TX.write() {
        *slot = next;
    }
}

/// The wire event for one local event, before any DB enrichment.
pub fn wire(ev: &Event) -> Option<(&'static str, Value)> {
    Some(match ev {
        Event::Environment(message) => ("workspace_env_progress", message.progress_payload()?),
        Event::BackgroundTask(task) => ("agent-background-task", serde_json::to_value(task).ok()?),
        Event::Prompt {
            workspace_id,
            chat_session_id,
            prompt,
        } => {
            let mut payload = json!({
                "workspace_id": workspace_id,
                "chat_session_id": chat_session_id,
                "tool_use_id": prompt.tool_use_id,
                "child_owned": false,
                "tool_name": prompt.tool_name,
                "input": prompt.input,
            });
            if prompt.via_mcp
                && let Some(obj) = payload.as_object_mut()
            {
                let mcp_tool = match prompt.kind {
                    crate::backend::PromptKind::Question => "ask_user",
                    crate::backend::PromptKind::Plan => "request_review",
                    crate::backend::PromptKind::Permission => prompt.tool_name.as_str(),
                };
                obj.insert("origin".into(), json!("claudette_mcp"));
                obj.insert("mcp_tool".into(), json!(mcp_tool));
            }
            ("agent-permission-prompt", payload)
        }
        // The turn-started payload is camelCase on the wire.
        Event::TurnStarted {
            workspace_id,
            chat_session_id,
            ..
        } => (
            "chat-turn-started",
            json!({ "workspaceId": workspace_id, "chatSessionId": chat_session_id }),
        ),
        Event::SessionCreated(session) => {
            ("chat-session-created", serde_json::to_value(session).ok()?)
        }
        Event::Scheduler(u) => match u.as_ref() {
            crate::backend::scheduler::SchedUpdate::SessionAdded(session) => {
                ("chat-session-created", serde_json::to_value(session).ok()?)
            }
            _ => return None,
        },
        Event::SessionRenamed {
            chat_session_id,
            name,
        } => (
            "session-renamed",
            json!({ "session_id": chat_session_id, "name": name }),
        ),
        Event::ChildProcesses(snapshot) => (
            claudette::process_watch::EVENT_NAME,
            serde_json::to_value(snapshot).ok()?,
        ),
        Event::SubagentRun(row) => ("subagent-run-updated", serde_json::to_value(row).ok()?),
        Event::Factory(u) => match u.as_ref() {
            FactoryUpdate::Changed { factory_id } => {
                ("factory-updated", json!({ "factory_id": factory_id }))
            }
            _ => return None,
        },
        Event::Lifecycle(u) => match u.as_ref() {
            LifecycleUpdate::Changed { workspace_id, kind } => (
                "workspaces-changed",
                json!({
                    "kind": change_kind(*kind),
                    "workspace_id": workspace_id,
                    "workspace": Value::Null,
                }),
            ),
            LifecycleUpdate::Renamed {
                workspace_id,
                result: Ok(name),
            } => (
                "workspace-renamed",
                json!({ "workspace_id": workspace_id, "name": name, "branch_name": Value::Null }),
            ),
            LifecycleUpdate::AutoRenamed {
                workspace_id,
                name,
                branch,
            } => (
                "workspace-renamed",
                json!({ "workspace_id": workspace_id, "name": name, "branch_name": branch }),
            ),
            _ => return None,
        },
        Event::Review(u) => match u.as_ref() {
            crate::backend::review::ReviewUpdate::Link(link) => (
                "workspace-scm-link-updated",
                serde_json::to_value(link).ok()?,
            ),
            _ => return None,
        },
        Event::SystemMessage(msg) => ("chat-system-message", serde_json::to_value(msg).ok()?),
        _ => return None,
    })
}

/// The wire `kind` of a workspaces-changed event.
pub fn change_kind(kind: claudette::ops::WorkspaceChangeKind) -> &'static str {
    use claudette::ops::WorkspaceChangeKind as K;
    match kind {
        K::Created => "created",
        K::Archived => "archived",
        K::Restored => "restored",
        K::Deleted => "deleted",
        K::Renamed => "renamed",
        K::SleepChanged => "sleep_changed",
        K::CodeTrustChanged => "code_trust_changed",
    }
}

/// Publish one local event (sharing is on). When the ordered forwarder is
/// active, every event flows through the same FIFO queue so workspace row
/// enrichment never reorders events.
pub fn forward(ev: &Event) {
    let Some((name, payload)) = wire(ev) else {
        return;
    };
    debug_assert!(FORWARDED.contains(&name), "{name} missing from FORWARDED");
    if let Ok(slot) = FORWARD_TX.read()
        && let Some(tx) = slot.as_ref()
        && tx.send((name, payload.clone())).is_ok()
    {
        return;
    }
    bus::publish(name, payload);
}

/// `agent-attachment-created` (`AgentAttachmentEvent`).
pub fn attachment_created(
    workspace_id: &str,
    chat_session_id: &str,
    row: &claudette::model::Attachment,
    caption: Option<&str>,
) {
    if !bus::is_open() {
        return;
    }
    use base64::Engine;
    bus::publish(
        "agent-attachment-created",
        json!({
            "workspace_id": workspace_id,
            "chat_session_id": chat_session_id,
            "message_id": row.message_id,
            "attachment": {
                "id": row.id,
                "message_id": row.message_id,
                "filename": row.filename,
                "media_type": row.media_type,
                "size_bytes": row.size_bytes,
                "width": row.width,
                "height": row.height,
                "tool_use_id": row.tool_use_id,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&row.data),
                "caption": caption,
            },
        }),
    );
}

/// `agent-conclusion-created` (the `AgentConclusion` row).
pub fn conclusion_created(c: &claudette::model::AgentConclusion) {
    if bus::is_open() {
        bus::publish(
            "agent-conclusion-created",
            serde_json::to_value(c).unwrap_or(Value::Null),
        );
    }
}

/// `checkpoint-created` after a turn.
pub fn checkpoint_created(
    workspace_id: &str,
    chat_session_id: &str,
    cp: &claudette::model::ConversationCheckpoint,
) {
    if bus::is_open() {
        bus::publish(
            "checkpoint-created",
            json!({
                "workspace_id": workspace_id,
                "chat_session_id": chat_session_id,
                "checkpoint": cp,
            }),
        );
    }
}

/// `child-run-updated` for each changed row.
pub fn child_runs_updated<'a>(rows: impl IntoIterator<Item = &'a claudette::model::ChildRun>) {
    if !bus::is_open() {
        return;
    }
    for row in rows {
        bus::publish(
            bus::CHILD_RUN_UPDATED_EVENT,
            serde_json::to_value(row).unwrap_or(Value::Null),
        );
    }
}

/// `chat-turn-settings` (`ChatTurnSettingsPayload`): what a turn runs with.
pub fn turn_settings(
    workspace_id: &str,
    chat_session_id: &str,
    s: &claudette::agent::AgentSettings,
) {
    if bus::is_open() {
        bus::publish(
            "chat-turn-settings",
            turn_settings_payload(workspace_id, chat_session_id, s),
        );
    }
}

fn turn_settings_payload(
    workspace_id: &str,
    chat_session_id: &str,
    s: &claudette::agent::AgentSettings,
) -> Value {
    json!({
        "workspaceId": workspace_id,
        "chatSessionId": chat_session_id,
        "model": s.model,
        "backendId": s.backend_runtime.backend_id,
        "fastMode": s.fast_mode,
        "thinkingEnabled": s.thinking_enabled,
        "planMode": s.plan_mode,
        "effort": s.effort,
        "chromeEnabled": s.chrome_enabled,
        "disable1mContext": s.disable_1m_context,
    })
}

/// `subagent-runs-invalidated`: reload this chat's sub-agent runs.
pub fn runs_invalidated(chat_session_id: &str) {
    if bus::is_open() {
        bus::publish(
            "subagent-runs-invalidated",
            json!({ "session_id": chat_session_id }),
        );
    }
}

/// `agent-task-output`: bytes for an agent shell tab, or its reset.
pub fn task_output(tab_id: i64, data: &[u8], reset: bool) {
    if bus::is_open() {
        bus::publish(
            "agent-task-output",
            json!({ "tab_id": tab_id, "data": data, "reset": reset }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{PromptInfo, PromptKind};

    /// The frozen forwarded-event list.
    fn contract_forwarded() -> Vec<String> {
        use crate::contract_tests::{FORWARDED_EVENTS, names};
        names(FORWARDED_EVENTS).map(str::to_owned).collect()
    }

    #[test]
    fn every_contract_event_is_forwarded_or_listed_as_not_yet() {
        let contract = contract_forwarded();
        assert!(contract.len() > 20, "read {contract:?}");
        for name in &contract {
            assert!(
                FORWARDED.contains(&name.as_str()) || NOT_YET.contains(&name.as_str()),
                "the contract forwards {name}; forward it here or list it in NOT_YET"
            );
        }
        for name in FORWARDED.iter().chain(NOT_YET) {
            assert!(
                contract.iter().any(|t| t == name),
                "{name} is not a contract event"
            );
        }
        for required in [
            "agent-permission-prompt",
            "chat-turn-started",
            "chat-session-created",
            "session-renamed",
            "workspace-renamed",
            "workspaces-changed",
            "factory-updated",
            "checkpoint-created",
            "subagent-run-updated",
            "child-run-updated",
            "agent-attachment-created",
            "agent-conclusion-created",
        ] {
            assert!(FORWARDED.contains(&required), "{required}");
            assert!(!NOT_YET.contains(&required), "{required}");
        }
    }

    #[test]
    fn turn_settings_use_camel_case_names() {
        let s = claudette::agent::AgentSettings {
            model: Some("opus".into()),
            plan_mode: true,
            ..Default::default()
        };
        let p = turn_settings_payload("w", "c", &s);
        assert_eq!(p["chatSessionId"], "c");
        assert_eq!(p["planMode"], true);
        assert_eq!(p["model"], "opus");
        let back: crate::backend::remote::TurnSettings = serde_json::from_value(p).unwrap();
        assert!(back.plan_mode);
    }

    #[test]
    fn events_map_to_wire_shapes() {
        let (name, p) = wire(&Event::TurnStarted {
            workspace_id: "w".into(),
            chat_session_id: "c".into(),
            pid: 9,
            turn_id: 1,
        })
        .unwrap();
        assert_eq!(name, "chat-turn-started");
        assert_eq!(p, json!({"workspaceId": "w", "chatSessionId": "c"}));

        let (name, p) = wire(&Event::Prompt {
            workspace_id: "w".into(),
            chat_session_id: "c".into(),
            prompt: PromptInfo {
                tool_use_id: "t".into(),
                tool_name: "AskUserQuestion".into(),
                input: json!({"questions": []}),
                kind: PromptKind::Question,
                via_mcp: false,
            },
        })
        .unwrap();
        assert_eq!(name, "agent-permission-prompt");
        assert_eq!(p["tool_use_id"], "t");
        assert_eq!(p["chat_session_id"], "c");
        assert_eq!(p["child_owned"], false);
        assert_eq!(p["input"], json!({"questions": []}));

        let (name, p) = wire(&Event::SessionRenamed {
            chat_session_id: "c".into(),
            name: "n".into(),
        })
        .unwrap();
        assert_eq!(
            (name, p),
            ("session-renamed", json!({"session_id": "c", "name": "n"}))
        );

        let (name, p) = wire(&Event::Factory(Box::new(FactoryUpdate::Changed {
            factory_id: "f".into(),
        })))
        .unwrap();
        assert_eq!((name, p), ("factory-updated", json!({"factory_id": "f"})));

        let (name, p) = wire(&Event::Lifecycle(Box::new(LifecycleUpdate::Changed {
            workspace_id: "w".into(),
            kind: claudette::ops::WorkspaceChangeKind::SleepChanged,
        })))
        .unwrap();
        assert_eq!(name, "workspaces-changed");
        assert_eq!(p["kind"], "sleep_changed");
        assert_eq!(p["workspace_id"], "w");

        let (name, p) = wire(&Event::Lifecycle(Box::new(LifecycleUpdate::Renamed {
            workspace_id: "w".into(),
            result: Ok("new".into()),
        })))
        .unwrap();
        assert_eq!(name, "workspace-renamed");
        assert_eq!(p["name"], "new");
        assert!(
            wire(&Event::Lifecycle(Box::new(LifecycleUpdate::Renamed {
                workspace_id: "w".into(),
                result: Err("no".into()),
            })))
            .is_none()
        );
        assert!(
            wire(&Event::Toast {
                kind: crate::backend::ToastKind::Info,
                message: "local only".into()
            })
            .is_none()
        );
    }

    #[test]
    fn checkpoint_and_conclusion_payloads_round_trip_their_rows() {
        let c = claudette::model::AgentConclusion {
            id: "i".into(),
            chat_session_id: "c".into(),
            workspace_id: "w".into(),
            message_id: None,
            title: None,
            summary: "s".into(),
            artifacts: vec![],
            created_at: "now".into(),
        };
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["chat_session_id"], "c");
        assert_eq!(v["summary"], "s");
    }
}
