//! Carrying out the stops of removed people's work (#1487), over a real
//! database, real grants and a real `server.toml`, with a host that records
//! what it is asked to stop.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::db::{Database, PersonGrantRow};
use claudette::factory::starter::{PersonKey, Starter};
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{AuthorizedCall, CallerContext, Role};
use claudette::remote_work::{ChatStart, PromptBy, Removed, StartedBy, Starts};
use claudette::scheduling::ScheduleTarget;
use claudette_server::RpcHost;
use claudette_server::auth::ServerConfig;
use claudette_server::host::{authorize_call, dispatch_attributed};
use claudette_server::remote_work::Remover;
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard, broadcast};

const ORIGIN: &str = "https://relay.example.com";
const HOST: &str = "server";

/// What a removal changed is kept per process until the host is told, so the
/// tests run one at a time.
static ONE_AT_A_TIME: AsyncMutex<()> = AsyncMutex::const_new(());

struct Host {
    db_path: PathBuf,
    calls: Mutex<Vec<(String, String)>>,
    /// How often each method still fails.
    failures: Mutex<HashMap<String, u32>>,
    /// Chats without an agent process.
    dead: Mutex<HashSet<String>>,
    removed: Mutex<Vec<Removed>>,
    /// Held by a test to keep a prompt on its way.
    prompting: AsyncMutex<()>,
}

#[async_trait::async_trait]
impl RpcHost for Host {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        let method = call.method().to_string();
        if method == "stop_agent" {
            // No more than it needs, and never as the owner's own stop.
            let caller = call.caller();
            assert_eq!((caller.role, caller.host_cleanup), (Role::Approver, true));
        }
        let id = ["chat_session_id", "run_id", "task_id"]
            .iter()
            .find_map(|k| call.params()[k].as_str())
            .unwrap_or_default()
            .to_string();
        self.calls
            .lock()
            .unwrap()
            .push((method.clone(), id.clone()));
        if let Some(left) = self.failures.lock().unwrap().get_mut(&method)
            && *left > 0
        {
            *left -= 1;
            return Err("database is locked".into());
        }
        match method.as_str() {
            "send_chat_message" => {
                let _on_its_way = self.prompting.lock().await;
                Ok(Value::Null)
            }
            "factory_run_spawn" => Ok(json!({"run": {"id": id}})),
            _ => Ok(Value::Null),
        }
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

    fn started_runs(&self, method: &str, result: &Value) -> Vec<String> {
        let id = result["run"]["id"].as_str().map(String::from);
        id.filter(|_| method == "factory_run_spawn")
            .into_iter()
            .collect()
    }

    async fn has_live_agent(&self, chat: &str) -> bool {
        !self.dead.lock().unwrap().contains(chat)
    }

    fn people_removed(&self, removed: &Removed) {
        self.removed.lock().unwrap().push(removed.clone());
    }
}

struct World {
    _dir: tempfile::TempDir,
    _alone: MutexGuard<'static, ()>,
    host: Arc<Host>,
    config: PathBuf,
}

const CHATS: [&str; 2] = ["chat-1", "chat-2"];

async fn world() -> World {
    let alone = ONE_AT_A_TIME.lock().await;
    let _ = claudette::remote_work::take_removed();
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute_batch(
            "INSERT INTO repositories (id, path, name) VALUES ('r', '/r', 'r');
         INSERT INTO workspaces (id, repository_id, name, branch_name)
           VALUES ('w', 'r', 'w', 'b');
         INSERT INTO chat_sessions (id, workspace_id, name)
           VALUES ('chat-1', 'w', '1'), ('chat-2', 'w', '2');",
        )
        .unwrap();
    admit(&db);
    let host = Arc::new(Host {
        db_path,
        calls: Mutex::default(),
        failures: Mutex::default(),
        dead: Mutex::default(),
        removed: Mutex::default(),
        prompting: AsyncMutex::new(()),
    });
    World {
        config: dir.path().join("server.toml"),
        _dir: dir,
        _alone: alone,
        host,
    }
}

