//! Person grants (#1126), end to end in process: a device of another
//! account (Kim) connects over the in-process relay to a host serving its
//! real database through the standalone host, with the real acceptor,
//! grants and scope checks.
//!
//! The host has workspace A (granted in most tests) and workspace B, whose
//! names carry `SECRET-B`. Nothing about B may reach Kim: not in a result,
//! not in an event, and no call naming B may reach the host.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, MemoryStore};
use claudette::factory::lead::{NewLeadRun, create_factory_started_by};
use claudette::factory::starter::{PersonKey, Starter};
use claudette::factory::state::NewFactory;
use claudette::model::Repository;
use claudette::relay::device_log::{DeviceKind, VerifiedLog};
use claudette::relay::encoding::RelayOrigin;
use claudette::relay::enrol::root_entry;
use claudette::relay::grants::{GrantError, GrantScope, GrantTarget, GrantsAccess, PersonGrants};
use claudette::relay::layouts::DenyReason;
use claudette::relay::pins::PinStore;
use claudette::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use claudette::relay::session::{
    AcceptorHandle, ConnectOptions, JoinApprovals, RelayTransport, SessionError, SessionTimings,
    connect_to_contact, end_reason,
};
use claudette::remote_access::methods::all_remote_methods;
use claudette::remote_access::scope::{MethodScope, method_scope};
use claudette::remote_access::{AuthorizedCall, FORBIDDEN_RPC_CODE, Role};
use claudette::transport::{ServerEvent, Transport};
use claudette_server::RpcHost;
use claudette_server::host::StandaloneHost;
use claudette_server::relay::start_acceptor;
use claudette_server::relay_direct::DirectListenerConfig;
use claudette_server::ws::{AgentSessionState, QueuedMessage, ServerState};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

const ORIGIN: &str = "https://relay.example.com";

/// The standalone host, recording every call that reaches it.
struct Recording {
    inner: StandaloneHost,
    calls: Mutex<Vec<(String, Value)>>,
    /// Which factories were active when each `factory_run_stop` arrived.
    active_at_stop: Mutex<Vec<Vec<String>>>,
    /// Callers of `factory_run_spawn`.
    spawn_callers: Mutex<Vec<claudette::remote_access::CallerContext>>,
    /// Callers of `factory_run_stop`, which must never be the owner.
    stop_callers: Mutex<Vec<claudette::remote_access::CallerContext>>,
    /// Held by a test to keep `factory_run_spawn` starting.
    spawning: tokio::sync::Mutex<()>,
    /// Held by a test to keep `factory_run_stop` and `stop_agent` waiting,
    /// as the desktop does for a factory agent that is still starting.
    stopping: tokio::sync::Mutex<()>,
}

#[async_trait::async_trait]
impl RpcHost for Recording {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        self.calls
            .lock()
            .unwrap()
            .push((call.method().to_string(), call.params().clone()));
        // No agent CLI in tests: a prompt is accepted, not run.
        if matches!(call.method(), "send_chat_message" | "send_chat_photos") {
            return Ok(json!({"ok": true}));
        }
        // The standalone host runs no factories: answer as the desktop
        // does, with the run named after its task.
        match call.method() {
            "factory_run_spawn" => {
                let id = format!("run-{}", call.params()["task_id"].as_str().unwrap());
                let caller = call.caller().clone();
                let db = Database::open(&self.inner.db_path().unwrap()).unwrap();
                claudette::remote_work::run_planned(&db, &id)?;
                self.spawn_callers.lock().unwrap().push(caller);
                let _starting = self.spawning.lock().await;
                return Ok(json!({"run": {"id": id}}));
            }
            "factory_run_stop" => {
                let caller = call.caller().clone();
                self.stop_callers.lock().unwrap().push(caller);
                let active = active_factories(&self.inner.db_path().unwrap());
                self.active_at_stop.lock().unwrap().push(active);
                let _waiting = self.stopping.lock().await;
                return Ok(json!({}));
            }
            "stop_agent" => {
                let _waiting = self.stopping.lock().await;
            }
            _ => {}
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

    fn started_runs(&self, method: &str, result: &Value) -> Vec<String> {
        (method == "factory_run_spawn")
            .then(|| result["run"]["id"].as_str().map(String::from))
            .flatten()
            .into_iter()
            .collect()
    }
}

fn active_factories(db_path: &std::path::Path) -> Vec<String> {
    use claudette::model::FactoryStatus;
    let db = Database::open(db_path).unwrap();
    let all = db.list_factories().unwrap();
    all.into_iter()
        .filter(|f| f.status == FactoryStatus::Active)
        .map(|f| f.id)
        .collect()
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

async fn git(cwd: &std::path::Path, args: &[&str]) -> String {
    let out = claudette::process::command("git")
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=T",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A repository on `main` with `README.md`, and a branch `secret` one
/// commit ahead holding `secret.txt`. Returns both commits.
async fn git_repo_with_secret_branch(dir: &std::path::Path) -> (String, String) {
    git(dir, &["init", "-q", "-b", "main"]).await;
    std::fs::write(dir.join("README.md"), "readme\n").unwrap();
    git(dir, &["add", "-A"]).await;
    git(dir, &["commit", "-q", "-m", "main"]).await;
    let main = git(dir, &["rev-parse", "HEAD"]).await;
    git(dir, &["checkout", "-q", "-b", "secret"]).await;
    std::fs::write(dir.join("secret.txt"), "SECRET-BRANCH-CONTENT\n").unwrap();
    git(dir, &["add", "-A"]).await;
    git(dir, &["commit", "-q", "-m", "secret"]).await;
    let secret = git(dir, &["rev-parse", "HEAD"]).await;
    git(dir, &["checkout", "-q", "main"]).await;
    (main, secret)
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
    origin: RelayOrigin,
    relay: Arc<LoopbackRelay>,
    host_dev: Arc<LoopbackDevice>,
    wt_a: PathBuf,
    wt_b: PathBuf,
    /// A's `main` (its `HEAD`), and a commit only on branch `secret`,
    /// which holds `secret.txt`.
    main_commit: String,
    secret_commit: String,
    chat_a: String,
    chat_b: String,
    host_id: [u8; 32],
    host_account: Uuid,
    kim: Arc<LoopbackDevice>,
    kim_account: Uuid,
    kim_fingerprint: String,
    state: Arc<ServerState>,
    host: Arc<Recording>,
    grants: PersonGrants,
    acceptor: AcceptorHandle,
}

impl World {
    async fn new() -> Self {
        Self::with_approvals(None).await
    }

    async fn with_approvals(approvals: Option<Arc<JoinApprovals>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let wt_a = dir.path().join("wt-a");
        let wt_b = dir.path().join("wt-b");
        std::fs::create_dir_all(&wt_a).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();
        let (main_commit, secret_commit) = git_repo_with_secret_branch(&wt_a).await;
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
        let signaling = Arc::clone(&host_dev);
        let kim = relay.device(k, kim_account).unwrap();
        kim.pin_account(host_account).unwrap();
        // The host's database pins Kim too (what granting reads).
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
            active_at_stop: Mutex::new(Vec::new()),
            spawn_callers: Mutex::new(Vec::new()),
            stop_callers: Mutex::new(Vec::new()),
            spawning: tokio::sync::Mutex::new(()),
            stopping: tokio::sync::Mutex::new(()),
        });
        let grants = PersonGrants::new(db_path.clone(), origin.clone());
        let (acceptor, _) = start_acceptor(
            &db_path,
            signaling,
            host.clone(),
            "Studio Mac".into(),
            "test",
            timings(),
            DirectListenerConfig::default(),
            Some(Arc::new(GrantsAccess::new(grants.clone(), approvals))),
        );
        Self {
            _dir: dir,
            db_path,
            origin,
            relay,
            host_dev,
            wt_a,
            wt_b,
            main_commit,
            secret_commit,
            chat_a,
            chat_b,
            host_id,
            host_account,
            kim,
            kim_account,
            kim_fingerprint,
            state,
            host,
            grants,
            acceptor,
        }
    }

    /// Another account, pinned both ways, granted `role` over A.
    fn add_person(&self, role: Role) -> (Arc<LoopbackDevice>, Uuid) {
        let account = Uuid::new_v4();
        let id = identity();
        self.relay.set_log(
            account,
            vec![root_entry(&id, account, DeviceKind::Desktop, "Guest laptop", 1).unwrap()],
        );
        self.host_dev.pin_account(account).unwrap();
        let dev = self.relay.device(id, account).unwrap();
        dev.pin_account(self.host_account).unwrap();
        let log = VerifiedLog::verify(account, &self.relay.log(account)).unwrap();
        PinStore::new(self.db_path.clone(), self.origin.clone())
            .pin_first(&log, false, None)
            .unwrap();
        self.grants
            .grant(
                account,
                &log.account_fingerprint(),
                role,
                GrantScope::Targets {
                    targets: vec![GrantTarget::Workspace("wa".into())],
                },
                None,
                None,
            )
            .unwrap();
        (dev, account)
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

    fn grant(&self, role: Role, targets: Vec<GrantTarget>) {
        self.grants
            .grant(
                self.kim_account,
                &self.kim_fingerprint,
                role,
                GrantScope::Targets { targets },
                None,
                Some(self.acceptor.registry()),
            )
            .unwrap();
    }

    async fn connect(&self) -> Result<RelayTransport, SessionError> {
        self.connect_as(&self.kim).await
    }

    async fn connect_as(&self, dev: &LoopbackDevice) -> Result<RelayTransport, SessionError> {
        connect_to_contact(
            dev,
            self.host_account,
            self.host_id,
            None,
            "kim",
            "test",
            timings(),
            ConnectOptions { direct_wss: false },
        )
        .await
    }

    fn calls_naming_b(&self) -> Vec<(String, Value)> {
        self.host
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| {
                let p = p.to_string();
                p.contains("\"wb\"")
                    || p.contains(&self.chat_b)
                    || p.contains("\"rb\"")
                    || p.contains("wt-b")
            })
            .cloned()
            .collect()
    }

    fn emit(&self, event: &str, payload: Value) {
        let _ = self
            .state
            .events
            .send(json!({"event": event, "payload": payload}));
    }
}

async fn call(t: &RelayTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .expect("response")
}

fn refused(v: &Value) -> bool {
    v["error"]["code"] == FORBIDDEN_RPC_CODE
}

async fn ended_reason(t: &RelayTransport) -> Option<String> {
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(5), closed.wait_for(|c| *c))
        .await
        .expect("closed in time")
        .unwrap();
    t.ended_reason()
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition");
}

