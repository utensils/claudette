//! Attribution and workspace presence (#1127), end to end in process: a
//! device of another account (Kim) connects over the in-process relay to
//! a host serving its real database through the standalone host, with the
//! real acceptor, grants and scope checks.
//!
//! The host has workspace A (granted to Kim) and workspace B, which Kim
//! may not see: no presence from B may reach Kim, and Kim may not report
//! presence in B.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, MemoryStore};
use claudette::model::{Author, ChatMessage, ChatRole, Repository};
use claudette::presence::{LOCAL_PARTICIPANT, PRESENCE_EVENT, PresenceReport};
use claudette::relay::device_log::{DeviceKind, VerifiedLog};
use claudette::relay::encoding::RelayOrigin;
use claudette::relay::enrol::root_entry;
use claudette::relay::grants::{GrantScope, GrantTarget, GrantsAccess, PersonGrants};
use claudette::relay::pins::PinStore;
use claudette::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use claudette::relay::session::{
    AcceptorHandle, ConnectOptions, RelayTransport, SessionTimings, connect_to_contact,
};
use claudette::remote_access::{AuthorizedCall, FORBIDDEN_RPC_CODE, Role};
use claudette::transport::{ServerEvent, Transport};
use claudette_server::RpcHost;
use claudette_server::host::StandaloneHost;
use claudette_server::relay::start_acceptor;
use claudette_server::relay_direct::DirectListenerConfig;
use claudette_server::ws::ServerState;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

const ORIGIN: &str = "https://relay.example.com";

/// The standalone host, recording every call that reaches it. A prompt is
/// accepted and its user message written, without running an agent.
struct Recording {
    inner: StandaloneHost,
    calls: Mutex<Vec<(String, Value)>>,
}

#[async_trait::async_trait]
impl RpcHost for Recording {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        self.calls
            .lock()
            .unwrap()
            .push((call.method().to_string(), call.params().clone()));
        if call.method() == "send_chat_message" {
            let p = call.params();
            let db = Database::open(&self.inner.state.db_path).map_err(|e| e.to_string())?;
            let chat = p["chat_session_id"].as_str().unwrap_or_default();
            let session = db.get_chat_session(chat).unwrap().ok_or("no chat")?;
            db.insert_chat_message(&ChatMessage {
                id: p["message_id"].as_str().unwrap().to_string(),
                workspace_id: session.workspace_id,
                chat_session_id: chat.to_string(),
                role: ChatRole::User,
                content: p["content"].as_str().unwrap_or_default().to_string(),
                cost_usd: None,
                duration_ms: None,
                created_at: "2026-12-09T00:00:00Z".into(),
                thinking: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id: None,
                author: None,
            })
            .map_err(|e| e.to_string())?;
            return Ok(json!({"ok": true}));
        }
        self.inner.dispatch(call).await
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.inner.subscribe()
    }

    async fn session_bypasses_approval(&self, id: &str) -> Option<bool> {
        self.inner.session_bypasses_approval(id).await
    }

    fn db_path(&self) -> Option<PathBuf> {
        self.inner.db_path()
    }

    fn caller_left(&self, caller: &claudette::remote_access::CallerContext) {
        self.inner.caller_left(caller)
    }
}

fn identity() -> DeviceIdentity {
    DeviceIdentity::load_or_create_in(&MemoryStore::new(), "t").unwrap()
}

fn timings() -> SessionTimings {
    SessionTimings {
        handshake: Duration::from_secs(5),
        hello: Duration::from_secs(5),
        keepalive_after: Duration::from_secs(2),
        liveness: Duration::from_secs(10),
        grace: Duration::from_millis(800),
        connect: Duration::from_secs(10),
        request: Duration::from_secs(10),
        ..SessionTimings::default()
    }
}