fn admit(db: &Database) {
    db.relay_grant_put(&PersonGrantRow {
        relay_origin: ORIGIN.into(),
        account_id: "kim".into(),
        account_fingerprint: "fp-kim".into(),
        display_name: None,
        role: "owner".into(),
        whole_machine: true,
        targets: Vec::new(),
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .unwrap();
}

fn kim() -> CallerContext {
    CallerContext::relay_session("s", "l", Role::Owner, Arc::new(Scope::Machine), "d", "kim")
        .with_account_identity("fp-kim", None, false)
        .with_relay_origin(Some(ORIGIN.into()))
}

impl World {
    fn db(&self) -> Database {
        Database::open(&self.host.db_path).unwrap()
    }

    /// The app or server as it is after a (re)start.
    fn remover(&self) -> Remover {
        Remover::new(self.host.clone(), self.config.clone())
    }

    fn remove_kim(&self) {
        self.db().relay_grant_delete(ORIGIN, "kim").unwrap();
    }

    async fn call(&self, by: &CallerContext, method: &str, params: Value) -> Result<(), String> {
        let call = authorize_call(&*self.host, by, method, params)
            .await
            .map_err(|e| e.to_string())?;
        let result = dispatch_attributed(&*self.host, call).await;
        result.map(drop).map_err(|e| e.message)
    }

    async fn prompt(&self, by: &CallerContext, chat: &str) -> Result<(), String> {
        let params = json!({"chat_session_id": chat, "content": "hi"});
        self.call(by, "send_chat_message", params).await
    }

    async fn spawn(&self, by: &CallerContext, run: &str) {
        let params = json!({"factory_id": "f", "task_id": run, "role_id": "implement"});
        self.call(by, "factory_run_spawn", params).await.unwrap();
    }

    async fn owner_prompt(&self, chat: &str) {
        ChatStart::begin(&self.host.db_path, HOST, chat, PromptBy::Owner)
            .await
            .unwrap()
            .finish(true);
    }

    /// The chats and runs that were asked to stop, sorted.
    fn stopped(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .host
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "stop_agent" || m == "factory_run_stop")
            .map(|(_, id)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    fn fail(&self, method: &str, times: u32) {
        let mut failures = self.host.failures.lock().unwrap();
        failures.insert(method.into(), times);
    }
}

/// No session, no relay and another process than the one Kim used.
#[tokio::test]
async fn a_removal_after_a_restart_stops_what_the_person_started() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.spawn(&kim(), "run").await;
    w.remover().pass(true).await;
    assert!(w.stopped().is_empty());
    w.remove_kim();
    let mut remover = w.remover();
    remover.pass(true).await;
    assert_eq!(w.stopped(), ["chat-1", "run"]);
    // Once.
    remover.pass(true).await;
    w.remover().pass(true).await;
    assert_eq!(w.stopped().len(), 2);
}

/// An older version removed Kim, which asked for no stop. The paired devices
/// cannot be read, which must not hold this up.
#[tokio::test]
async fn a_removal_by_an_older_version_is_made_up_for_at_start() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    rusqlite::Connection::open(&w.host.db_path)
        .unwrap()
        .execute_batch("DELETE FROM relay_person_grants")
        .unwrap();
    std::fs::write(&w.config, "[auth").unwrap();
    assert!(w.db().requested_stops(HOST).unwrap().is_empty());
    w.remover().pass(false).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}

#[tokio::test]
async fn a_stop_that_fails_is_tried_again() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.spawn(&kim(), "run").await;
    w.fail("stop_agent", 2);
    w.fail("factory_run_stop", 1);
    w.remove_kim();
    let mut remover = w.remover();
    // Without being told again: what is left to do keeps it looking.
    for told in [true, false, false, false, false] {
        remover.pass(told).await;
    }
    let calls = w.stopped();
    assert_eq!(calls, ["chat-1", "chat-1", "chat-1", "run", "run"]);
}

/// The process died while the agent worked, or the agent ended. Stopping it
/// would only leave a note in the chat.
#[tokio::test]
async fn a_chat_without_an_agent_is_only_forgotten() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.host.dead.lock().unwrap().insert(CHATS[0].into());
    w.remove_kim();
    w.remover().pass(true).await;
    assert!(w.stopped().is_empty());
    assert!(w.db().requested_stops(HOST).unwrap().is_empty());
}

#[tokio::test]
async fn a_chat_or_run_the_owner_has_since_prompted_goes_on() {
    let w = world().await;
    for chat in CHATS {
        w.prompt(&kim(), chat).await.unwrap();
    }
    // One before the removal, one between it and the stop.
    w.owner_prompt(CHATS[0]).await;
    w.remove_kim();
    w.owner_prompt(CHATS[1]).await;
    w.remover().pass(true).await;
    assert!(w.stopped().is_empty(), "{:?}", w.stopped());
}

/// The owner's prompt is on its way when the stop comes: the stop waits, and
/// then finds that the chat is the owner's.
#[tokio::test]
async fn a_stop_never_hits_a_prompt_the_owner_is_sending() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.remove_kim();
    let sending = ChatStart::begin(&w.host.db_path, HOST, CHATS[0], PromptBy::Owner)
        .await
        .unwrap();
    let mut remover = w.remover();
    remover.pass(true).await;
    assert!(w.stopped().is_empty());
    sending.finish(true);
    remover.pass(false).await;
    assert!(w.stopped().is_empty());
}

