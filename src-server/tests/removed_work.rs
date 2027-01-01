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
    /// Held by a test to keep prompts waiting for their turn.
    turn: AsyncMutex<()>,
    /// Held by a test to keep a prompt on its way, once it is saved.
    prompting: AsyncMutex<()>,
    /// Held by a test to keep a stop on its way.
    stopping: AsyncMutex<()>,
    /// Held by a test to keep the stop of a run on its way.
    stopping_run: AsyncMutex<()>,
    /// Chats whose agent something else is starting.
    starting: Mutex<HashSet<String>>,
    /// How often the database was asked for.
    looks: std::sync::atomic::AtomicUsize,
    /// Runs that were stopped.
    settled: Mutex<HashSet<String>>,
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
        self.log(&method, &id);
        if self.fails(&method) {
            return Err("database is locked".into());
        }
        match method.as_str() {
            "send_chat_message" => {
                let _turn = self.turn.lock().await;
                let db = Database::open(&self.db_path).unwrap();
                claudette::remote_work::saving(&db, &id)?;
                drop(db);
                self.log("saved", &id);
                let _on_its_way = self.prompting.lock().await;
                self.dead.lock().unwrap().remove(&id);
                Ok(Value::Null)
            }
            "stop_agent" => {
                let _on_its_way = self.stopping.lock().await;
                Ok(Value::Null)
            }
            "factory_run_stop" => {
                let _on_its_way = self.stopping_run.lock().await;
                // As the desktop does: the run is settled, and an agent that
                // could not be stopped is only logged.
                if self.settled.lock().unwrap().insert(id.clone())
                    && let Ok(Some(chat)) = Database::open(&self.db_path).unwrap().run_chat(&id)
                    && !self.fails("stop_agent")
                {
                    self.dead.lock().unwrap().insert(chat);
                }
                Ok(Value::Null)
            }
            "factory_run_spawn" => {
                let db = Database::open(&self.db_path).unwrap();
                claudette::remote_work::run_planned(&db, &id)?;
                self.log("started", &id);
                Ok(json!({"run": {"id": id}}))
            }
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
        self.looks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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

    async fn is_starting_agent(&self, chat: &str) -> bool {
        self.starting.lock().unwrap().contains(chat)
    }

    async fn end_agent(&self, chat: &str) -> Result<(), String> {
        self.log("end_agent", chat);
        if self.fails("end_agent") {
            return Err("it still runs".into());
        }
        self.dead.lock().unwrap().insert(chat.into());
        Ok(())
    }

    fn people_removed(&self, removed: &Removed) {
        self.removed.lock().unwrap().push(removed.clone());
    }
}

impl Host {
    fn log(&self, what: &str, id: &str) {
        self.calls.lock().unwrap().push((what.into(), id.into()));
    }

    fn fails(&self, what: &str) -> bool {
        let mut failures = self.failures.lock().unwrap();
        let left = failures.get_mut(what).filter(|left| **left > 0);
        left.map(|left| *left -= 1).is_some()
    }