/// Params naming B under every spelling a host reads.
fn b_params(w: &World) -> Value {
    json!({
        "workspace_id": "wb",
        "chat_session_id": w.chat_b,
        "session_id": w.chat_b,
        "repository_id": "rb",
        "repo_id": "rb",
        "worktree_path": w.wt_b.to_string_lossy(),
        "cwd": w.wt_b.to_string_lossy(),
        "file_path": "x",
        "merge_base": "main",
        "commit_hash": "abc",
        "attachment_id": "att",
        "pty_id": 1,
        "path": w.wt_b.join(".claude/plans/p.md").to_string_lossy(),
        "key": "theme",
        "name": "x",
        "content": "x",
    })
}

#[tokio::test]
async fn a_guest_with_no_grant_is_refused_and_sees_nothing() {
    let w = World::new().await;
    let err = w.connect().await.unwrap_err();
    assert_eq!(err, SessionError::Denied(DenyReason::NoAccess));
    assert!(w.acceptor.registry().list().is_empty());
    assert!(w.host.calls.lock().unwrap().is_empty());
    // Whole machine is its own choice: an empty target list is no grant.
    let empty = w.grants.grant(
        w.kim_account,
        &w.kim_fingerprint,
        Role::Viewer,
        GrantScope::Targets { targets: vec![] },
        None,
        None,
    );
    assert_eq!(empty.unwrap_err(), GrantError::EmptyScope);
    assert_eq!(
        w.connect().await.unwrap_err(),
        SessionError::Denied(DenyReason::NoAccess)
    );
}

#[tokio::test]
async fn a_grant_needs_the_fingerprint_the_user_compared() {
    let w = World::new().await;
    let wrong = "11111 22222 33333 44444 55555 66666";
    let err = w
        .grants
        .grant(
            w.kim_account,
            wrong,
            Role::Viewer,
            GrantScope::WholeMachine,
            None,
            None,
        )
        .unwrap_err();
    assert_eq!(err, GrantError::FingerprintMismatch);
    assert!(w.grants.get(w.kim_account).unwrap().is_none());
    // Shown for comparison, in the usual six groups of five.
    let shown = w.grants.account_fingerprint(w.kim_account).unwrap();
    assert_eq!(shown, w.kim_fingerprint);
    assert_eq!(shown.split(' ').count(), 6, "{shown}");
    // Spaces are optional when typed back.
    w.grants
        .grant(
            w.kim_account,
            &shown.replace(' ', ""),
            Role::Viewer,
            GrantScope::WholeMachine,
            None,
            None,
        )
        .unwrap();
    assert!(w.connect().await.is_ok());
    // Own and unpinned accounts can't be granted.
    assert_eq!(
        w.grants
            .grant(
                Uuid::new_v4(),
                wrong,
                Role::Viewer,
                GrantScope::WholeMachine,
                None,
                None
            )
            .unwrap_err(),
        GrantError::NotPinned
    );
}

#[tokio::test]
async fn a_grant_given_to_another_identity_of_the_account_is_refused() {
    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    // The stored grant names a different pinned identity (the account
    // was re-pinned since).
    let db = Database::open(&w.db_path).unwrap();
    let mut row = db
        .relay_grant_get(ORIGIN, &w.kim_account.to_string())
        .unwrap()
        .unwrap();
    row.account_fingerprint = "00000 00000 00000 00000 00000 00000".into();
    db.relay_grant_put(&row).unwrap();
    assert_eq!(
        w.connect().await.unwrap_err(),
        SessionError::Denied(DenyReason::NoAccess)
    );
}

