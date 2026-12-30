//! The desktop's side of `claudette::remote_work`: whose a prompt or a
//! routine is that this app sends or writes itself. What a remote call
//! prompts directly is recorded by the transport
//! (`claudette_server::host::dispatch_attributed`).

use std::path::Path;

use claudette::db::Database;
use claudette::remote_work::{ChatStart, PromptBy, StartedBy};
use claudette::scheduling::ScheduledTask;

use super::factory::host::Host;
use super::factory::orchestrator::{self, OrchestratorError, codes};
use super::factory::started_by::{is_the_local_owner, started_by};

/// This program in `remote_work`.
pub(crate) const HOST: &str = "app";

/// Before a message goes to a chat: when the owner at this machine sends
/// it, the chat becomes theirs, so that nobody's removal stops it. Call it
/// before any lock of the send, and `finish(true)` once the message is
/// saved. `None` for every other message.
pub(crate) async fn owner_prompt(
    db_path: &Path,
    chat_session_id: &str,
    sent_by_the_app: bool,
) -> Result<Option<ChatStart>, String> {
    if sent_by_the_app || !is_the_local_owner() {
        return Ok(None);
    }
    ChatStart::begin(db_path, HOST, chat_session_id, PromptBy::Owner)
        .await
        .map(Some)
}

/// Send a prompt that the app makes on behalf of `by`.
pub(crate) async fn send_for(
    db_path: &Path,
    chat_session_id: &str,
    by: PromptBy,
    send: impl Future<Output = Result<(), String>>,
) -> Result<(), String> {
    let start = ChatStart::begin(db_path, HOST, chat_session_id, by).await?;
    let sent = send.await;
    start.finish(sent.is_ok());
    sent
}

/// Resume a factory run for whoever asks for it now. It can go on in the
/// chat of the run before it, which is then the owner's when they (or a
/// paired Owner) resume it, as after a prompt of theirs. The new run itself
/// is recorded by the transport.
pub(crate) async fn resume_run(
    host: &Host,
    input: orchestrator::ResumeRunInput,
) -> orchestrator::OrchResult<orchestrator::SpawnedRun> {
    let failed = |e: String| OrchestratorError::new(codes::SEND_FAILED, e);
    let by = match started_by().map_err(failed)? {
        StartedBy::Remote(starts) if !starts.takes_over => None,
        StartedBy::Agent { .. } => None,
        by => Some(PromptBy::from(by)),
    };
    let chat = Database::open(host.db_path())
        .and_then(|db| db.run_chat(&input.run_id))
        .map_err(|e| failed(e.to_string()))?;
    let start = match (by, &chat) {
        (Some(by), Some(chat)) => Some(
            ChatStart::begin(host.db_path(), HOST, chat, by)
                .await
                .map_err(failed)?,
        ),
        _ => None,
    };
    let resumed = orchestrator::resume_run_with(host, input).await;
    if let Some(start) = start {
        // A fresh session leaves the old chat whose it was.
        let goes_on = |run: &orchestrator::SpawnedRun| Some(&run.chat_session_id) == chat.as_ref();
        start.finish(resumed.as_ref().is_ok_and(goes_on));
    }
    resumed
}

/// Who a routine's prompt is sent for: whoever's the routine is, or whoever
/// pressed "Run now".
pub(crate) fn fired_for(task: &ScheduledTask, by_the_scheduler: bool) -> Result<PromptBy, String> {
    let routine = PromptBy::Routine(task.id.clone());
    if by_the_scheduler {
        return Ok(routine);
    }
    Ok(match started_by()? {
        StartedBy::Agent { .. } => routine,
        by => by.into(),
    })
}

/// Create, edit or resume a routine for whoever asks for it now.
pub(crate) fn schedule(
    db: &Database,
    existing: Option<&str>,
    write: impl FnOnce(&Database) -> Result<ScheduledTask, String>,
) -> Result<ScheduledTask, String> {
    db.schedule_by(HOST, &started_by()?, existing, write)
}

/// A routine the agent of `chat_session_id` sets up is its prompters'.
pub(crate) fn schedule_for_agent(
    db: &Database,
    chat_session_id: &str,
    write: impl FnOnce(&Database) -> Result<ScheduledTask, String>,
) -> Result<ScheduledTask, String> {
    let by = StartedBy::Agent {
        chat_session_id: Some(chat_session_id.to_string()),
    };
    db.schedule_by(HOST, &by, None, write)
}