    /// Wait until the host was asked for `what` of `id`.
    async fn asked(&self, what: &str, id: &str) {
        let call = (what.to_string(), id.to_string());
        while !self.calls.lock().unwrap().contains(&call) {
            tokio::task::yield_now().await;
        }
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
    for account in ["kim", "lee"] {
        admit(&db, account);
    }
    let host = Arc::new(Host {
        db_path,
        calls: Mutex::default(),
        failures: Mutex::default(),
        dead: Mutex::default(),
        removed: Mutex::default(),
        turn: AsyncMutex::new(()),
        prompting: AsyncMutex::new(()),
        settled: Mutex::default(),
        looks: Default::default(),
        stopping: AsyncMutex::new(()),
        stopping_run: AsyncMutex::new(()),
        starting: Mutex::default(),
    });
    World {
        config: dir.path().join("server.toml"),
        _dir: dir,
        _alone: alone,
        host,
    }
}

fn admit(db: &Database, account: &str) {
    db.relay_grant_put(&PersonGrantRow {
        relay_origin: ORIGIN.into(),
        account_id: account.into(),
        account_fingerprint: format!("fp-{account}"),
        display_name: None,
        role: "owner".into(),
        whole_machine: true,
        targets: Vec::new(),
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .unwrap();
}

fn guest(account: &str) -> CallerContext {
    CallerContext::relay_session(
        "s",
        "l",
        Role::Owner,
        Arc::new(Scope::Machine),
        "d",
        account,
    )
    .with_account_identity(format!("fp-{account}"), None, false)
    .with_relay_origin(Some(ORIGIN.into()))
}

fn kim() -> CallerContext {
    guest("kim")
}

/// The machine owner's own phone, over the relay.
fn own_phone() -> CallerContext {
    CallerContext::relay_session("o", "p", Role::Owner, Arc::new(Scope::Machine), "o", "me")
        .with_account_identity("fp-me", None, true)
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

    fn remove(&self, account: &str) {
        self.db().relay_grant_delete(ORIGIN, account).unwrap();
    }

    fn remove_kim(&self) {
        self.remove("kim");
    }

    /// Runs in a chat, by id and status.
    fn runs(&self, chat: &str, runs: &[(&str, &str)]) {
        let db = rusqlite::Connection::open(&self.host.db_path).unwrap();
        db.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        for (id, status) in runs {
            db.execute(
                "INSERT INTO factory_runs (id, factory_id, role, role_kind, chat_session_id,
                   status, created_at) VALUES (?1, 'f', 'implement', 'worker', ?2, ?3, '0')",
                [id, &chat, status],
            )
            .unwrap();
        }
    }

    fn count(&self, what: &str) -> usize {
        let calls = self.host.calls.lock().unwrap();
        calls.iter().filter(|(m, _)| m == what).count()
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
        admit(&w.db(), "kim");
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
        if let Some(sent) = at("saved", CHATS[1]) {
            let stop = at("stop_agent", CHATS[1]);
            assert!(stop.is_some_and(|s| s > sent), "round {round}: {calls:?}");
        }
        assert!(w.db().requested_stops(HOST).unwrap().is_empty());
    }
}

/// Kim prompts the chat while the stop that Lee's removal asked for is on its
/// way. The end of that stop must not forget Kim's work.
#[tokio::test]
async fn a_prompt_during_the_stop_of_another_persons_is_still_known() {
    let w = world().await;
    w.prompt(&guest("lee"), CHATS[0]).await.unwrap();
    w.remove("lee");
    let on_its_way = w.host.stopping.lock().await;
    let mut remover = w.remover();
    let caller = kim();
    let kims = async {
        w.host.asked("stop_agent", CHATS[0]).await;
        w.prompt(&caller, CHATS[0]).await.unwrap();
        drop(on_its_way);
    };
    tokio::join!(remover.pass(true), kims);
    assert_eq!(w.stopped(), ["chat-1"]);
    // Nothing of Lee's is left, and removing Kim stops it again.
    remover.pass(true).await;
    assert_eq!(w.stopped(), ["chat-1"]);
    w.prompt(&caller, CHATS[0]).await.unwrap();
    w.remove_kim();
    remover.pass(true).await;
    assert_eq!(w.stopped(), ["chat-1", "chat-1"]);
}

/// As above, but Kim is removed before the stop is over: that stop came too
/// early for Kim's agent.
#[tokio::test]
async fn a_removal_during_a_stop_asks_for_another() {
    let w = world().await;
    w.prompt(&guest("lee"), CHATS[0]).await.unwrap();
    w.remove("lee");
    let on_its_way = w.host.stopping.lock().await;
    let mut remover = w.remover();
    let caller = kim();
    let kims = async {
        w.host.asked("stop_agent", CHATS[0]).await;
        w.prompt(&caller, CHATS[0]).await.unwrap();
        w.remove_kim();
        drop(on_its_way);
    };
    tokio::join!(remover.pass(true), kims);
    w.host.dead.lock().unwrap().clear();
    remover.pass(true).await;
    assert_eq!(w.stopped(), ["chat-1", "chat-1"]);
}

/// Prompts wait for each other. Kim's was sent before the owner's was saved,
/// but comes after it, so the chat is Kim's again.
#[tokio::test]
async fn a_prompt_behind_the_owners_is_still_its_persons() {
    let w = world().await;
    let on_its_way = w.host.turn.lock().await;
    let caller = kim();
    let owners = async {
        w.host.asked("send_chat_message", CHATS[0]).await;
        let start = ChatStart::begin(&w.host.db_path, HOST, CHATS[0], PromptBy::Owner)
            .await
            .unwrap();
        start.saving(&w.db()).unwrap();
        start.finish(true);
        drop(on_its_way);
    };
    let (sent, ()) = tokio::join!(w.prompt(&caller, CHATS[0]), owners);
    sent.unwrap();
    w.remove_kim();
    w.remover().pass(true).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}

/// The same when Kim's is saved after the owner's, but before the owner's is
/// reported as delivered.
#[tokio::test]
async fn a_prompt_before_the_owners_is_reported_is_still_its_persons() {
    let w = world().await;
    let start = ChatStart::begin(&w.host.db_path, HOST, CHATS[0], PromptBy::Owner)
        .await
        .unwrap();
    start.saving(&w.db()).unwrap();
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    start.finish(true);
    w.remove_kim();
    w.remover().pass(true).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}

/// The other way round: Kim's was saved first, so the chat is the owner's,
/// whenever Kim's is reported as delivered.
#[tokio::test]
async fn a_prompt_before_the_owners_does_not_take_the_chat_back() {
    let w = world().await;
    let kims = ChatStart::begin(&w.host.db_path, HOST, CHATS[0], by("kim"))
        .await
        .unwrap();
    kims.saving(&w.db()).unwrap();
    w.prompt(&own_phone(), CHATS[0]).await.unwrap();
    kims.finish(true);
    w.remove_kim();
    w.remover().pass(true).await;
    assert!(w.stopped().is_empty());
}

fn by(account: &str) -> PromptBy {
    PromptBy::Remote(Starts {
        starter: Starter::from_caller(&guest(account)).unwrap(),
        takes_over: false,
    })
}

/// Kim is removed while a prompt of theirs waits for its turn.
#[tokio::test]
async fn a_waiting_prompt_of_a_removed_person_is_not_sent() {
    let w = world().await;
    let on_its_way = w.host.turn.lock().await;
    let caller = kim();
    let removal = async {
        w.host.asked("send_chat_message", CHATS[0]).await;
        w.remove_kim();
        drop(on_its_way);
    };
    let (sent, ()) = tokio::join!(w.prompt(&caller, CHATS[0]), removal);
    sent.unwrap_err();
    assert_eq!(w.count("saved"), 0);
    w.remover().pass(true).await;
    assert!(w.db().requested_stops(HOST).unwrap().is_empty());
}

/// Only the stop of the agent fails. The run is settled and the call says
/// that all is well, so the agent itself has to be looked at.
#[tokio::test]
async fn a_run_is_not_forgotten_while_its_agent_runs() {
    let w = world().await;
    w.runs(CHATS[0], &[("run", "running")]);
    w.spawn(&kim(), "run").await;
    w.remove_kim();
    w.fail("stop_agent", 1);
    w.fail("end_agent", 2);
    let mut remover = w.remover();
    for tries in 1..=3 {
        assert!(!w.db().requested_stops(HOST).unwrap().is_empty());
        remover.pass(false).await;
        assert_eq!(w.count("end_agent"), tries);
    }
    assert!(w.host.dead.lock().unwrap().contains(CHATS[0]));
    assert!(w.db().requested_stops(HOST).unwrap().is_empty());
}

/// Kim's run ended, and one that is not Kim's works in its chat now.
#[tokio::test]
async fn a_later_run_in_the_same_chat_goes_on() {
    let w = world().await;
    w.runs(CHATS[0], &[("run", "completed"), ("later", "running")]);
    w.spawn(&kim(), "run").await;
    w.remove_kim();
    w.fail("stop_agent", 1);
    w.remover().pass(true).await;
    assert_eq!(w.count("end_agent"), 0);
    assert!(w.db().requested_stops(HOST).unwrap().is_empty());
}

/// A stop alone interrupts the turn. What the agent left running would wake
/// it again.
#[tokio::test]
async fn a_stopped_chats_agent_is_ended_too() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.remove_kim();
    w.fail("end_agent", 1);
    let mut remover = w.remover();
    remover.pass(true).await;
    assert!(!w.db().requested_stops(HOST).unwrap().is_empty());
    remover.pass(false).await;
    let calls = w.host.calls.lock().unwrap().clone();
    let calls: Vec<_> = calls.iter().map(|(m, _)| m.as_str()).collect();
    let stop = ["stop_agent", "end_agent"];
    assert_eq!(calls[2..], [stop, stop].concat());
}

/// A run whose agent is still being started: its stop would wait for that,
/// and the owner's prompt for the stop.
#[tokio::test]
async fn a_stop_does_not_hold_the_owner_up_while_an_agent_starts() {
    let w = world().await;
    w.runs(CHATS[0], &[("run", "running")]);
    w.spawn(&kim(), "run").await;
    w.remove_kim();
    w.host.starting.lock().unwrap().insert(CHATS[0].into());
    let mut remover = w.remover();
    remover.pass(true).await;
    assert!(w.stopped().is_empty());
    w.host.starting.lock().unwrap().clear();
    remover.pass(false).await;
    assert_eq!(w.stopped(), ["run"]);
}

const TWO_DEVICES: &str = r#"
[server]
name = "laptop"
port = 1
bind = "127.0.0.1"

[auth]
pairing_token = "t"

[[sessions]]
token = "phone-token"
name = "phone"
created_at = "0"
last_seen = "0"
"#;

/// `server.toml` is gone, broken, cut short or without its sessions for a
/// while, or for good: nobody was revoked. A valid file without the phone is
/// believed at the second look.
#[tokio::test(start_paused = true)]
async fn only_a_settled_file_without_a_device_ends_its_work() {
    let w = world().await;
    let tablet = "\n[[sessions]]\ntoken = \"t2\"\nname = \"tablet\"\ncreated_at = \"0\"\nlast_seen = \"0\"\n";
    let both = format!("{TWO_DEVICES}{tablet}");
    std::fs::write(&w.config, &both).unwrap();
    let phone = ServerConfig::read_file(&w.config).unwrap();
    let phone = phone.session_caller("phone-token").unwrap();
    let mut remover = w.remover();
    remover.pass(false).await;
    w.prompt(&phone, CHATS[0]).await.unwrap();

    let without_sessions = &TWO_DEVICES[..TWO_DEVICES.find("[[sessions]]").unwrap()];
    for text in [None, Some("[auth"), Some(without_sessions)] {
        match text {
            Some(text) => std::fs::write(&w.config, text).unwrap(),
            None => std::fs::remove_file(&w.config).unwrap(),
        }
        // Also for a process that starts just then.
        for remover in [&mut remover, &mut w.remover()] {
            for _ in 0..3 {
                remover.pass(true).await;
                tokio::time::advance(Duration::from_secs(60)).await;
            }
        }
        w.remover().read_access_at_start();
        assert!(w.stopped().is_empty(), "{text:?}");
    }

    // Valid, but the phone is missing for a moment.
    let without_phone = format!("{without_sessions}{tablet}");
    std::fs::write(&w.config, &without_phone).unwrap();
    remover.pass(true).await;
    remover.pass(true).await;
    std::fs::write(&w.config, &both).unwrap();
    tokio::time::advance(Duration::from_secs(60)).await;
    remover.pass(true).await;
    // That it was missing before does not count.
    std::fs::write(&w.config, &without_phone).unwrap();
    remover.pass(true).await;
    assert!(w.stopped().is_empty());

    tokio::time::advance(Duration::from_secs(3)).await;
    remover.pass(false).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}

/// Revoked by another program while this one was not running.
#[tokio::test]
async fn a_device_revoked_before_the_start_is_found_at_the_start() {
    let w = world().await;
    std::fs::write(&w.config, TWO_DEVICES).unwrap();
    let phone = ServerConfig::read_file(&w.config).unwrap();
    let phone = phone.session_caller("phone-token").unwrap();
    w.remover().pass(false).await;
    w.prompt(&phone, CHATS[0]).await.unwrap();
    let start = TWO_DEVICES.find("[server]").unwrap();
    let end = TWO_DEVICES.find("[[sessions]]").unwrap();
    let none = format!("sessions = []\n{}", &TWO_DEVICES[start..end]);
    std::fs::write(&w.config, none).unwrap();
    w.remover().read_access_at_start();
    assert!(!w.db().requested_stops(HOST).unwrap().is_empty());
}

/// The last device is revoked: the file still has its (empty) list.
#[tokio::test]
async fn revoking_the_only_device_counts_at_once() {
    let w = world().await;
    let phone = ServerConfig::edit_file(&w.config, |c| {
        c.set_pairing_role(Role::Owner);
        paired(c, "phone")
    })
    .unwrap();
    let mut remover = w.remover();
    remover.pass(false).await;
    w.prompt(&phone, CHATS[0]).await.unwrap();
    ServerConfig::edit_file(&w.config, |c| c.regenerate_token()).unwrap();
    remover.pass(true).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}

/// A stop that never works is tried less and less often, while a revoked
/// device is still noticed within seconds.
#[tokio::test(start_paused = true)]
async fn a_stop_that_keeps_failing_is_tried_less_often() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.remove_kim();
    w.fail("stop_agent", u32::MAX);
    let running = tokio::spawn(w.remover().run());
    tokio::time::sleep(Duration::from_secs(60)).await;
    let first = w.stopped().len();
    assert!((6..=9).contains(&first), "{first}");
    tokio::time::sleep(Duration::from_secs(600)).await;
    let later = w.stopped().len() - first;
    assert!((9..=11).contains(&later), "{later}");
    running.abort();
}

