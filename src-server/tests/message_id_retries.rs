//! What a host answers a `message_id` it has seen before, through the real
//! `dispatch_attributed`. A phone that got no reply sends again under the
//! same id and decides from the answer whether its message landed, so the
//! texts here are wire format: phones already released match on them
//! (`src/ui-mobile/src/shell/messageId.test.ts` pins their rule).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use claudette::db::Database;
use claudette::model::{ChatMessage, ChatRole, Repository, Workspace, WorkspaceStatus};
use claudette::ops::photos::{SendOnce, SendOutcome, duplicate_reply, send_once};
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{AuthorizedCall, CallerContext, Role, authorize};
use claudette_server::host::dispatch_attributed;
use claudette_server::ws::{AgentSessionState, QueuedMessage, ServerState};
use claudette_server::{RpcHost, StandaloneHost};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};

const STORED: &str = "UNIQUE constraint failed: chat_messages.id";
const RUNNING: &str = "A send with this message_id is still in progress; retry in a moment";
const REFUSED: &str = "That message id is already in use";

/// How the next send to reach the host goes. The default stores and works.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    FailsBeforeStoring,
    FailsAfterStoring,
    WaitsThenFails,
    WaitsThenStores,
    StoresThenWaits,
}

struct Host {
    db_path: PathBuf,
    script: Mutex<VecDeque<Step>>,
    ran: Mutex<usize>,
    started: Notify,
    go_on: Notify,
    photos: SendOnce,
}