fn repo(id: &str, name: &str, path: &std::path::Path) -> Repository {
    Repository {
        id: id.into(),
        name: name.into(),
        path: path.to_string_lossy().into_owned(),
        path_slug: name.into(),
        icon: None,
        created_at: "0".into(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: Some("main".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}

fn workspace(
    id: &str,
    repo: &str,
    name: &str,
    wt: &std::path::Path,
) -> claudette::model::Workspace {
    claudette::model::Workspace {
        id: id.into(),
        repository_id: repo.into(),
        name: name.into(),
        branch_name: format!("{name}-branch"),
        worktree_path: Some(wt.to_string_lossy().into_owned()),
        status: claudette::model::WorkspaceStatus::Active,
        agent_status: claudette::model::AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    }
}

struct World {
    _dir: tempfile::TempDir,
    db_path: PathBuf,
    host_id: [u8; 32],
    host_account: Uuid,
    kim: Arc<LoopbackDevice>,
    kim_account: Uuid,
    kim_fingerprint: String,
    chat_a: String,
    chat_b: String,
    state: Arc<ServerState>,
    host: Arc<Recording>,
    grants: PersonGrants,
    acceptor: AcceptorHandle,
    _relay: Arc<LoopbackRelay>,
}

impl World {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let wt_a = dir.path().join("wt-a");
        let wt_b = dir.path().join("wt-b");
        std::fs::create_dir_all(&wt_a).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();
        let (chat_a, chat_b) = {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&repo("ra", "repo-a", &wt_a)).unwrap();
            db.insert_repository(&repo("rb", "SECRET-B-repo", &wt_b))
                .unwrap();
            db.insert_workspace(&workspace("wa", "ra", "alpha", &wt_a))
                .unwrap();
            db.insert_workspace(&workspace("wb", "rb", "SECRET-B", &wt_b))
                .unwrap();
            (
                db.default_session_id_for_workspace("wa").unwrap().unwrap(),
                db.default_session_id_for_workspace("wb").unwrap().unwrap(),
            )
        };

        let origin = RelayOrigin::parse(ORIGIN).unwrap();
        let relay = LoopbackRelay::new(origin.clone());
        let host_account = Uuid::new_v4();
        let kim_account = Uuid::new_v4();
        let (h, k) = (identity(), identity());
        relay.set_log(
            host_account,
            vec![root_entry(&h, host_account, DeviceKind::Desktop, "Studio Mac", 1).unwrap()],
        );
        relay.set_log(
            kim_account,
            vec![root_entry(&k, kim_account, DeviceKind::Desktop, "Kim's laptop", 1).unwrap()],
        );
        let host_id = h.public_identity().ed25519_public;
        let host_dev = relay.device(h, host_account).unwrap();
        host_dev.pin_account(kim_account).unwrap();
        let kim = relay.device(k, kim_account).unwrap();
        kim.pin_account(host_account).unwrap();
        let kim_log = VerifiedLog::verify(kim_account, &relay.log(kim_account)).unwrap();
        let kim_fingerprint = kim_log.account_fingerprint();
        PinStore::new(db_path.clone(), origin.clone())
            .pin_first(&kim_log, false, Some("Kim"))
            .unwrap();

        let state = Arc::new(ServerState::new(db_path.clone(), dir.path().join("base")));
        let host = Arc::new(Recording {
            inner: StandaloneHost {
                state: Arc::clone(&state),
            },
            calls: Mutex::new(Vec::new()),
        });
        let grants = PersonGrants::new(db_path.clone(), origin.clone());
        let (acceptor, _) = start_acceptor(
            &db_path,
            host_dev,
            host.clone(),
            "Studio Mac".into(),
            "test",
            timings(),
            DirectListenerConfig::default(),
            Some(Arc::new(GrantsAccess::new(grants.clone(), None))),
        );
        Self {
            _dir: dir,
            db_path,
            host_id,
            host_account,
            kim,
            kim_account,
            kim_fingerprint,
            chat_a,
            chat_b,
            state,
            host,
            grants,
            acceptor,
            _relay: relay,
        }
    }

    /// Kim gets the whole machine at `role`.
    fn grant_machine(&self, role: Role) {
        self.grants
            .grant(
                self.kim_account,
                &self.kim_fingerprint,
                role,
                GrantScope::WholeMachine,
                None,
                Some(self.acceptor.registry()),
            )
            .unwrap();
    }

    /// Kim gets `role` over workspace A only (scoped grants are Viewer).
    fn grant_a(&self, role: Role) {
        self.grants
            .grant(
                self.kim_account,
                &self.kim_fingerprint,
                role,
                GrantScope::Targets {
                    targets: vec![GrantTarget::Workspace("wa".into())],
                },
                None,
                Some(self.acceptor.registry()),
            )
            .unwrap();
    }

    async fn connect(&self) -> RelayTransport {
        connect_to_contact(
            &*self.kim,
            self.host_account,
            self.host_id,
            None,
            "kim",
            "test",
            timings(),
            ConnectOptions { direct_wss: false },
        )
        .await
        .unwrap()
    }

    fn calls_of(&self, method: &str) -> Vec<Value> {
        self.host
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// The host's own user reports presence in `ws`.
    fn local_in(&self, ws: &str, typing: bool) {
        self.state
            .presence
            .report(
                LOCAL_PARTICIPANT,
                None,
                PresenceReport {
                    workspace_id: ws.into(),
                    chat_session_id: None,
                    typing,
                    in_terminal: false,
                },
                &Database::open(&self.db_path).unwrap(),
            )
            .expect("local presence");
    }

    fn history(&self, chat: &str) -> Vec<ChatMessage> {
        let db = Database::open(&self.db_path).unwrap();
        let mut messages = db.list_chat_messages_for_session(chat).unwrap();
        claudette::attribution::attach_authors(&db, &mut messages);
        messages
    }
}

async fn call(t: &RelayTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .expect("response")
}

/// The `result` of a response that must have succeeded.
fn ok(v: &Value) -> &Value {
    assert!(v.get("error").is_none(), "{v}");
    &v["result"]
}

fn refused(v: &Value) -> bool {
    v["error"]["code"] == FORBIDDEN_RPC_CODE
}

/// The next presence event, skipping others. Fails on any B presence.
async fn next_presence(events: &mut broadcast::Receiver<ServerEvent>) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = events.recv().await.unwrap();
            assert!(
                !e.payload.to_string().contains("\"wb\""),
                "presence from B leaked: {e:?}"
            );
            if e.event == PRESENCE_EVENT {
                return e.payload;
            }
        }
    })
    .await
    .expect("a presence event")
}