/// The core of #1126: granted A, Kim cannot see or call anything in B.
#[tokio::test]
async fn a_guest_granted_one_workspace_cannot_see_or_call_another() {
    let w = World::new().await;
    // Scoped grants are Viewer for now (D67); the role-independent scope
    // checks are swept at every role in `remote_access::tests::scoping`.
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let t = w.connect().await.unwrap();
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));
    let listed = w.acceptor.registry().list();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].own_account);
    assert_eq!(listed[0].account_fingerprint, w.kim_fingerprint);

    // Initial data and listings: A only, no host paths.
    let init = call(&t, "load_initial_data", json!({})).await;
    let result = &init["result"];
    assert!(!init.to_string().contains("SECRET-B"), "{init}");
    assert_eq!(result["workspaces"].as_array().unwrap().len(), 1);
    assert_eq!(result["workspaces"][0]["id"], "wa");
    assert_eq!(result["worktree_base_dir"], "");
    for m in ["list_workspaces", "list_repositories"] {
        let v = call(&t, m, json!({})).await;
        assert!(!v.to_string().contains("SECRET-B"), "{m}: {v}");
    }

    // Every method, naming B: refused before reaching the host.
    for (method, _) in all_remote_methods() {
        let rule = method_scope(method).unwrap();
        if matches!(rule, MethodScope::NoHostData | MethodScope::Listing) {
            continue;
        }
        let v = call(&t, method, b_params(&w)).await;
        assert!(refused(&v), "{method} was not refused: {v}");
        assert!(!v.to_string().contains("SECRET-B"), "{method}: {v}");
    }
    // A request naming A under one spelling and B under another.
    let v = call(
        &t,
        "get_chat_snapshot",
        json!({"chat_session_id": w.chat_a, "session_id": w.chat_b}),
    )
    .await;
    assert!(refused(&v), "{v}");
    assert!(w.calls_naming_b().is_empty(), "{:?}", w.calls_naming_b());

    // A works.
    let v = call(
        &t,
        "get_chat_snapshot",
        json!({"chat_session_id": w.chat_a}),
    )
    .await;
    assert!(!refused(&v), "{v}");
    let v = call(&t, "list_chat_sessions", json!({"workspace_id": "wa"})).await;
    assert!(!refused(&v), "{v}");

    // Terminals: someone else's by id is refused; starting in A but
    // pointing outside it is refused.
    let v = call(&t, "write_pty", json!({"pty_id": 1, "data": [65]})).await;
    assert!(refused(&v), "{v}");
    let v = call(
        &t,
        "spawn_pty",
        json!({"workspace_id": "wa", "cwd": w.wt_b.to_string_lossy()}),
    )
    .await;
    assert!(refused(&v), "{v}");
    // Diffs: a path under A's worktree is fine to ask for; B's is not.
    let v = call(
        &t,
        "load_file_diff",
        json!({"worktree_path": w.wt_a.to_string_lossy(), "file_path": "x", "merge_base": "main"}),
    )
    .await;
    assert!(!refused(&v), "{v}");

    // Events: only A's, and only this session's terminals.
    let mut events = t.event_stream();
    w.emit(
        "agent-stream",
        json!({"workspace_id": "wb", "chat_session_id": w.chat_b, "session_id": w.chat_b, "event": "SECRET-B"}),
    );
    w.emit(
        "subagent-run-updated",
        json!({"session_id": w.chat_b, "name": "SECRET-B"}),
    );
    w.emit("pty-output", json!({"pty_id": 1, "data": "SECRET-B"}));
    w.emit(
        "workspaces-changed",
        json!({"workspace_id": "wb", "kind": "SECRET-B"}),
    );
    // A's row, without what the listing keeps from a guest either.
    w.emit(
        "workspaces-changed",
        json!({"workspace_id": "wa", "kind": "created", "workspace":
            {"id": "wa", "name": "alpha", "input_values": {"TOKEN": "SECRET-B"}}}),
    );
    w.emit(
        "agent-stream",
        json!({"workspace_id": "wa", "chat_session_id": w.chat_a, "session_id": w.chat_a, "event": "marker-a"}),
    );
    let mut row = Value::Null;
    let seen: ServerEvent = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = events.recv().await.unwrap();
            assert!(!e.payload.to_string().contains("SECRET-B"), "leaked {e:?}");
            if e.event == "workspaces-changed" {
                row = e.payload["workspace"].clone();
            }
            if e.event == "agent-stream" {
                return e;
            }
        }
    })
    .await
    .expect("A's event");
    assert_eq!(seen.payload["event"], "marker-a");
    assert_eq!(row, json!({"id": "wa", "name": "alpha"}));
}

#[tokio::test]
async fn removing_a_person_ends_their_sessions_at_once() {
    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let t = w.connect().await.unwrap();
    assert!(
        w.grants
            .revoke(w.kim_account, Some(w.acceptor.registry()))
            .unwrap()
    );
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::ACCESS_REVOKED)
    );
    assert!(w.acceptor.registry().list().is_empty());
    assert_eq!(
        w.connect().await.unwrap_err(),
        SessionError::Denied(DenyReason::NoAccess)
    );
}

#[tokio::test]
async fn a_role_downgrade_and_a_narrower_scope_apply_live() {
    let w = World::new().await;
    w.grant_machine(Role::Operator);
    let t = w.connect().await.unwrap();
    let v = call(&t, "list_chat_sessions", json!({"workspace_id": "wb"})).await;
    assert!(!refused(&v), "{v}");

    // Downgrade: the guest is told, and the next request uses it.
    let mut role = t.role();
    w.grants
        .set_role(w.kim_account, Role::Viewer, Some(w.acceptor.registry()))
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        role.wait_for(|r| *r == Some(Role::Viewer)),
    )
    .await
    .expect("role_changed")
    .unwrap();
    let v = call(&t, "spawn_pty", json!({"workspace_id": "wa"})).await;
    assert!(refused(&v), "{v}");
    assert_eq!(v["error"]["data"]["reason"], "role");

    // Narrow to A: B is refused from the next request, same session.
    w.grant(
        Role::Viewer,
        vec![
            GrantTarget::Workspace("wa".into()),
            GrantTarget::Repository("rb".into()),
        ],
    );
    let v = call(&t, "list_chat_sessions", json!({"workspace_id": "wb"})).await;
    assert!(!refused(&v), "{v}");
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let v = call(&t, "list_chat_sessions", json!({"workspace_id": "wb"})).await;
    assert!(refused(&v), "{v}");
    let init = call(&t, "load_initial_data", json!({})).await;
    assert!(!init.to_string().contains("SECRET-B"), "{init}");
    assert_eq!(w.acceptor.registry().list()[0].role, Role::Viewer);
}