/// A message whose file is not what it says is refused before anything is
/// recorded: it makes the chat nobody's, neither Kim's nor the owner's.
#[tokio::test]
async fn a_message_with_a_refused_file_changes_nobodys_work() {
    let w = world().await;
    let send = |by: CallerContext, chat: &'static str| {
        let w = &w;
        async move {
            let file = json!({"filename": "a.png", "media_type": "image/png",
                "data_base64": "bm90IGEgcGljdHVyZQ=="});
            let params = json!({"chat_session_id": chat, "content": "hi", "attachments": [file]});
            w.call(&by, "send_chat_message", params).await.unwrap_err();
        }
    };
    send(kim(), CHATS[0]).await;
    assert!(w.db().chat_rows(CHATS[0]).unwrap().is_empty());
    w.prompt(&kim(), CHATS[1]).await.unwrap();
    send(own_phone(), CHATS[1]).await;
    assert_eq!(w.count("send_chat_message"), 1);
    w.remove_kim();
    w.remover().pass(true).await;
    assert_eq!(w.stopped(), ["chat-2"]);
}

/// Let the database take no more deletes from `remote_work`, or again.
fn takeovers_fail(w: &World, fail: bool) {
    let db = rusqlite::Connection::open(&w.host.db_path).unwrap();
    db.execute_batch(match fail {
        true => {
            "CREATE TRIGGER broken BEFORE DELETE ON remote_work
               BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END"
        }
        false => "DROP TRIGGER broken",
    })
    .unwrap();
}