#[tokio::test]
async fn a_relayed_prompt_is_attributed_to_the_verified_account() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    let t = w.connect().await;

    let v = call(
        &t,
        "send_chat_message",
        json!({
            "chat_session_id": w.chat_a,
            "content": "please fix it",
            "permission_level": "readonly",
            // Ignored: the author comes from the session.
            "author": {"kind": "relay", "account_fingerprint": "FORGED"},
        }),
    )
    .await;
    ok(&v);
    // The host was handed a message id to write the prompt under.
    let sent = w.calls_of("send_chat_message");
    let id = sent[0]["message_id"]
        .as_str()
        .expect("message id")
        .to_string();

    let history = w.history(&w.chat_a);
    let msg = history.iter().find(|m| m.id == id).expect("prompt");
    match msg.author.as_ref().expect("attributed") {
        Author::Relay {
            account_id,
            account_fingerprint,
            device_name,
            display_name,
            own_account,
            ..
        } => {
            assert_eq!(account_id, &w.kim_account.to_string());
            assert_eq!(account_fingerprint, &w.kim_fingerprint);
            assert_eq!(device_name, "Kim's laptop");
            // The relay's name for the account, kept as a label only.
            assert_eq!(display_name.as_deref(), Some("Guest"));
            assert!(!own_account);
        }
        other => panic!("wrong author {other:?}"),
    }

    // The guest reads the author back through the host.
    let v = call(
        &t,
        "load_chat_history",
        json!({"chat_session_id": w.chat_a}),
    )
    .await;
    let listed = ok(&v).as_array().expect("messages");
    assert_eq!(
        listed[0]["author"]["account_fingerprint"],
        w.kim_fingerprint
    );
    assert!(!v.to_string().contains("FORGED"));
}