#[tokio::test]
async fn ask_before_join_refuses_until_approved() {
    let pending = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&pending);
    let approvals = JoinApprovals::with_timeout(
        move |p: &[claudette::relay::session::JoinRequest]| *seen.lock().unwrap() = p.to_vec(),
        Duration::from_secs(5),
    );
    let w = World::with_approvals(Some(Arc::clone(&approvals))).await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    w.grants.set_ask_before_join(true).unwrap();

    // Declined.
    let w = Arc::new(w);
    let attempt = tokio::spawn({
        let w = Arc::clone(&w);
        async move { w.connect().await.map(|_| ()) }
    });
    wait_until(|| !pending.lock().unwrap().is_empty()).await;
    let request = pending.lock().unwrap()[0].clone();
    // The prompt shows who, with the fingerprint to compare.
    assert_eq!(request.account_fingerprint, w.kim_fingerprint);
    assert_eq!(request.device_name, "Kim's laptop");
    assert_eq!(request.role, Role::Viewer);
    assert!(
        w.acceptor.registry().list().is_empty(),
        "no session before approval"
    );
    assert!(approvals.answer(&request.id, false));
    assert_eq!(
        attempt.await.unwrap().unwrap_err(),
        SessionError::Denied(DenyReason::UserDeclined)
    );

    // Approved.
    let attempt = tokio::spawn({
        let w = Arc::clone(&w);
        async move { w.connect().await.map(|t| t.session_id()) }
    });
    wait_until(|| !pending.lock().unwrap().is_empty()).await;
    let id = pending.lock().unwrap()[0].id.clone();
    assert!(approvals.answer(&id, true));
    attempt.await.unwrap().expect("approved connect");
    assert_eq!(w.acceptor.registry().list().len(), 1);
}

#[tokio::test]
async fn ask_before_join_with_nobody_to_ask_refuses() {
    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    w.grants.set_ask_before_join(true).unwrap();
    assert_eq!(
        w.connect().await.unwrap_err(),
        SessionError::Denied(DenyReason::UserDeclined)
    );
}

#[tokio::test]
async fn an_invite_creates_a_grant_only_once_the_host_confirms() {
    let w = World::new().await;
    let invite = Uuid::new_v4();
    let a_only = || GrantScope::Targets {
        targets: vec![GrantTarget::Workspace("wa".into())],
    };
    let expires = claudette::relay::encoding::now_ms() + 60_000;
    // D67: an invite to chosen workspaces proposes Viewer at most.
    assert_eq!(
        w.grants
            .propose_for_invite(invite, Role::Collaborator, a_only(), expires)
            .unwrap_err(),
        GrantError::ScopedRoleTooHigh(Role::Collaborator)
    );
    w.grants
        .propose_for_invite(invite, Role::Viewer, a_only(), expires)
        .unwrap();
    // Accepting alone grants nothing.
    assert_eq!(
        w.connect().await.unwrap_err(),
        SessionError::Denied(DenyReason::NoAccess)
    );
    // A confirmation with the wrong fingerprint grants nothing either.
    assert_eq!(
        w.grants
            .confirm_invite(invite, w.kim_account, "1", None, None, None)
            .unwrap_err(),
        GrantError::FingerprintMismatch
    );
    let grant = w
        .grants
        .confirm_invite(invite, w.kim_account, &w.kim_fingerprint, None, None, None)
        .unwrap();
    assert_eq!(grant.role, Role::Viewer);
    assert!(
        w.grants.invite_proposal(invite).unwrap().is_none(),
        "used up"
    );
    let t = w.connect().await.unwrap();
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));
}

/// #1128: a team invite's proposal records its team and target, so the
/// host can match the teammate who joined, and lists until confirmed. The
/// D67 cap and the targets are checked before the invite is created
/// (`check_proposal`), and again when the proposal is written.
#[tokio::test]
async fn a_team_invite_proposal_names_its_team_and_target() {
    let w = World::new().await;
    let a_only = || GrantScope::Targets {
        targets: vec![GrantTarget::Workspace("wa".into())],
    };
    for role in [
        Role::Collaborator,
        Role::Approver,
        Role::Operator,
        Role::Owner,
    ] {
        assert_eq!(
            w.grants.check_proposal(role, &a_only()).unwrap_err(),
            GrantError::ScopedRoleTooHigh(role)
        );
        w.grants
            .check_proposal(role, &GrantScope::WholeMachine)
            .unwrap();
    }
    w.grants.check_proposal(Role::Viewer, &a_only()).unwrap();
    assert_eq!(
        w.grants
            .check_proposal(
                Role::Viewer,
                &GrantScope::Targets {
                    targets: vec![GrantTarget::Workspace("nope".into())],
                },
            )
            .unwrap_err(),
        GrantError::UnknownTarget("nope".into())
    );

    let (invite, team) = (Uuid::new_v4(), Uuid::new_v4());
    let expires = claudette::relay::encoding::now_ms() + 60_000;
    assert_eq!(
        w.grants
            .propose_for_team_invite(
                invite,
                team,
                Some(w.kim_account),
                &[],
                Role::Collaborator,
                a_only(),
                expires,
            )
            .unwrap_err(),
        GrantError::ScopedRoleTooHigh(Role::Collaborator)
    );
    assert!(w.grants.open_proposals().unwrap().is_empty());
    let p = w
        .grants
        .propose_for_team_invite(
            invite,
            team,
            Some(w.kim_account),
            &[],
            Role::Viewer,
            a_only(),
            expires,
        )
        .unwrap();
    assert_eq!(p.team_id, Some(team.to_string()));
    assert_eq!(p.target_account_id, Some(w.kim_account.to_string()));
    assert_eq!(w.grants.open_proposals().unwrap(), vec![p.clone()]);
    // A link invite has no target; an expired proposal is not listed.
    let link_invite = Uuid::new_v4();
    w.grants
        .propose_for_team_invite(
            link_invite,
            team,
            None,
            &[],
            Role::Operator,
            GrantScope::WholeMachine,
            1,
        )
        .unwrap();
    assert_eq!(w.grants.open_proposals().unwrap(), vec![p]);
    // A targeted proposal confirms only its target, and only once the team
    // lists them.
    assert_eq!(
        w.grants
            .confirm_invite(invite, w.kim_account, &w.kim_fingerprint, None, None, None)
            .unwrap_err(),
        GrantError::NotInTeam
    );
    let grant = w
        .grants
        .confirm_invite(
            invite,
            w.kim_account,
            &w.kim_fingerprint,
            None,
            None,
            Some(&[w.kim_account]),
        )
        .unwrap();
    assert_eq!(grant.role, Role::Viewer);
    assert!(w.grants.open_proposals().unwrap().is_empty(), "used up");
}