/// The owner's agent runs, but that the chat is theirs now cannot be written.
/// It is not stopped for that, and the database hears of it later. The three:
/// a message here, one from their phone, and a run they resumed.
#[tokio::test]
async fn a_takeover_that_cannot_be_written_counts_all_the_same() {
    for way in 0..3 {
        let w = world().await;
        w.runs(CHATS[0], &[("run", "running")]);
        w.prompt(&kim(), CHATS[0]).await.unwrap();
        w.spawn(&kim(), "run").await;
        w.remove_kim();
        takeovers_fail(&w, true);
        if way == 1 {
            w.prompt(&own_phone(), CHATS[0]).await.unwrap();
        } else {
            let start = ChatStart::begin(&w.host.db_path, HOST, CHATS[0], PromptBy::Owner);
            let start = start.await.unwrap();
            if way == 0 {
                start.saving(&w.db()).unwrap();
            }
            start.finish(true);
        }
        let mut remover = w.remover();
        for told in [true, false, true] {
            remover.pass(told).await;
        }
        assert!(w.stopped().is_empty(), "{way}: {:?}", w.stopped());
        assert_eq!(w.count("end_agent"), 0);
        assert_eq!(w.db().requested_stops(HOST).unwrap().len(), 2);

        // What Kim starts after that is Kim's.
        takeovers_fail(&w, false);
        admit(&w.db(), "kim");
        w.prompt(&kim(), CHATS[0]).await.unwrap();
        w.remove_kim();
        remover.pass(false).await;
        assert_eq!(w.stopped(), ["chat-1"], "{way}");
        assert!(w.db().requested_stops(HOST).unwrap().is_empty());
        assert!(w.db().chat_rows(CHATS[0]).unwrap().is_empty());
    }
}

