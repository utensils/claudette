//! The desktop's side of `claudette::remote_work`: whose a prompt or a
//! routine is that this app sends or writes itself. What a remote call
//! prompts directly is recorded by the transport
//! (`claudette_server::host::dispatch_attributed`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use claudette::db::Database;
use claudette::remote_work::{ChatStart, PromptBy, StartedBy, chat_lock};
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
    let sent = start.deliver(send).await;
    start.finish(sent.is_ok());
    sent
}

/// A message to the chat is saved next: whose the chat is follows the order
/// of its messages. `take_over` is that of [`owner_prompt`]. Call it under
/// the lock that orders the chat's sends. `Err`: it must not be sent.
pub(crate) fn saving(
    db: &Database,
    chat_session_id: &str,
    take_over: Option<&ChatStart>,
) -> Result<(), String> {
    if let Some(take_over) = take_over {
        take_over.saving(db)?;
    }
    claudette::remote_work::saving(db, chat_session_id)
}

/// How often the agent of each chat was ended by a removal.
static ENDED: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

fn ended() -> MutexGuard<'static, HashMap<String, u64>> {
    ENDED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// End the chat's agent after a removal, with what it left running. Nothing
/// that listened to it wakes it again ([`Listener`]). `Err` when a process of
/// it still runs.
pub(crate) async fn end_agent(app: &tauri::AppHandle, chat_session_id: &str) -> Result<(), String> {
    forget_listeners(chat_session_id);
    super::chat::background_stop::end_all(app, chat_session_id).await
}

fn forget_listeners(chat_session_id: &str) {
    *ended().entry(chat_session_id.to_string()).or_default() += 1;
}

/// Something an agent set up that prompts its chat again later. It has no
/// starter of its own, so it ends with the agent when somebody's removal
/// ends that.
pub(crate) struct Listener {
    chat: String,
    ended: u64,
}