/// #1268: "Confirm access" on a team invite grants only the person it was
/// for. A targeted proposal is for its target alone; a link's only for
/// someone the team lists now who was not a member when it was made.
#[tokio::test]
async fn a_team_invite_proposal_confirms_only_the_person_it_was_for() {
    let w = World::new().await;
    let team = Uuid::new_v4();
    let expires = claudette::relay::encoding::now_ms() + 60_000;
    let (sam, owner) = (Uuid::new_v4(), Uuid::new_v4());

    // Targeted at Sam: Kim, though in the team, is the wrong person.
    let targeted = Uuid::new_v4();
    w.grants
        .propose_for_team_invite(
            targeted,
            team,
            Some(sam),
            &[],
            Role::Viewer,
            GrantScope::WholeMachine,
            expires,
        )
        .unwrap();
    assert_eq!(
        w.grants
            .confirm_invite(
                targeted,
                w.kim_account,
                &w.kim_fingerprint,
                None,
                None,
                Some(&[sam, w.kim_account]),
            )
            .unwrap_err(),
        GrantError::WrongPerson
    );

    // A link made while Kim was already a member: not for Kim.
    let link = Uuid::new_v4();
    let p = w
        .grants
        .propose_for_team_invite(
            link,
            team,
            None,
            &[owner, w.kim_account],
            Role::Viewer,
            GrantScope::WholeMachine,
            expires,
        )
        .unwrap();
    assert_eq!(
        p.prior_member_ids,
        Some(vec![owner.to_string(), w.kim_account.to_string()])
    );
    assert_eq!(
        w.grants
            .confirm_invite(
                link,
                w.kim_account,
                &w.kim_fingerprint,
                None,
                None,
                Some(&[owner, w.kim_account]),
            )
            .unwrap_err(),
        GrantError::ExistingMember
    );
    assert!(w.grants.list().unwrap().is_empty(), "nothing granted");

    // A link made before Kim joined: Kim, once listed, may be confirmed;
    // not before.
    let fresh = Uuid::new_v4();
    w.grants
        .propose_for_team_invite(
            fresh,
            team,
            None,
            &[owner],
            Role::Viewer,
            GrantScope::WholeMachine,
            expires,
        )
        .unwrap();
    assert_eq!(
        w.grants
            .confirm_invite(
                fresh,
                w.kim_account,
                &w.kim_fingerprint,
                None,
                None,
                Some(&[owner]),
            )
            .unwrap_err(),
        GrantError::NotInTeam
    );
    // The fingerprint as typed: spacing does not matter.
    let typed = w.kim_fingerprint.replace(' ', "");
    let grant = w
        .grants
        .confirm_invite(
            fresh,
            w.kim_account,
            &typed,
            None,
            None,
            Some(&[owner, w.kim_account]),
        )
        .unwrap();
    assert_eq!(grant.role, Role::Viewer);
    // Refusals leave the proposal; only the confirmation uses it up.
    let mut open: Vec<_> = w
        .grants
        .open_proposals()
        .unwrap()
        .into_iter()
        .map(|p| p.invite_id)
        .collect();
    open.sort();
    let mut want = vec![targeted.to_string(), link.to_string()];
    want.sort();
    assert_eq!(open, want);
    // Dismissing drops one without granting.
    assert!(w.grants.discard_invite(link).unwrap());
    assert!(!w.grants.discard_invite(link).unwrap());
}

/// D67: until agents are confined, a grant of chosen workspaces or
/// repositories is Viewer at most; more needs the whole machine.
#[tokio::test]
async fn a_scoped_grant_is_viewer_only_until_agents_are_confined() {
    let w = World::new().await;
    let a_only = || GrantScope::Targets {
        targets: vec![GrantTarget::Workspace("wa".into())],
    };
    for role in [
        Role::Collaborator,
        Role::Approver,
        Role::Operator,
        Role::Owner,
    ] {
        let err = w
            .grants
            .grant(
                w.kim_account,
                &w.kim_fingerprint,
                role,
                a_only(),
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(err, GrantError::ScopedRoleTooHigh(role));
        assert!(err.to_string().contains("whole machine"), "{err}");
    }
    assert!(w.grants.get(w.kim_account).unwrap().is_none());
    // Raising a scoped grant is refused too; the whole machine may.
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    assert_eq!(
        w.grants
            .set_role(w.kim_account, Role::Operator, None)
            .unwrap_err(),
        GrantError::ScopedRoleTooHigh(Role::Operator)
    );
    w.grant_machine(Role::Collaborator);
    assert_eq!(
        w.grants.get(w.kim_account).unwrap().unwrap().role,
        Role::Collaborator
    );
}

/// D67, defence in depth: a scoped row above Viewer (written before the
/// cap, or by hand) is applied as Viewer.
#[tokio::test]
async fn an_existing_scoped_grant_above_viewer_is_applied_as_viewer() {
    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let db = Database::open(&w.db_path).unwrap();
    let mut row = db
        .relay_grant_get(ORIGIN, &w.kim_account.to_string())
        .unwrap()
        .unwrap();
    row.role = "operator".into();
    db.relay_grant_put(&row).unwrap();
    let t = w.connect().await.unwrap();
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));
    let v = call(&t, "spawn_pty", json!({"workspace_id": "wa"})).await;
    assert!(refused(&v), "{v}");
    assert_eq!(w.acceptor.registry().list()[0].role, Role::Viewer);
}

/// Finding 1: inside a granted worktree, a diff request cannot name a
/// revision that reaches another branch.
#[tokio::test]
async fn a_viewer_cannot_read_another_branch_through_a_diff() {
    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let t = w.connect().await.unwrap();
    let wt = w.wt_a.to_string_lossy().into_owned();
    let leaks = |v: &Value| v.to_string().contains("SECRET-BRANCH-CONTENT");

    // The caller's merge base is replaced with the workspace's own.
    for layer in [Value::Null, json!("committed")] {
        let v = call(
            &t,
            "load_file_diff",
            json!({"worktree_path": wt, "file_path": "secret.txt", "merge_base": "secret", "diff_layer": layer}),
        )
        .await;
        assert!(!refused(&v), "{v}");
        assert!(!leaks(&v), "{layer}: {v}");
    }
    let sent = w.calls_of("load_file_diff");
    assert!(
        sent.iter().all(|p| p["merge_base"] == w.main_commit),
        "{sent:?}"
    );

    // Commits: a full id, on this branch, and a plain file name.
    let short = &w.secret_commit[..7];
    for (commit, file) in [
        (short, "secret.txt"),
        (&w.main_commit[..7], "README.md"),
        (short, "*"),
        (w.secret_commit.as_str(), "secret.txt"),
        (w.main_commit.as_str(), "*"),
        (w.main_commit.as_str(), ":(top)secret.txt"),
    ] {
        let v = call(
            &t,
            "load_commit_file_diff",
            json!({"worktree_path": wt, "commit_hash": commit, "file_path": file}),
        )
        .await;
        assert!(refused(&v), "{commit} {file}: {v}");
        assert!(!leaks(&v), "{v}");
    }
    assert!(w.calls_of("load_commit_file_diff").is_empty());
    let v = call(
        &t,
        "load_commit_file_diff",
        json!({"worktree_path": wt, "commit_hash": w.main_commit, "file_path": "README.md"}),
    )
    .await;
    assert!(!refused(&v), "{v}");
    assert!(v.to_string().contains("readme"), "{v}");
}