/// While that write keeps failing, it is tried with growing pauses and not in
/// a tight loop.
#[tokio::test(start_paused = true)]
async fn a_takeover_that_cannot_be_written_is_tried_less_often() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.remove_kim();
    takeovers_fail(&w, true);
    w.owner_prompt(CHATS[0]).await;
    let running = tokio::spawn(w.remover().run());
    tokio::time::sleep(Duration::from_secs(600)).await;
    let looks = w.host.looks.load(std::sync::atomic::Ordering::Relaxed);
    assert!(looks < 1000, "{looks}");
    assert!(w.stopped().is_empty());
    takeovers_fail(&w, false);
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert!(w.db().requested_stops(HOST).unwrap().is_empty());
    running.abort();
}

/// While the database cannot be read, a stop that waits to be tried again does
/// not have it asked in a tight loop.
#[tokio::test(start_paused = true)]
async fn a_waiting_stop_does_not_hurry_a_database_that_fails() {
    let w = world().await;
    w.prompt(&kim(), CHATS[0]).await.unwrap();
    w.remove_kim();
    w.fail("stop_agent", u32::MAX);
    let running = tokio::spawn(w.remover().run());
    tokio::time::sleep(Duration::from_secs(5)).await;
    let tried = w.stopped().len();
    assert!(tried > 0);
    let db = rusqlite::Connection::open(&w.host.db_path).unwrap();
    db.execute_batch("ALTER TABLE remote_work RENAME TO away")
        .unwrap();
    let looks = || w.host.looks.load(std::sync::atomic::Ordering::Relaxed);
    let before = looks();
    // Without a pause this would never end.
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(looks() - before < 1000, "{}", looks() - before);
    assert_eq!(w.stopped().len(), tried);
    db.execute_batch("ALTER TABLE away RENAME TO remote_work")
        .unwrap();
    w.fail("stop_agent", 0);
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert!(w.stopped().len() > tried);
    running.abort();
}