impl Listener {
    pub(crate) fn new(chat_session_id: &str) -> Self {
        Self {
            chat: chat_session_id.to_string(),
            ended: ended().get(chat_session_id).copied().unwrap_or_default(),
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        Self::new(&self.chat).ended != self.ended
    }

    /// Prompt the chat, unless that is over. A removal's stop waits for the
    /// prompt, and then ends the agent it woke.
    pub(crate) async fn prompt(
        &self,
        send: impl Future<Output = Result<(), String>>,
    ) -> Result<(), String> {
        let _not_stopped_meanwhile = chat_lock(&self.chat).read_owned().await;
        match self.is_over() {
            true => Ok(()),
            false => send.await,
        }
    }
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
        remover.read_access_at_start();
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
            // Whose the chat is follows the order of its messages.
            assert!(at(lock) < at("remote_work::saving(&db"), "{name}");
            assert!(
                at("remote_work::saving(&db") < at("persist_user_send(&db"),
                "{name}"
            );
            assert!(
                at("persist_user_send(&db") < at("take_over.finish(true)"),
                "{name}"
            );
        }
    }

    /// The owner's own message, and the prompt of whoever the app sends for.
    #[tokio::test]
    async fn a_saved_message_decides_whose_the_chat_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = Database::open(&path).unwrap();
        let phone = Starter::PairedDevice {
            session_id: "phone".into(),
        };
        let kept = || !db.chat_rows("c").unwrap().is_empty();
        let theirs = PromptBy::Remote(Starts {
            starter: phone.clone(),
            takes_over: false,
        });
        assert!(db.begin_remote_chat(HOST, "c", &phone).unwrap());
        let owners = owner_prompt(&path, "c", false).await.unwrap().unwrap();
        saving(&db, "c", Some(&owners)).unwrap();
        // One that is started after the owner's was saved stays.
        assert!(db.begin_remote_chat(HOST, "c", &phone).unwrap());
        owners.finish(true);
        assert!(kept());
        db.take_over_chat("c").unwrap();

        let send = async {
            // The owner's was saved while this one waited.
            db.take_over_chat("c").unwrap();
            saving(&db, "another", None)?;
            assert!(!kept());
            saving(&db, "c", None)
        };
        send_for(&path, "c", theirs, send).await.unwrap();
        assert!(kept());
    }

    /// Whatever listened to an agent that a removal ended is over, one that
    /// starts after it is not, and neither is another chat's.
    #[tokio::test]
    async fn a_listener_does_not_wake_an_agent_that_a_removal_ended() {
        let (theirs, others) = (Listener::new("ended"), Listener::new("goes on"));
        let prompt = async |listener: &Listener| {
            let sent = std::cell::Cell::new(false);
            let send = async {
                sent.set(true);
                Ok(())
            };
            listener.prompt(send).await.unwrap();
            sent.get()
        };
        assert!(prompt(&theirs).await);
        // It waits for the stop, and then sees that the agent was ended.
        let lock = chat_lock("ended");
        let stopping = lock.write().await;
        let stop = async {
            tokio::task::yield_now().await;
            forget_listeners("ended");
            drop(stopping);
        };
        assert!(!tokio::join!(prompt(&theirs), stop).0);
        assert!(theirs.is_over() && !others.is_over());
        assert!(prompt(&others).await && prompt(&Listener::new("ended")).await);

        let end = include_str!("remote_work.rs");
        let end = &end[end.find("pub(crate) async fn end_agent(").unwrap()..];
        let forget = end.find("forget_listeners(chat_session_id)").unwrap();
        assert!(forget < end.find("background_stop::end_all(").unwrap());
        let sink = include_str!("../agent_mcp_sink.rs");
        let tailer = &sink[sink.find("fn spawn_monitor_tailer(").unwrap()..];
        let at = |what: &str| tailer.find(what).unwrap_or_else(|| panic!("{what}"));
        assert!(at("Listener::new(&chat_session_id)") < at("tokio::spawn("));
        assert!(at("dispatch_prompt_to_session(") < at("listener.prompt(send).await"));
        let host = include_str!("../remote_host.rs");
        let ends = &host[host.find("async fn end_agent(").unwrap()..];
        assert!(ends[..200].contains("remote_work::end_agent(&self.app, chat_session_id)"));
        let starting = &host[host.find("async fn is_starting_agent(").unwrap()..];
        assert!(starting[..200].contains("workflow::is_sending(&self.app, chat_session_id)"));
    }

    /// Every place that writes a routine for somebody says for whom, and
    /// every prompt the app sends for somebody is recorded as theirs. Those
    /// functions need a running app, so this reads them.
    #[test]
    fn routines_and_app_prompts_are_somebodys() {
        let code = |text: &'static str| text.split("#[cfg(test)]\nmod tests").next().unwrap();
        let scheduling = code(include_str!("scheduling.rs"));
        let sink = code(include_str!("../agent_mcp_sink.rs"));
        let body = |source: &'static str, name: &str| {
            let body = &source[source.find(name).unwrap_or_else(|| panic!("{name}"))..];
            &body[..body.find("\n}\n").unwrap()]
        };
        let writes = [
            "db.create_agent_wakeup(",
            "db.create_agent_cron_task(",
            "db.update_agent_scheduled_task(",
            "db.resume_agent_scheduled_task(",
        ];
        for (source, name, by, write) in [
            (
                scheduling,
                "fn schedule_wakeup(",
                "schedule(&db, None, |db| {",
                0,
            ),
            (
                scheduling,
                "fn create_cron_routine(",
                "schedule(&db, None, |db| {",
                1,
            ),
            (
                scheduling,
                "fn update_scheduled_routine(",
                "schedule(&db, Some(&id), |db| {",
                2,
            ),
            (
                scheduling,
                "fn resume_scheduled_routine(",
                "schedule(&db, Some(&task.id), |db| {",
                3,
            ),
            (
                sink,
                "fn schedule_wakeup(",
                "schedule_for_agent(&db, &chat_session_id, |db| {",
                0,
            ),
            (
                sink,
                "fn create_cron(",
                "schedule_for_agent(&db, &chat_session_id, |db| {",
                1,
            ),
        ] {
            let body = body(source, name);
            let (_, inside) = body.split_once(by).unwrap_or_else(|| panic!("{name}"));
            assert!(inside.trim_start().starts_with(writes[write]), "{name}");
        }
        // And nowhere else in these files.
        for (source, places) in [(scheduling, 4), (sink, 2)] {
            let found: usize = writes.iter().map(|w| source.matches(w).count()).sum();
            assert_eq!(found, places);
        }

        let fire = body(scheduling, "async fn dispatch_prompt_to_session_inner(");
        assert!(fire.contains("Some(by) => send_for(&db_path, &chat, by, send).await"));
        let review = code(include_str!("review_workspace.rs"));
        let send = &review[review.find("scheduling::dispatch_prompt_with(").unwrap()..];
        let by = send.find("started_by::started_by()?").unwrap();
        let sent = send.find("remote_work::send_for(&state.db_path, session, by.into(), send)");
        assert!(by < sent.unwrap());
    }
}