/// Finding 4: removing a person, or taking the whole machine away, stops
/// the agents their sessions started.
#[tokio::test]
async fn losing_access_stops_the_agents_a_person_started() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    let t = w.connect().await.unwrap();
    let v = call(
        &t,
        "send_chat_message",
        json!({"chat_session_id": w.chat_b, "content": "hi"}),
    )
    .await;
    assert!(!refused(&v), "{v}");
    assert_eq!(
        w.acceptor.registry().all()[0].prompted_chats(),
        vec![w.chat_b.clone()]
    );
    // Narrowed to A (Viewer, D67): the agent in B is stopped.
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    wait_until(|| {
        w.calls_of("stop_agent")
            .iter()
            .any(|p| p["chat_session_id"] == w.chat_b.as_str())
    })
    .await;

    // Back to the whole machine, prompt A, then removal stops it.
    w.grant_machine(Role::Collaborator);
    let v = call(
        &t,
        "send_chat_message",
        json!({"chat_session_id": w.chat_a, "content": "hi"}),
    )
    .await;
    assert!(!refused(&v), "{v}");
    w.grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    wait_until(|| {
        w.calls_of("stop_agent")
            .iter()
            .any(|p| p["chat_session_id"] == w.chat_a.as_str())
    })
    .await;
}

/// A photo send is a prompt: the relay tracks the chat it started, so
/// taking access away stops that agent too.
#[tokio::test]
async fn a_photo_send_is_tracked_like_a_prompt() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    let t = w.connect().await.unwrap();
    let v = call(
        &t,
        "send_chat_photos",
        json!({
            "chat_session_id": w.chat_b,
            "content": "hi",
            "message_id": "m1",
            "photos": [],
        }),
    )
    .await;
    assert!(!refused(&v), "{v}");
    assert_eq!(
        w.acceptor.registry().all()[0].prompted_chats(),
        vec![w.chat_b.clone()]
    );
    w.grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    wait_until(|| {
        w.calls_of("stop_agent")
            .iter()
            .any(|p| p["chat_session_id"] == w.chat_b.as_str())
    })
    .await;
}

async fn spawn_run(t: &RelayTransport, task: &str) {
    let params = json!({"factory_id": "f", "task_id": task, "role_id": "implement"});
    let v = call(t, "factory_run_spawn", params).await;
    assert_eq!(v["result"]["run"]["id"], format!("run-{task}"), "{v}");
}

/// The runs the host was asked to stop, in order.
fn stopped_runs(w: &World) -> Vec<String> {
    w.calls_of("factory_run_stop")
        .iter()
        .map(|p| p["run_id"].as_str().unwrap().to_string())
        .collect()
}

/// #1210: removing an Owner, or taking the whole machine away, stops the
/// factory runs their session started. Runs of another person's session
/// and the host user's own runs are left alone, and the stop never counts
/// as the factory owner's.
#[tokio::test]
async fn losing_access_stops_the_factory_runs_a_person_started() {
    let w = World::new().await;
    w.grant_machine(Role::Owner);
    let (dev, account) = w.add_person(Role::Viewer);
    let log = VerifiedLog::verify(account, &w.relay.log(account)).unwrap();
    w.grants
        .grant(
            account,
            &log.account_fingerprint(),
            Role::Owner,
            GrantScope::WholeMachine,
            None,
            None,
        )
        .unwrap();
    let other = w.connect_as(&dev).await.unwrap();
    spawn_run(&other, "other").await;

    let t = w.connect().await.unwrap();
    spawn_run(&t, "one").await;
    // Narrowed to A: the run is stopped, the session goes on.
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    wait_until(|| stopped_runs(&w) == ["run-one"]).await;

    // Back to the whole machine, another run, then removal stops it.
    w.grant_machine(Role::Owner);
    spawn_run(&t, "two").await;
    w.grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    wait_until(|| stopped_runs(&w) == ["run-one", "run-two"]).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(stopped_runs(&w), ["run-one", "run-two"]);
    for caller in w.host.stop_callers.lock().unwrap().iter() {
        assert!(caller.host_cleanup, "{caller:?}");
        assert!(!caller.is_owner_acting(), "{caller:?}");
    }
}

/// A factory led from workspace `ws`, started by `starter`.
fn factory_of(w: &World, ws: &str, starter: &Starter) -> String {
    let new = NewFactory {
        repository_id: if ws == "wa" { "ra" } else { "rb" }.into(),
        lead_workspace_id: ws.into(),
        lead_session_id: None,
        name: "F".into(),
        goal: "G".into(),
        recipe: claudette::factory::recipe::default_recipe(),
        permissions: Default::default(),
        max_workers: 2,
        budget_usd: None,
        delivery_mode: None,
        integration_branch: None,
    };
    let lead = NewLeadRun {
        role_id: "lead".into(),
        agent: Default::default(),
        permission: "full".into(),
        chat_session_id: "lead-s".into(),
        choice_reason: None,
    };
    let db = Database::open(&w.db_path).unwrap();
    let made = create_factory_started_by(&db, new, Vec::new(), lead, None, starter);
    made.unwrap().0.id
}

/// #1210 (D102): the factory a removed person started is paused before
/// any of their runs is asked to stop, and before `revoke` returns, so a
/// slow stop delays nothing. The starter is what their session's
/// authenticated caller says it is.
#[tokio::test]
async fn removing_a_person_pauses_their_factory_before_stopping_their_runs() {
    let w = World::new().await;
    w.grant_machine(Role::Owner);
    let t = w.connect().await.unwrap();
    spawn_run(&t, "one").await;
    let caller = w.host.spawn_callers.lock().unwrap()[0].clone();
    let kim = Starter::from_caller(&caller).unwrap();
    assert_eq!(
        kim,
        Starter::Person(PersonKey {
            relay_origin: w.origin.as_str().into(),
            account_id: w.kim_account.to_string(),
            account_fingerprint: w.kim_fingerprint.clone(),
        })
    );
    let theirs = factory_of(&w, "wa", &kim);
    let mine = factory_of(&w, "wb", &Starter::Local);

    let told = Arc::new(Mutex::new(Vec::new()));
    let tell = Arc::clone(&told);
    let grants = w
        .grants
        .clone()
        .on_factories_paused(move |ids| tell.lock().unwrap().extend_from_slice(ids));
    let stuck = w.host.stopping.lock().await;
    grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    assert_eq!(active_factories(&w.db_path), std::slice::from_ref(&mine));
    assert_eq!(*told.lock().unwrap(), [theirs]);
    wait_until(|| stopped_runs(&w) == ["run-one"]).await;
    drop(stuck);
    assert_eq!(*w.host.active_at_stop.lock().unwrap(), [vec![mine]]);
}

/// The same for a person narrowed to one workspace, with no session open.
#[tokio::test]
async fn narrowing_a_person_with_no_session_pauses_their_factory() {
    let w = World::new().await;
    w.grant_machine(Role::Owner);
    let kim = Starter::Person(PersonKey {
        relay_origin: w.origin.as_str().into(),
        account_id: w.kim_account.to_string(),
        account_fingerprint: w.kim_fingerprint.clone(),
    });
    let theirs = factory_of(&w, "wa", &kim);
    // A lesser role over the whole machine pauses nothing (D102 part 2).
    w.grants
        .set_role(w.kim_account, Role::Viewer, Some(w.acceptor.registry()))
        .unwrap();
    assert_eq!(active_factories(&w.db_path), [theirs]);
    assert!(w.acceptor.registry().list().is_empty());
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    assert!(active_factories(&w.db_path).is_empty());
}