/// The file lost the phone, then could not be read, and then says what it did
/// at first. The phone was revoked all the same.
#[tokio::test(start_paused = true)]
async fn a_revoke_is_not_lost_when_the_file_cannot_be_read_in_between() {
    let w = world().await;
    let (phone, _tablet) =
        ServerConfig::edit_file(&w.config, |c| (paired(c, "phone"), paired(c, "tablet"))).unwrap();
    let mut remover = w.remover();
    remover.pass(false).await;
    w.prompt(&phone, CHATS[0]).await.unwrap();
    // By an editor, so nobody is told.
    let text = std::fs::read_to_string(&w.config).unwrap();
    let mut table: toml::Table = text.parse().unwrap();
    let sessions = table["sessions"].as_array_mut().unwrap();
    sessions.retain(|s| s["name"].as_str() == Some("tablet"));
    let without_phone = table.to_string();
    for text in [&without_phone, "[auth", &without_phone] {
        std::fs::write(&w.config, text).unwrap();
        remover.pass(false).await;
        assert!(w.stopped().is_empty());
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    tokio::time::advance(Duration::from_secs(5)).await;
    remover.pass(false).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}

/// Who a run is for is written before anything of it starts. When that fails,
/// or its person was removed meanwhile, it does not start.
#[tokio::test]
async fn a_run_that_cannot_be_recorded_does_not_start() {
    let w = world().await;
    let db = rusqlite::Connection::open(&w.host.db_path).unwrap();
    db.execute_batch(
        "CREATE TRIGGER broken BEFORE INSERT ON remote_work
           BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END",
    )
    .unwrap();
    let params = json!({"factory_id": "f", "task_id": "run", "role_id": "implement"});
    let caller = kim();
    let spawn = || w.call(&caller, "factory_run_spawn", params.clone());
    assert!(spawn().await.unwrap_err().contains("disk I/O error"));
    assert_eq!(w.count("started"), 0);
    db.execute_batch("DROP TRIGGER broken").unwrap();
    spawn().await.unwrap();
    // Not only once the call is over: a crash on the way loses nothing.
    let calls = w.host.calls.lock().unwrap().clone();
    assert!(calls.contains(&("started".into(), "run".into())));
    w.remove_kim();
    assert_eq!(
        spawn().await.unwrap_err(),
        claudette::remote_work::NO_ACCESS_MESSAGE
    );
    assert_eq!(w.count("started"), 1);
    w.remover().pass(true).await;
    assert_eq!(w.stopped(), ["run"]);
}

/// Its agent is gone, but not what it set up, which would start another.
#[tokio::test]
async fn what_an_agent_left_behind_ends_without_the_agent() {
    let w = world().await;
    w.runs(CHATS[0], &[("run", "running")]);
    w.spawn(&kim(), "run").await;
    w.prompt(&kim(), CHATS[1]).await.unwrap();
    w.host.dead.lock().unwrap().extend(CHATS.map(String::from));
    w.remove_kim();
    w.remover().pass(true).await;
    let calls = w.host.calls.lock().unwrap().clone();
    for chat in CHATS {
        assert!(calls.contains(&("end_agent".into(), chat.into())), "{chat}");
    }
    assert_eq!(w.count("stop_agent"), 0);
}

/// One stop can take minutes. Those of a later removal do not wait for it.
#[tokio::test]
async fn a_slow_stop_does_not_hold_up_the_next_removal() {
    let w = world().await;
    w.spawn(&kim(), "run").await;
    w.prompt(&guest("lee"), CHATS[0]).await.unwrap();
    let slow = w.host.stopping_run.lock().await;
    w.remove_kim();
    let running = tokio::spawn(w.remover().run());
    let soon = Duration::from_secs(5);
    let first = w.host.asked("factory_run_stop", "run");
    tokio::time::timeout(soon, first).await.unwrap();
    w.remove("lee");
    let next = w.host.asked("stop_agent", CHATS[0]);
    tokio::time::timeout(soon, next).await.unwrap();
    // Nor is the slow one asked for twice.
    assert_eq!(w.count("factory_run_stop"), 1);
    drop(slow);
    let done = async {
        while !w.db().requested_stops(HOST).unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(soon, done).await.unwrap();
    assert_eq!(w.count("factory_run_stop"), 1);
    running.abort();
}

/// Two servers, each started in its own directory with `--config
/// server.toml`: the devices of one are not missing from the other's file.
#[tokio::test]
async fn a_relative_config_is_not_another_programs() {
    let w = world().await;
    let home = std::env::current_dir().unwrap();
    let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let mut callers = Vec::new();
    for (dir, name) in dirs.iter().zip(["phone", "tablet"]) {
        let config = dir.path().join("server.toml");
        callers.push(ServerConfig::edit_file(&config, |c| paired(c, name)).unwrap());
    }
    let remover = |dir: &tempfile::TempDir| {
        std::env::set_current_dir(dir.path()).unwrap();
        let remover = Remover::new(w.host.clone(), "server.toml".into());
        std::env::set_current_dir(&home).unwrap();
        remover
    };
    remover(&dirs[0]).pass(true).await;
    w.prompt(&callers[0], CHATS[0]).await.unwrap();
    let mut other = remover(&dirs[1]);
    other.read_access_at_start();
    other.pass(true).await;
    assert!(w.stopped().is_empty());
    // Its own are still found, under whatever name.
    ServerConfig::edit_file(&dirs[0].path().join("server.toml"), |c| {
        c.regenerate_token()
    })
    .unwrap();
    remover(&dirs[0]).pass(true).await;
    assert_eq!(w.stopped(), ["chat-1"]);
}