/// Kim is removed while a prompt of theirs still starts its agent. A stop
/// then would find nothing to stop.
#[tokio::test]
async fn a_stop_waits_for_the_agent_it_is_to_stop() {
    let w = world().await;
    let on_its_way = w.host.prompting.lock().await;
    let caller = kim();
    let prompt = w.prompt(&caller, CHATS[0]);
    let removal = async {
        while w.host.calls.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        w.remove_kim();
        let mut remover = w.remover();
        remover.pass(true).await;
        assert!(w.stopped().is_empty());
        drop(on_its_way);
        remover
    };
    let (sent, mut remover) = tokio::join!(prompt, removal);
    sent.unwrap();
    remover.pass(false).await;
    assert_eq!(w.stopped(), ["chat-1"]);
    // And from then on nothing of Kim's starts.
    w.prompt(&caller, CHATS[0]).await.unwrap_err();
}

fn paired(config: &mut ServerConfig, name: &str) -> CallerContext {
    let pairing = config.auth.pairing_token.clone();
    let token = config.pair(&pairing, name).unwrap();
    config.session_caller(&token).unwrap()
}

#[tokio::test]
async fn revoking_a_paired_device_stops_its_runs_and_nobody_elses() {
    let w = world().await;
    let (phone, tablet) = ServerConfig::edit_file(&w.config, |c| {
        c.set_pairing_role(Role::Owner);
        (paired(c, "phone"), paired(c, "tablet"))
    })
    .unwrap();
    let mut remover = w.remover();
    remover.pass(false).await;
    w.spawn(&phone, "phones").await;
    w.spawn(&tablet, "tablets").await;
    w.prompt(&phone, CHATS[0]).await.unwrap();

    // Its role alone changes nothing (D102).
    let edit = |f: &dyn Fn(&mut ServerConfig)| ServerConfig::edit_file(&w.config, f).unwrap();
    edit(&|c| drop(c.set_device_role(&phone.session_id, Role::Viewer).unwrap()));
    remover.pass(false).await;
    // Nor does a file that cannot be read.
    let good = std::fs::read_to_string(&w.config).unwrap();
    std::fs::write(&w.config, "[auth").unwrap();
    remover.pass(false).await;
    std::fs::write(&w.config, good).unwrap();
    remover.pass(false).await;
    assert!(w.stopped().is_empty());

    // Revoked while neither the app nor a server runs.
    edit(&|c| drop(c.revoke_device(&phone.session_id).unwrap()));
    w.remover().pass(false).await;
    assert_eq!(w.stopped(), ["chat-1", "phones"]);
}

#[tokio::test]
async fn the_host_hears_of_disabled_routines() {
    let w = world().await;
    let db = w.db();
    let by = StartedBy::Remote(Starts {
        starter: Starter::Person(PersonKey {
            relay_origin: ORIGIN.into(),
            account_id: "kim".into(),
            account_fingerprint: "fp-kim".into(),
        }),
        takes_over: false,
    });
    db.schedule_by(HOST, &by, None, |db| {
        let target = ScheduleTarget::Session(CHATS[0].into());
        db.create_agent_cron_task(&target, None, "0 9 * * *", "p", true, None, None)
            .map_err(|e| e.to_string())
    })
    .unwrap();
    w.remove_kim();
    w.remover().pass(true).await;
    let heard = w.host.removed.lock().unwrap().clone();
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].routines, 1);
}

/// Real threads and connections: whichever comes first, an owner's prompt is
/// never stopped once it was sent, and Kim's never goes on unasked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removals_racing_prompts_stop_exactly_the_removed_persons() {
    let w = Arc::new(world().await);
    for round in 0..25 {
        w.host.calls.lock().unwrap().clear();
        admit(&w.db());
        w.prompt(&kim(), CHATS[0]).await.unwrap();
        let [one, two, three] = [(); 3].map(|()| Arc::clone(&w));
        let removal = tokio::spawn(async move {
            one.remove_kim();
            one.remover().pass(true).await;
        });
        let owner = tokio::spawn(async move {
            two.owner_prompt(CHATS[0]).await;
            let done = ("owner_done".to_string(), String::new());
            two.host.calls.lock().unwrap().push(done);
        });
        let theirs = tokio::spawn(async move { drop(three.prompt(&kim(), CHATS[1]).await) });
        for t in [removal, owner, theirs] {
            t.await.unwrap();
        }
        let mut remover = w.remover();
        for _ in 0..3 {
            remover.pass(true).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let calls = w.host.calls.lock().unwrap().clone();
        let at = |m: &str, id: &str| calls.iter().rposition(|(a, b)| a == m && b == id);
        if let Some(stop) = at("stop_agent", CHATS[0]) {
            let owner = at("owner_done", "").unwrap();
            assert!(stop < owner, "round {round}: {calls:?}");
        }
        if let Some(sent) = at("send_chat_message", CHATS[1]) {
            let stop = at("stop_agent", CHATS[1]);
            assert!(stop.is_some_and(|s| s > sent), "round {round}: {calls:?}");
        }
        assert!(w.db().requested_stops(HOST).unwrap().is_empty());
    }
}