/// Stopping a run, or a chat, can wait a long time for a factory agent to
/// start. Nothing else the removed person left waits for that: their
/// terminals close, and every other chat and run is asked to stop.
#[tokio::test]
async fn a_slow_stop_holds_up_no_other_cleanup() {
    let w = World::new().await;
    w.grant_machine(Role::Owner);
    let t = w.connect().await.unwrap();
    spawn_run(&t, "one").await;
    spawn_run(&t, "two").await;
    for chat in [&w.chat_a, &w.chat_b] {
        let prompt = json!({"chat_session_id": chat, "content": "hi"});
        assert!(!refused(&call(&t, "send_chat_message", prompt).await));
    }
    let pty = call(&t, "spawn_pty", json!({"workspace_id": "wa"})).await;
    let pty = pty["result"]["pty_id"].clone();
    assert!(pty.is_u64(), "{pty}");

    let stuck = w.host.stopping.lock().await;
    w.grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    let mut seen = (false, 0, 0);
    for _ in 0..250 {
        seen = (
            w.calls_of("close_pty").iter().any(|p| p["pty_id"] == pty),
            w.calls_of("stop_agent").len(),
            stopped_runs(&w).len(),
        );
        if seen == (true, 2, 2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The terminal has to close before the test can end, pass or fail.
    drop(stuck);
    wait_until(|| w.calls_of("close_pty").iter().any(|p| p["pty_id"] == pty)).await;
    assert_eq!(seen, (true, 2, 2), "terminal, chats, runs");
}

/// #1210: a run still starting when its person is removed is stopped once
/// it has started, since the cleanup of the session could not know it.
#[tokio::test]
async fn a_factory_run_still_starting_at_removal_is_stopped() {
    let w = World::new().await;
    w.grant_machine(Role::Owner);
    let t = w.connect().await.unwrap();
    let starting = w.host.spawning.lock().await;
    let params = json!({"factory_id": "f", "task_id": "late", "role_id": "implement"});
    let request = tokio::spawn(async move {
        let _ = t
            .send(json!({"method": "factory_run_spawn", "params": params}))
            .await;
    });
    wait_until(|| !w.calls_of("factory_run_spawn").is_empty()).await;
    w.grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    wait_until(|| w.acceptor.registry().list().is_empty()).await;
    assert!(stopped_runs(&w).is_empty(), "nothing to stop yet");
    drop(starting);
    wait_until(|| stopped_runs(&w) == ["run-late"]).await;
    let _ = request.await;
}

/// #1210: a person who only disconnects leaves their factory runs going.
#[tokio::test]
async fn disconnecting_leaves_factory_runs_going() {
    let w = World::new().await;
    w.grant_machine(Role::Owner);
    let t = w.connect().await.unwrap();
    spawn_run(&t, "one").await;
    drop(t);
    // Past the grace period: the session is gone.
    wait_until(|| w.acceptor.registry().list().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(stopped_runs(&w).is_empty(), "{:?}", stopped_runs(&w));
}

/// C2: a scoped terminal with no cwd starts in its worktree on the
/// standalone host (which would otherwise use its own directory).
#[tokio::test]
async fn a_scoped_terminal_with_no_cwd_starts_in_the_worktree_on_the_standalone_host() {
    let w = World::new().await;
    let caller = claudette::remote_access::CallerContext::relay_session(
        "s1",
        "Kim's laptop",
        Role::Operator,
        Arc::new(claudette::remote_access::scope::Scope::Granted {
            workspaces: ["wa".to_string()].into(),
            repositories: Default::default(),
        }),
        "dev",
        "acct",
    );
    let host = StandaloneHost {
        state: Arc::clone(&w.state),
    };
    let call = claudette_server::host::authorize_session_call(
        &host,
        &caller,
        "spawn_pty",
        json!({"workspace_id": "wa"}),
        &|_| false,
    )
    .await
    .unwrap();
    let wt = std::fs::canonicalize(&w.wt_a).unwrap();
    assert_eq!(call.params()["cwd"], wt.to_string_lossy().as_ref());
    let out = host.dispatch(call).await.unwrap();
    let pty = out["pty_id"].as_u64().expect("a terminal");
    let close = claudette_server::host::authorize_session_call(
        &host,
        &caller,
        "close_pty",
        json!({"pty_id": pty}),
        &|id| id == pty,
    )
    .await
    .unwrap();
    host.dispatch(close).await.unwrap();
}

/// Finding 8: a connect waiting for the host user's approval does not
/// hold one of the slots for offers being verified, so a host with its
/// approvals full still answers the next connect.
#[tokio::test]
async fn connects_waiting_for_approval_do_not_hold_verification_slots() {
    use claudette::relay::session::acceptor::MAX_VERIFYING_OFFERS;
    let pending = Arc::new(Mutex::new(0usize));
    let seen = Arc::clone(&pending);
    let approvals = JoinApprovals::with_timeout(
        move |p: &[claudette::relay::session::JoinRequest]| *seen.lock().unwrap() = p.len(),
        Duration::from_secs(60),
    );
    let w = Arc::new(World::with_approvals(Some(approvals)).await);
    w.grants.set_ask_before_join(true).unwrap();
    let mut waiting = Vec::new();
    for _ in 0..MAX_VERIFYING_OFFERS {
        let (dev, _) = w.add_person(Role::Viewer);
        let w = Arc::clone(&w);
        waiting.push(tokio::spawn(
            async move { w.connect_as(&dev).await.map(|_| ()) },
        ));
    }
    wait_until(|| *pending.lock().unwrap() == MAX_VERIFYING_OFFERS).await;
    // Kim needs no approval; her offer must still be verified.
    w.grants.set_ask_before_join(false).unwrap();
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    w.connect().await.expect("answered while approvals wait");
    for task in waiting {
        task.abort();
    }
}

/// #1178: only the chat the host acted on is recorded, so a second
/// spelling naming another chat is not stopped on revoke.
#[tokio::test]
async fn a_second_spelling_naming_another_chat_is_not_stopped() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    let t = w.connect().await.unwrap();
    let v = call(
        &t,
        "send_chat_message",
        json!({"chat_session_id": w.chat_a, "session_id": w.chat_b, "content": "hi"}),
    )
    .await;
    assert!(!refused(&v), "{v}");
    assert_eq!(
        w.acceptor.registry().all()[0].prompted_chats(),
        vec![w.chat_a.clone()]
    );
    w.grants
        .revoke(w.kim_account, Some(w.acceptor.registry()))
        .unwrap();
    wait_until(|| {
        w.calls_of("stop_agent")
            .iter()
            .any(|p| p["chat_session_id"] == w.chat_a.as_str())
    })
    .await;
    assert!(
        !w.calls_of("stop_agent")
            .iter()
            .any(|p| p["chat_session_id"] == w.chat_b.as_str()),
        "{:?}",
        w.calls_of("stop_agent")
    );
}

/// `capabilities` tells a person the role their requests are checked with
/// (#1203), read per request like the role itself: a live downgrade shows
/// on the next call, a scoped grant reads as the role alone (never its
/// workspaces or repositories), and a revoked person gets no reply.
#[tokio::test]
async fn capabilities_tells_a_guest_its_current_role_and_nothing_of_its_grant() {
    let w = World::new().await;
    w.grant_machine(Role::Operator);
    let t = w.connect().await.unwrap();
    let caps = call(&t, "capabilities", json!({})).await;
    assert_eq!(caps["result"]["role"], "operator", "{caps}");
    assert_eq!(caps["result"]["host_kind"], "server", "{caps}");

    let mut role = t.role();
    w.grants
        .set_role(w.kim_account, Role::Viewer, Some(w.acceptor.registry()))
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        role.wait_for(|r| *r == Some(Role::Viewer)),
    )
    .await
    .expect("role_changed")
    .unwrap();
    let caps = call(&t, "capabilities", json!({})).await;
    assert_eq!(caps["result"]["role"], "viewer", "{caps}");

    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let caps = call(&t, "capabilities", json!({})).await;
    let mut keys: Vec<&str> = caps["result"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "app_version",
            "features",
            "host_kind",
            "methods",
            "protocol",
            "remote_protocol",
            "role",
            "version"
        ],
        "{caps}"
    );
    assert_eq!(caps["result"]["role"], "viewer");

    assert!(
        w.grants
            .revoke(w.kim_account, Some(w.acceptor.registry()))
            .unwrap()
    );
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::ACCESS_REVOKED)
    );
    match t
        .send(json!({"method": "capabilities", "params": {}}))
        .await
    {
        Err(_) => {}
        Ok(v) => assert!(
            v.get("result").is_none(),
            "a revoked guest was answered: {v}"
        ),
    }
}