/// Stop what removed people started, from launch on.
pub(crate) fn start(app: &tauri::AppHandle) {
    #[cfg(feature = "server")]
    {
        let host = crate::remote_host::TauriRpcHost::without_events(app.clone());
        let config = claudette_server::default_config_path();
        let mut remover = claudette_server::remote_work::Remover::new(host, config);
        // Now: the scheduler starts next, and a routine of somebody removed
        // while the app was closed must not fire.
        remover.read_access();
        tauri::async_runtime::spawn(remover.run());
    }
    #[cfg(not(feature = "server"))]
    let _ = app;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use claudette::factory::starter::{PersonKey, Starter};
    use claudette::remote_access::scope::Scope;
    use claudette::remote_access::{CallerContext, Role};
    use claudette::remote_work::Starts;
    use claudette::scheduling::ScheduledTaskKind;
    use serde_json::json;

    use super::*;
    use crate::commands::factory::orchestrator::{as_ipc_caller, as_remote_caller, not_the_owner};

    fn kim() -> CallerContext {
        CallerContext::relay_session("s", "l", Role::Owner, Arc::new(Scope::Machine), "d", "kim")
            .with_account_identity("fp", None, false)
            .with_relay_origin(Some("https://relay.example.com".into()))
    }

    fn kim_starts() -> Starts {
        Starts {
            starter: Starter::Person(PersonKey {
                relay_origin: "https://relay.example.com".into(),
                account_id: "kim".into(),
                account_fingerprint: "fp".into(),
            }),
            takes_over: false,
        }
    }

    fn task() -> ScheduledTask {
        serde_json::from_value(json!({
            "id": "t", "chat_session_id": "c", "workspace_id": null, "repository_id": "r",
            "create_new_session": false, "create_new_workspace": false,
            "kind": ScheduledTaskKind::Wakeup, "name": null, "prompt": "p", "reason": null,
            "fire_at": null, "cron_expr": null, "recurring": false, "enabled": true,
            "created_at": "0", "updated_at": "0", "last_fired_at": null, "next_fire_at": null,
            "failure_count": 0, "last_failed_at": null, "last_error": null,
            "disabled_reason": null, "backend_id": null, "model": null,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn a_start_is_whoevers_call_it_runs_under() {
        let agent = |chat: Option<&str>| StartedBy::Agent {
            chat_session_id: chat.map(String::from),
        };
        assert_eq!(started_by(), Ok(StartedBy::Owner));
        assert!(is_the_local_owner());
        let from_a_shell = json!({"caller_session_id": "c"});
        as_ipc_caller(&from_a_shell, async {
            assert_eq!(started_by(), Ok(agent(Some("c"))));
            assert!(!is_the_local_owner());
        })
        .await;
        not_the_owner(async { assert_eq!(started_by(), Ok(agent(None))) }).await;
        // A remote caller who says it is an agent is still that person.
        let call = as_ipc_caller(&from_a_shell, async {
            assert_eq!(started_by(), Ok(StartedBy::Remote(kim_starts())));
            assert!(!is_the_local_owner());
        });
        as_remote_caller(&kim(), call).await;
    }

    #[tokio::test]
    async fn run_now_is_the_callers_and_a_due_routine_is_its_owners() {
        let routine = PromptBy::Routine("t".into());
        assert_eq!(fired_for(&task(), true), Ok(routine.clone()));
        assert_eq!(fired_for(&task(), false), Ok(PromptBy::Owner));
        as_remote_caller(&kim(), async {
            let by_kim = PromptBy::Remote(kim_starts());
            assert_eq!(fired_for(&task(), false), Ok(by_kim));
        })
        .await;
        as_ipc_caller(&json!({"caller_session_id": "c"}), async {
            assert_eq!(fired_for(&task(), false), Ok(routine));
        })
        .await;
    }

    /// The owner's message takes the chat over before the send takes any
    /// lock (a stop holds the chat's lock and then waits for those), and
    /// only once it is saved.
    #[test]
    fn the_owners_sends_take_the_chat_over() {
        let send = include_str!("chat/send.rs");
        for (name, lock) in [
            (
                "pub async fn send_chat_message(",
                "session_startup.acquire(",
            ),
            ("pub async fn steer_queued_chat_message(", "begin_turn("),
        ] {
            let body = &send[send.find(name).unwrap()..];
            let at = |what: &str| body.find(what).unwrap_or_else(|| panic!("{name} {what}"));
            assert!(at("remote_work::owner_prompt(") < at(lock), "{name}");
            assert!(
                at("persist_user_send(&db") < at("take_over.finish(true)"),
                "{name}"
            );
        }
    }
}