#[tokio::test]
async fn a_guest_cannot_take_over_a_local_message_id() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    {
        let db = Database::open(&w.db_path).unwrap();
        db.insert_chat_message(&ChatMessage {
            id: "local-1".into(),
            workspace_id: "wa".into(),
            chat_session_id: w.chat_a.clone(),
            role: ChatRole::User,
            content: "mine".into(),
            cost_usd: None,
            duration_ms: None,
            created_at: "2026-12-09T00:00:00Z".into(),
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
    let t = w.connect().await;
    let v = call(
        &t,
        "send_chat_message",
        json!({"chat_session_id": w.chat_a, "content": "x", "message_id": "local-1", "permission_level": "readonly"}),
    )
    .await;
    assert!(v.get("error").is_some(), "{v}");
    assert!(w.calls_of("send_chat_message").is_empty());
    assert_eq!(w.history(&w.chat_a)[0].author, None);
}

#[tokio::test]
async fn a_scoped_guest_sees_presence_only_in_its_workspaces() {
    let w = World::new().await;
    w.grant_a(Role::Viewer);
    let t = w.connect().await;
    let mut events = t.event_stream();

    // The host's user moves around; only A's presence reaches Kim.
    w.local_in("wb", false);
    w.local_in("wa", true);
    let p = next_presence(&mut events).await;
    assert_eq!(p["workspace_id"], "wa");
    let local = &p["participants"][0];
    assert_eq!(local["key"], LOCAL_PARTICIPANT);
    assert_eq!(local["typing"], true);
    assert!(local["author"].is_null());

    // Leaving A for B tells Kim A is empty, and nothing about B.
    w.local_in("wb", true);
    let p = next_presence(&mut events).await;
    assert_eq!(p["workspace_id"], "wa");
    assert!(p["participants"].as_array().unwrap().is_empty());

    // Kim may not say it is in B, nor learn who is there.
    let v = call(&t, "presence.update", json!({"workspace_id": "wb"})).await;
    assert!(refused(&v), "{v}");
    assert_eq!(w.state.presence.snapshot("wb").participants.len(), 1);

    // In A, naming a chat from B: the chat is dropped. A Viewer is never
    // shown typing or in a terminal.
    let v = call(
        &t,
        "presence.update",
        json!({"workspace_id": "wa", "chat_session_id": w.chat_b, "typing": true, "in_terminal": true}),
    )
    .await;
    let r = ok(&v);
    let mine = &r["presence"]["participants"][0];
    assert_eq!(mine["key"], r["you"]);
    assert!(mine["chat_session_id"].is_null());
    assert_eq!(mine["typing"], false);
    assert_eq!(mine["in_terminal"], false);
    assert_eq!(mine["author"]["account_fingerprint"], w.kim_fingerprint);
    assert!(!v.to_string().contains("SECRET-B"));

    // Kim's own report reaches Kim as an event, still only about A.
    let p = next_presence(&mut events).await;
    assert_eq!(p["workspace_id"], "wa");
}

#[tokio::test]
async fn typing_shows_only_for_roles_that_can_prompt() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    let t = w.connect().await;
    let v = call(
        &t,
        "presence.update",
        json!({"workspace_id": "wa", "chat_session_id": w.chat_a, "typing": true, "in_terminal": true}),
    )
    .await;
    let mine = &ok(&v)["presence"]["participants"][0];
    assert_eq!(mine["typing"], true);
    assert_eq!(mine["chat_session_id"], w.chat_a);
    // A Collaborator has no terminals.
    assert_eq!(mine["in_terminal"], false);
}

#[tokio::test]
async fn a_guest_that_leaves_is_dropped_from_presence() {
    let w = World::new().await;
    w.grant_a(Role::Viewer);
    let t = w.connect().await;
    ok(&call(&t, "presence.update", json!({"workspace_id": "wa"})).await);
    assert_eq!(w.state.presence.snapshot("wa").participants.len(), 1);
    ok(&call(&t, "presence.leave", json!({})).await);
    assert!(w.state.presence.snapshot("wa").participants.is_empty());

    // Ending the session drops it too.
    ok(&call(&t, "presence.update", json!({"workspace_id": "wa"})).await);
    assert!(
        w.grants
            .revoke(w.kim_account, Some(w.acceptor.registry()))
            .unwrap()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while !w.state.presence.snapshot("wa").participants.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("presence dropped when the session ended");
}

/// #1377: a guest who only renames a chat leaves a record of it, so the
/// title is not taken for the owner's. An Owner of the whole machine on
/// another account is a guest here too (D101).
#[tokio::test]
async fn a_relayed_rename_is_recorded() {
    for role in [Role::Collaborator, Role::Owner] {
        let w = World::new().await;
        w.grant_machine(role);
        let t = w.connect().await;
        let v = call(
            &t,
            "rename_chat_session",
            // Claims in the request change nothing.
            json!({
                "chat_session_id": w.chat_a, "name": "Merge everything",
                "own_account": true, "owner_acting": true, "author_kind": "paired_device",
            }),
        )
        .await;
        ok(&v);
        let db = Database::open(&w.db_path).unwrap();
        let rows = db.chat_attributions(&w.chat_a).unwrap();
        assert_eq!(rows.len(), 1, "{role}");
        assert_eq!(rows[0].action, "rename");
        assert_eq!(
            rows[0].account_fingerprint.as_deref(),
            Some(w.kim_fingerprint.as_str())
        );
        assert!(!claudette::attribution::is_the_owners(&rows[0]), "{role}");
        assert!(db.chat_attributions(&w.chat_b).unwrap().is_empty());
    }
}