/// A scoped row stored above Viewer is applied as Viewer, and
/// `capabilities` reports the applied role, not the stored one.
#[tokio::test]
async fn capabilities_reports_the_applied_role_of_a_capped_grant() {
    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let db = Database::open(&w.db_path).unwrap();
    let mut row = db
        .relay_grant_get(ORIGIN, &w.kim_account.to_string())
        .unwrap()
        .unwrap();
    row.role = "operator".into();
    db.relay_grant_put(&row).unwrap();
    let t = w.connect().await.unwrap();
    let caps = call(&t, "capabilities", json!({})).await;
    assert_eq!(caps["result"]["role"], "viewer", "{caps}");
}

/// #1149: the relay is untrusted, so a root it made up ends a teammate's
/// session but must not kill the work it started. Only a verified
/// revocation or the host user taking access away does that.
#[tokio::test]
async fn a_forged_root_ends_a_teammates_session_but_not_their_agent() {
    let w = World::new().await;
    w.grant_machine(Role::Collaborator);
    let t = w.connect().await.unwrap();
    let v = call(
        &t,
        "send_chat_message",
        json!({"chat_session_id": w.chat_a, "content": "hi"}),
    )
    .await;
    assert!(!refused(&v), "{v}");
    assert_eq!(
        w.acceptor.registry().all()[0].prompted_chats(),
        vec![w.chat_a.clone()]
    );
    // Her turn runs (a stand-in process), with a prompt queued behind it.
    let mut turn = claudette::process::command("sleep")
        .arg("60")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    w.state.agents.write().await.insert(
        w.chat_a.clone(),
        AgentSessionState {
            workspace_id: "wa".into(),
            session_id: "s".into(),
            turn_count: 1,
            active_pid: turn.id(),
            custom_instructions: None,
            session_resolved_env: Default::default(),
            persistent_session: None,
            pending_permissions: Default::default(),
            pending_message_queue: [QueuedMessage {
                content: "next".into(),
                message_id: None,
                mentioned_files: Vec::new(),
            }]
            .into(),
            queue_ticket: None,
            spawn_signature: String::new(),
            session_allowed_tools: Vec::new(),
            session_plan_mode: false,
            session_exited_plan: false,
        },
    );

    // The relay swaps Kim's log for one under its own key and says so.
    let m = identity();
    w.relay.set_log(
        w.kim_account,
        vec![root_entry(&m, w.kim_account, DeviceKind::Desktop, "Kim's laptop", 1).unwrap()],
    );
    w.relay.announce_log_updated(w.kim_account);
    assert_eq!(
        ended_reason(&t).await.as_deref(),
        Some(end_reason::DEVICE_LOG_ROLLBACK)
    );
    assert!(w.acceptor.registry().list().is_empty());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(w.calls_of("stop_agent").is_empty(), "the agent goes on");
    assert!(turn.try_wait().unwrap().is_none(), "the turn still runs");
    let agents = w.state.agents.read().await;
    assert_eq!(agents[&w.chat_a].active_pid, turn.id());
    assert_eq!(agents[&w.chat_a].pending_message_queue.len(), 1, "queue");
}

/// A teammate's (cross-account) session counts its path on the guest,
/// as an own-device session does (#1130). This covers the session-level
/// metering; `RelayControl::connect_to_contact` turns recording on with
/// the same `RelayTransport::record_paths` call, which no in-process
/// harness reaches (none runs a full session through `RelayControl`).
#[tokio::test]
async fn a_teammate_session_counts_its_path_on_the_guest() {
    use claudette::relay::path_stats::{PathStatsRecorder, RelayPathKind, RelaySessionSide};

    let w = World::new().await;
    w.grant(Role::Viewer, vec![GrantTarget::Workspace("wa".into())]);
    let guest_stats = PathStatsRecorder::unstarted(&w._dir.path().join("guest.db"));
    let t = w.connect().await.unwrap();
    t.record_paths(&guest_stats);
    let _ = call(&t, "load_initial_data", json!({})).await;
    let id = t.session_id();
    assert!(w.acceptor.registry().end_by_host(&id));
    ended_reason(&t).await;
    drop(t);

    let deltas = guest_stats.take_pending();
    assert!(!deltas.is_empty(), "the guest recorded the session");
    assert!(deltas.iter().all(|d| d.side == RelaySessionSide::Guest));
    let row = &deltas[0].session_id;
    assert!(deltas.iter().all(|d| &d.session_id == row), "one row");
    assert_ne!(*row, id.to_string(), "stored under its own id");
    let pipe = RelayPathKind::Pipe.index();
    let (bytes_in, bytes_out) = deltas.iter().fold((0, 0), |(i, o), d| {
        (i + d.paths[pipe].bytes_in, o + d.paths[pipe].bytes_out)
    });
    assert!(bytes_in > 0 && bytes_out > 0, "pipe bytes counted");
    assert_eq!(deltas.last().unwrap().last_path, RelayPathKind::Pipe);
    assert!(deltas.iter().any(|d| d.ended), "the end is recorded");
}