impl Host {
    async fn send(&self, params: &Value) -> Result<(), String> {
        *self.ran.lock().unwrap() += 1;
        let step = self.script.lock().unwrap().pop_front();
        let wait = async {
            self.started.notify_one();
            self.go_on.notified().await;
        };
        match step {
            Some(Step::FailsBeforeStoring) => return Err("The agent could not start".into()),
            Some(Step::WaitsThenFails) => {
                wait.await;
                return Err("The agent could not start".into());
            }
            Some(Step::WaitsThenStores) => {
                wait.await;
                store(&self.db_path, params);
            }
            Some(Step::StoresThenWaits) => {
                store(&self.db_path, params);
                wait.await;
            }
            Some(Step::FailsAfterStoring) => {
                store(&self.db_path, params);
                return Err("The agent could not start".into());
            }
            None => store(&self.db_path, params),
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl RpcHost for Host {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        let p = call.params();
        if call.method() != "send_chat_photos" {
            return self.send(p).await.map(|()| json!({"ok": true}));
        }
        // As the desktop runs a photo send (`mobile_rpc/usage.rs`).
        let (chat, id) = (
            p["chat_session_id"].as_str().unwrap(),
            p["message_id"].as_str().unwrap(),
        );
        send_once(&self.photos, &self.db_path, chat, id, || self.send(p))
            .await
            .map(|sent| match sent {
                SendOutcome::Sent => json!({"ok": true}),
                SendOutcome::AlreadySent => duplicate_reply(),
            })
            .map_err(|e| e.to_string())
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        broadcast::channel(1).1
    }

    async fn session_bypasses_approval(&self, _id: &str) -> Option<bool> {
        Some(false)
    }

    fn db_path(&self) -> Option<PathBuf> {
        Some(self.db_path.clone())
    }
}

fn store(db_path: &Path, params: &Value) {
    let db = Database::open(db_path).unwrap();
    let chat = params["chat_session_id"].as_str().unwrap();
    let workspace_id = db.get_chat_session(chat).unwrap().unwrap().workspace_id;
    db.insert_chat_message(&ChatMessage {
        id: params["message_id"].as_str().unwrap().into(),
        workspace_id,
        chat_session_id: chat.into(),
        role: ChatRole::User,
        content: "hi".into(),
        cost_usd: None,
        duration_ms: None,
        created_at: String::new(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    })
    .unwrap();
}

struct World {
    _dir: tempfile::TempDir,
    host: Arc<Host>,
    chat: String,
    other_chat: String,
}

fn world(script: &[Step]) -> World {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&Repository {
        id: "r".into(),
        path: "/tmp/r".into(),
        name: "r".into(),
        path_slug: "r".into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    })
    .unwrap();
    db.insert_workspace(&Workspace {
        id: "w".into(),
        repository_id: "r".into(),
        name: "w".into(),
        branch_name: "b".into(),
        worktree_path: None,
        status: WorkspaceStatus::Active,
        agent_status: claudette::model::AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    })
    .unwrap();
    World {
        chat: db.default_session_id_for_workspace("w").unwrap().unwrap(),
        other_chat: db.create_chat_session("w").unwrap().id,
        host: Arc::new(Host {
            db_path,
            script: Mutex::new(script.iter().copied().collect()),
            ran: Mutex::new(0),
            started: Notify::new(),
            go_on: Notify::new(),
            photos: SendOnce::new(),
        }),
        _dir: dir,
    }
}

fn phone() -> CallerContext {
    CallerContext::paired_session("pairing-1", "Phone", Role::Owner)
}

/// The same person's device over the relay; each connection is a new session.
fn relayed(session: &str, device: &str) -> CallerContext {
    CallerContext::relay_session(
        session,
        "Kim's phone",
        Role::Owner,
        Arc::new(Scope::Machine),
        device,
        "account-kim",
    )
    .with_account_identity("FP-KIM", Some("Kim".into()), false)
}

/// `Ok` is the reply, `Err` the error's text as it goes on the wire.
async fn send_as(
    host: &Host,
    caller: &CallerContext,
    method: &str,
    chat: &str,
) -> Result<Value, String> {
    let params = json!({"chat_session_id": chat, "message_id": "m1", "content": "hi"});
    let call = authorize(caller, method, params).unwrap();
    dispatch_attributed(host, call).await.map_err(|e| e.message)
}

impl World {
    async fn send(&self, method: &str) -> Result<Value, String> {
        send_as(&self.host, &phone(), method, &self.chat).await
    }

    /// Start a send and return once the host is in the middle of it.
    async fn start(&self, method: &'static str) -> tokio::task::JoinHandle<Result<Value, String>> {
        let (host, chat) = (Arc::clone(&self.host), self.chat.clone());
        let task = tokio::spawn(async move { send_as(&host, &phone(), method, &chat).await });
        self.host.started.notified().await;
        task
    }

    fn ran(&self) -> usize {
        *self.host.ran.lock().unwrap()
    }

    /// Device names of the stored message's author.
    fn author(&self) -> Option<String> {
        let db = Database::open(&self.host.db_path).unwrap();
        let rows = db.message_attributions(&["m1"]).unwrap();
        rows.get("m1").map(|r| r.device_name.clone())
    }
}

const PLAIN: &str = "send_chat_message";
const PHOTOS: &str = "send_chat_photos";

// 1. Stored already, same chat and same sender.

#[tokio::test]
async fn a_retry_of_a_stored_message_gets_the_text_phones_read_as_sent() {
    let w = world(&[]);
    w.send(PLAIN).await.unwrap();
    assert_eq!(w.send(PLAIN).await.unwrap_err(), STORED);
    assert_eq!(w.ran(), 1, "the agent is prompted once");
}

/// Also when the first send is still busy after storing, and when it then
/// failed: the message is in the chat, as before messages had authors.
#[tokio::test]
async fn a_plain_message_counts_as_stored_as_soon_as_it_is() {
    let w = world(&[Step::StoresThenWaits]);
    let first = w.start(PLAIN).await;
    assert_eq!(w.send(PLAIN).await.unwrap_err(), STORED);
    w.host.go_on.notify_one();
    first.await.unwrap().unwrap();

    let w = world(&[Step::FailsAfterStoring]);
    w.send(PLAIN).await.unwrap_err();
    assert_eq!(w.send(PLAIN).await.unwrap_err(), STORED);
    assert_eq!(w.ran(), 1);
}

#[tokio::test]
async fn a_relayed_device_is_the_same_sender_after_it_reconnects() {
    let w = world(&[]);
    let send = |caller: CallerContext| {
        let w = &w;
        async move { send_as(&w.host, &caller, PLAIN, &w.chat).await }
    };
    send(relayed("session-1", "device-1")).await.unwrap();
    let retry = send(relayed("session-2", "device-1")).await;
    assert_eq!(retry.unwrap_err(), STORED);
    // Another device of the same account is another sender.
    let other = send(relayed("session-3", "device-2")).await;
    assert_eq!(other.unwrap_err(), REFUSED);
}

// 2. Claimed and still running.

#[tokio::test]
async fn a_retry_while_the_first_send_runs_is_told_to_try_again() {
    let w = world(&[Step::WaitsThenStores]);
    let first = w.start(PLAIN).await;
    assert_eq!(w.send(PLAIN).await.unwrap_err(), RUNNING);
    w.host.go_on.notify_one();
    first.await.unwrap().unwrap();
    assert_eq!(w.send(PLAIN).await.unwrap_err(), STORED);
    assert_eq!(w.ran(), 1);
}

// 3. Claimed, not running, not stored.

#[tokio::test]
async fn a_retry_after_the_first_send_failed_really_sends() {
    let w = world(&[Step::WaitsThenFails]);
    let first = w.start(PLAIN).await;
    // The phone lost its link and asks while the first send still runs.
    assert_eq!(w.send(PLAIN).await.unwrap_err(), RUNNING);
    w.host.go_on.notify_one();
    first.await.unwrap().unwrap_err();
    assert_eq!(w.send(PLAIN).await.unwrap(), json!({"ok": true}));
    assert_eq!(w.ran(), 2);
    assert_eq!(w.author().as_deref(), Some("Phone"));
}

/// The claim outlives a host that quits (or a cancelled call), the send
/// does not.
#[tokio::test]
async fn a_claim_whose_send_is_gone_can_be_taken_over_by_its_sender_only() {
    let w = world(&[Step::WaitsThenStores]);
    let first = w.start(PLAIN).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert_eq!(w.author().as_deref(), Some("Phone"), "the claim is left");

    let other = CallerContext::paired_session("pairing-2", "Phone", Role::Owner);
    for (caller, chat) in [(&other, &w.chat), (&phone(), &w.other_chat)] {
        let refused = send_as(&w.host, caller, PLAIN, chat).await;
        assert_eq!(refused.unwrap_err(), REFUSED);
    }
    assert_eq!(w.send(PLAIN).await.unwrap(), json!({"ok": true}));
    assert_eq!(w.ran(), 2);
}

/// The host may still hold a steer in its queue: a repeat must not queue
/// it twice, so its claim is never taken over.
#[tokio::test]
async fn a_queued_steer_is_not_queued_twice() {
    let w = world(&[]);
    let params = json!({"chat_session_id": w.chat, "message_id": "m1"});
    let steer = "steer_queued_chat_message";
    let claim =
        || claudette::attribution::claim(&w.host.db_path, &phone(), steer, &params, Some(&w.chat));
    claim().unwrap().unwrap().finish(true);
    assert_eq!(claim().unwrap_err().to_string(), REFUSED);
    assert_eq!(w.send(PLAIN).await.unwrap_err(), REFUSED);
}

// 4. Another chat or another sender.

#[tokio::test]
async fn an_id_of_another_chat_or_sender_is_refused_without_saying_whose() {
    for running in [false, true] {
        for method in [PLAIN, PHOTOS] {
            let w = world(if running {
                &[Step::WaitsThenStores]
            } else {
                &[]
            });
            let first = if running {
                Some(w.start(PLAIN).await)
            } else {
                w.send(PLAIN).await.unwrap();
                None
            };
            // The same device name, but another pairing.
            let other = CallerContext::paired_session("pairing-2", "Phone", Role::Owner);
            let guest = relayed("s", "device-1");
            for (caller, chat) in [
                (&phone(), &w.other_chat),
                (&other, &w.chat),
                (&guest, &w.chat),
                (&other, &w.other_chat),
            ] {
                let refused = send_as(&w.host, caller, method, chat).await;
                assert_eq!(refused.unwrap_err(), REFUSED, "{method} {running}");
            }
            if let Some(first) = first {
                w.host.go_on.notify_one();
                first.await.unwrap().unwrap();
            }
            assert_eq!(w.ran(), 1);
        }
    }
}

/// The host's own user's message has no attribution row.
#[tokio::test]
async fn an_id_of_the_local_users_message_is_refused() {
    let w = world(&[]);
    store(
        &w.host.db_path,
        &json!({"chat_session_id": w.chat, "message_id": "m1"}),
    );
    assert_eq!(w.send(PLAIN).await.unwrap_err(), REFUSED);
    assert_eq!(w.author(), None);
}

// Photos keep their own answers.

#[tokio::test]
async fn a_photo_send_is_attributed_and_its_repeat_is_a_duplicate() {
    let w = world(&[]);
    assert_eq!(w.send(PHOTOS).await.unwrap(), json!({"ok": true}));
    assert_eq!(w.author().as_deref(), Some("Phone"));
    assert_eq!(
        w.send(PHOTOS).await.unwrap(),
        json!({"ok": true, "duplicate": true})
    );
    assert_eq!(w.ran(), 1);
}

/// A failed photo send removes the message it stored, so until it ends a
/// stored message is not an answer.
#[tokio::test]
async fn a_photo_send_in_flight_is_in_progress_even_once_stored() {
    for step in [Step::WaitsThenStores, Step::StoresThenWaits] {
        let w = world(&[step]);
        let first = w.start(PHOTOS).await;
        assert_eq!(w.send(PHOTOS).await.unwrap_err(), RUNNING);
        assert_eq!(w.send(PLAIN).await.unwrap_err(), RUNNING);
        w.host.go_on.notify_one();
        first.await.unwrap().unwrap();
        assert_eq!(w.send(PHOTOS).await.unwrap(), duplicate_reply());
        assert_eq!(w.ran(), 1);
    }
}

#[tokio::test]
async fn a_failed_photo_send_is_sent_again_and_keeps_its_author() {
    for step in [Step::FailsBeforeStoring, Step::FailsAfterStoring] {
        let w = world(&[step]);
        w.send(PHOTOS).await.unwrap_err();
        assert_eq!(w.author(), None, "nothing is left behind");
        assert_eq!(w.send(PHOTOS).await.unwrap(), json!({"ok": true}));
        assert_eq!(w.ran(), 2);
        assert_eq!(w.author().as_deref(), Some("Phone"));
    }
}

// 5. Accepted into the server's queue, not stored yet.

/// The headless server puts a message behind the ones that wait for a bot
/// and stores it when its turn comes. The sender's retry is answered as the
/// first send was. Queued again, the second copy would fail to store and
/// take the rest of the queue with it.
#[tokio::test]
async fn a_retry_of_a_message_that_waits_in_the_queue_is_not_queued_again() {
    let w = world(&[]);
    let worktree = tempfile::tempdir().unwrap();
    let db = Database::open(&w.host.db_path).unwrap();
    db.update_workspace_status(
        "w",
        &WorkspaceStatus::Active,
        Some(worktree.path().to_str().unwrap()),
    )
    .unwrap();
    let state = Arc::new(ServerState::new(
        w.host.db_path.clone(),
        worktree.path().join("w"),
    ));
    let queued = |id: &str| QueuedMessage {
        content: id.into(),
        message_id: Some(id.into()),
        mentioned_files: Vec::new(),
    };
    state.agents.write().await.insert(
        w.chat.clone(),
        AgentSessionState {
            workspace_id: "w".into(),
            session_id: "cli".into(),
            turn_count: 1,
            active_pid: None,
            custom_instructions: None,
            session_resolved_env: Default::default(),
            persistent_session: None,
            pending_permissions: Default::default(),
            pending_message_queue: [queued("m0")].into(),
            queue_ticket: Some(1),
            spawn_signature: String::new(),
            session_allowed_tools: Vec::new(),
            session_plan_mode: false,
            session_exited_plan: false,
        },
    );
    let host = StandaloneHost {
        state: Arc::clone(&state),
    };
    let send = |id: &'static str| {
        let params = json!({"chat_session_id": w.chat, "message_id": id, "content": "hi"});
        let call = authorize(&phone(), PLAIN, params).unwrap();
        dispatch_attributed(&host, call)
    };
    let first = send("m1").await.map_err(|e| e.message).unwrap();
    let retry = send("m1").await.map_err(|e| e.message).unwrap();
    assert_eq!(retry, first);
    send("m2").await.map_err(|e| e.message).unwrap();

    let agents = state.agents.read().await;
    let ids: Vec<_> = agents[&w.chat]
        .pending_message_queue
        .iter()
        .map(|m| m.message_id.as_deref().unwrap())
        .collect();
    assert_eq!(ids, ["m0", "m1", "m2"]);
    let rows = db.message_attributions(&["m1"]).unwrap();
    assert_eq!(rows["m1"].device_name, "Phone", "it keeps its author");
}
