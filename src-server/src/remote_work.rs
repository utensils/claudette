//! Carrying out the stops that a removal asked for (issue #1487). The rules
//! and the rows: [`claudette::remote_work`].
//!
//! One [`Remover`] per process, started with the app or the server and not
//! with the relay or "Share this machine": what a person started can still
//! run when neither does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use claudette::db::Database;
use claudette::factory::starter::Starter;
use claudette::remote_access::{CallerContext, Role};
use claudette::remote_work::{self, PairedSessions, Work, chat_lock, is_starting};
use serde_json::{Value, json};
use tokio::task::{JoinError, JoinSet};
use tokio::time::Instant;

use crate::auth::ServerConfig;
use crate::host::{RpcHost, authorize_call};

/// How often `server.toml` is looked at. A subcommand or an editor changes
/// it without telling this process.
const INTERVAL: Duration = Duration::from_secs(5);
/// How long a paired session must be missing from `server.toml` before it
/// counts as revoked, unless this process revoked it: stopping its work
/// cannot be undone, and an editor may be writing the file.
const SETTLE: Duration = Duration::from_secs(2);
/// The same when the program starts, which waits for it: the scheduler, which
/// would run a revoked device's routines, starts only after that.
const SETTLE_AT_START: Duration = Duration::from_millis(300);
/// How soon a stop that failed is tried again; doubles up to [`MAX_RETRY`].
const RETRY: Duration = Duration::from_millis(500);
const MAX_RETRY: Duration = Duration::from_secs(60);
/// How often the database is read with nothing pending, for what another
/// process that shares it asked for.
const DATABASE_INTERVAL: Duration = Duration::from_secs(60);

/// Why a factory run stopped, as its history and its lead read it.
const RUN_STOP_REASON: &str = "the person who started this run lost access";

/// The `factory_run_stop` params that stop `run_id` after its person lost
/// access. Public so the desktop's tests send its handler exactly these.
pub fn run_stop_params(run_id: &str) -> Value {
    json!({ "run_id": run_id, "reason": RUN_STOP_REASON })
}

/// Who a stop is carried out as. It never counts as the owner's own
/// ([`CallerContext::host_cleanup`]), and has no more than the role that
/// `method` needs.
fn cleanup_caller(method: &str) -> CallerContext {
    let role = match method {
        "stop_agent" => Role::Approver,
        _ => Role::Owner,
    };
    let mut caller = CallerContext::paired_session("host", "Claudette", role);
    caller.host_cleanup = true;
    caller
}

/// Stops what removed people started, until stopped itself.
pub struct Remover {
    host: Arc<dyn RpcHost>,
    config: PathBuf,
    /// The paired sessions last written to the database, unless the config
    /// could not be read since.
    synced: Option<PairedSessions>,
    /// Sessions that are missing from the config, and since when.
    missing: HashMap<String, Instant>,
    /// Whether what changed before this process started was looked for.
    swept: bool,
    /// When the database was last read for stops.
    looked: Option<Instant>,
    /// The stops on their way. One can take minutes, so none waits for
    /// another.
    stops: JoinSet<Result<Stop, String>>,
    /// What each of them stops, and how often that failed before.
    works: HashMap<tokio::task::Id, (Work, Option<Retry>)>,
    /// What is left to stop, and when.
    retries: HashMap<Work, Retry>,
    /// When the database is tried again, after it failed.
    database: Option<Retry>,
}

/// When to try again. What fails is tried less and less often.
#[derive(Debug, Clone, Copy)]
struct Retry {
    at: Instant,
    /// How long to wait after the next failure.
    next: Duration,
}

impl Retry {
    fn after_failure(last: Option<Self>) -> Self {
        let wait = last.map_or(RETRY, |r| r.next);
        Self {
            at: Instant::now() + wait,
            next: (wait * 2).min(MAX_RETRY),
        }
    }

    /// Not a failure: a prompt is on its way.
    fn soon(last: Option<Self>) -> Self {
        Self {
            at: Instant::now() + RETRY,
            next: last.map_or(RETRY, |r| r.next),
        }
    }

    fn is_due(&self) -> bool {
        self.at <= Instant::now()
    }
}

/// One name for the file, wherever this program was started: the sessions of
/// another file are another program's.
fn one_name(config: PathBuf) -> PathBuf {
    let config = std::path::absolute(&config).unwrap_or(config);
    // Not of the file itself, which can be a link that is replaced.
    let dir = config.parent().and_then(|dir| dir.canonicalize().ok());
    match (dir, config.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => config,
    }
}

impl Remover {
    /// `config` is the `server.toml` this process pairs devices with.
    pub fn new(host: Arc<dyn RpcHost>, config: PathBuf) -> Self {
        Self {
            host,
            config: one_name(config),
            synced: None,
            missing: HashMap::new(),
            swept: false,
            looked: None,
            stops: JoinSet::new(),
            works: HashMap::new(),
            retries: HashMap::new(),
            database: None,
        }
    }

    /// Run until the task is dropped.
    pub async fn run(mut self) {
        let changes = remote_work::changes();
        let mut told = false;
        loop {
            self.look(told);
            let mut wait = match self.missing.is_empty() {
                true => INTERVAL,
                false => SETTLE,
            };
            for retry in self.pending() {
                wait = wait.min(retry.at.saturating_duration_since(Instant::now()));
            }
            told = tokio::select! {
                _ = changes.notified() => true,
                _ = tokio::time::sleep(wait) => false,
                Some(ended) = self.stops.join_next_with_id() => {
                    self.ended(ended);
                    false
                }
            };
        }
    }

    /// What is to be tried again. While the database fails, no stop can be:
    /// each needs it.
    fn pending(&self) -> impl Iterator<Item = &Retry> {
        let stops = self.retries.values().filter(|_| self.database.is_none());
        stops.chain(&self.database)
    }

    /// Bring the database up to date with who has access, before anything
    /// starts by itself. Can block the thread for a moment.
    pub fn read_access_at_start(&mut self) {
        self.read_access(SETTLE_AT_START);
        if !self.missing.is_empty() {
            std::thread::sleep(SETTLE_AT_START);
            self.read_access(SETTLE_AT_START);
        }
    }

    /// Bring the database up to date with who has access: the paired devices
    /// of `server.toml` when they changed, and, the first time, people whose
    /// grant went while a version ran that did not look for their work.
    /// Returns whether there was anything to do. What fails is tried again.
    fn read_access(&mut self, settle: Duration) -> bool {
        let held = paired_sessions(&self.config);
        if held.is_none() {
            // The next good file is news, also when it says what the last one
            // did: whatever is missing from it is missing since then.
            self.missing.clear();
            self.synced = None;
        }
        let held = held.filter(|now| self.synced.as_ref() != Some(now) || !self.missing.is_empty());
        let Some(db_path) = self.host.db_path() else {
            return false;
        };
        if self.swept && held.is_none() {
            return false;
        }
        let done = Database::open(&db_path).and_then(|db| {
            if !self.swept {
                remote_work::access_changed(db.remove_without_access()?);
                self.swept = true;
            }
            if let Some(held) = held {
                let mut missing = HashMap::new();
                for id in db.paired_sessions_of(&held.config)? {
                    if held.session_ids.contains(&id) || remote_work::was_revoked(&id) {
                        continue;
                    }
                    let since = self.missing.get(&id).copied();
                    let since = since.unwrap_or_else(Instant::now);
                    if since.elapsed() < settle {
                        missing.insert(id, since);
                    }
                }
                let mut settled = held.clone();
                settled.session_ids.extend(missing.keys().cloned());
                remote_work::access_changed(db.sync_paired_sessions(&settled)?);
                self.missing = missing;
                self.synced = Some(held);
            }
            Ok(())
        });
        if let Err(error) = done {
            tracing::warn!(target: "claudette::relay", %error, "could not record who has access; trying again");
        }
        true
    }

    /// Look once, try again what is left, and wait for the stops. `told`:
    /// something changed, so read the database too.
    pub async fn pass(&mut self, told: bool) {
        self.look(told || !self.retries.is_empty() || self.database.is_some());
        while let Some(ended) = self.stops.join_next_with_id().await {
            self.ended(ended);
        }
    }

    /// Begin the stops that are asked for. The database is read for them when
    /// `told` or when somebody's access changed, when something is to be tried
    /// again, and every [`DATABASE_INTERVAL`].
    fn look(&mut self, told: bool) {
        let Some(db_path) = self.host.db_path() else {
            return;
        };
        let changed = self.read_access(SETTLE);
        if told {
            self.retries.clear();
            self.database = None;
        }
        let due = match &self.database {
            Some(retry) => retry.is_due(),
            None => self.looked.is_none_or(|t| t.elapsed() >= DATABASE_INTERVAL),
        };
        if !(told || changed || due || self.pending().any(Retry::is_due)) {
            return;
        }
        let requested = open(&db_path).and_then(|db| {
            // One that still fails holds nothing up.
            let saved = remote_work::save_takeovers(&db, &db_path).map_err(|e| e.to_string());
            record_requests(&db, &db_path, self.host.work_host())?;
            let works = db.requested_stops(self.host.work_host());
            Ok((works.map_err(|e| e.to_string())?, saved))
        });
        let removed = remote_work::take_removed();
        if !removed.is_empty() {
            self.host.people_removed(&removed);
        }
        let failed = match requested {
            Ok((works, saved)) => {
                self.looked = Some(Instant::now());
                self.begin(&db_path, works);
                saved.err()
            }
            Err(error) => Some(error),
        };
        self.database = failed.map(|error| {
            tracing::warn!(target: "claudette::relay", %error, "could not read or write what removed people started; trying again");
            Retry::after_failure(self.database)
        });
    }

    /// Stop `works`, except those that are being stopped or were tried just
    /// now.
    fn begin(&mut self, db_path: &Path, works: Vec<Work>) {
        self.retries.retain(|work, _| works.contains(work));
        for work in works {
            let waits = self.retries.get(&work).is_some_and(|r| !r.is_due());
            if waits || self.works.values().any(|(w, _)| *w == work) {
                continue;
            }
            let (host, path) = (Arc::clone(&self.host), db_path.to_path_buf());
            let stopped = work.clone();
            let stop = async move { try_stop(&*host, &path, &stopped).await };
            let last = self.retries.remove(&work);
            self.works.insert(self.stops.spawn(stop).id(), (work, last));
        }
    }

    fn ended(&mut self, ended: Result<(tokio::task::Id, Result<Stop, String>), JoinError>) {
        let (id, result) = match ended {
            Ok(ended) => ended,
            Err(error) => (error.id(), Err(error.to_string())),
        };
        let Some((work, last)) = self.works.remove(&id) else {
            return;
        };
        let retry = match result {
            Ok(Stop::Done) => {
                // Another stop of it may have been asked for meanwhile. While
                // the database fails, that is seen when it is tried again.
                if self.database.is_none() {
                    self.looked = None;
                }
                return;
            }
            Ok(Stop::Busy) => Retry::soon(last),
            Err(_) => Retry::after_failure(last),
        };
        self.retries.insert(work, retry);
    }
}

/// The sessions `config` holds. `None` when that cannot be told: the file is
/// missing or broken, or has lost its list of sessions (it is written also
/// when it is empty). That says nothing about who is paired.
fn paired_sessions(config: &Path) -> Option<PairedSessions> {
    let text = std::fs::read_to_string(config).ok()?;
    let parsed = match ServerConfig::parse(&text, config) {
        Ok(parsed) => parsed,
        Err(error) => {
            tracing::debug!(target: "claudette::ws", %error, "could not read the paired devices");
            return None;
        }
    };
    let table: toml::Table = text.parse().ok()?;
    table.get("sessions")?;
    Some(PairedSessions {
        config: config.to_path_buf(),
        session_ids: parsed.paired_devices().into_iter().map(|d| d.id).collect(),
    })
}

/// What a stop came to.
enum Stop {
    /// Nothing of the work runs, or it is not to be stopped any more.
    Done,
    /// Not while a prompt is on its way.
    Busy,
}

/// Requests to stop that the database would not take. They are recorded, and
/// checked against whose the work is, at the [`Remover`]'s next look.
static UNRECORDED: Mutex<Vec<Request>> = Mutex::new(Vec::new());

#[derive(Debug, Clone)]
struct Request {
    db_path: PathBuf,
    host: &'static str,
    starter: Starter,
    work: Work,
}

fn unrecorded() -> std::sync::MutexGuard<'static, Vec<Request>> {
    UNRECORDED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn open(db_path: &Path) -> Result<Database, String> {
    Database::open(db_path).map_err(|e| e.to_string())
}

fn record_requests(db: &Database, db_path: &Path, host: &str) -> Result<(), String> {
    let mut requests = unrecorded();
    let mut failed = Ok(());
    requests.retain(|r| {
        if failed.is_err() || r.db_path != db_path || r.host != host {
            return true;
        }
        failed = db
            .request_work_stop(r.host, &r.work, &r.starter)
            .map_err(|e| e.to_string());
        failed.is_err()
    });
    failed
}

async fn try_stop(host: &dyn RpcHost, db_path: &Path, work: &Work) -> Result<Stop, String> {
    let stopped = stop_requested(host, db_path, work).await;
    if let Err(error) = &stopped {
        tracing::warn!(target: "claudette::relay", ?work, %error, "could not stop what a removed person started; trying again");
    }
    stopped
}

/// Stop `works`, all at once: a factory run can wait minutes for its agent
/// to start. Returns whether that is done.
async fn stop_all(host: &dyn RpcHost, db_path: &Path, works: &[Work]) -> bool {
    let stops = works.iter().map(|work| try_stop(host, db_path, work));
    let stopped = futures_util::future::join_all(stops).await;
    stopped.iter().all(|s| matches!(s, Ok(Stop::Done)))
}

/// Stop `work` if that is still asked for.
async fn stop_requested(host: &dyn RpcHost, db_path: &Path, work: &Work) -> Result<Stop, String> {
    let chat = match work {
        Work::Chat(id) => Some(id.clone()),
        Work::Run(id) => Database::open(db_path)
            .and_then(|db| db.run_chat(id))
            .map_err(|e| e.to_string())?,
        Work::Routine(_) => return Ok(Stop::Done),
    };
    // Before the lock: a stop waits for an agent that is being started, and
    // the owner's prompts would wait for the stop.
    if let Some(chat) = &chat
        && host.is_starting_agent(chat).await
    {
        return Ok(Stop::Busy);
    }
    // Not while the owner's prompt takes it over, nor while a prompt is
    // still starting the agent.
    let lock = chat.as_deref().map(chat_lock);
    let _stopping = match &lock {
        Some(lock) => match lock.try_write() {
            Ok(guard) => Some(guard),
            Err(_) => return Ok(Stop::Busy),
        },
        None => None,
    };
    if chat.as_deref().is_some_and(is_starting) {
        return Ok(Stop::Busy);
    }
    let asked = Database::open(db_path)
        .and_then(|db| db.asked_to_stop(host.work_host(), work))
        .map_err(|e| e.to_string())?;
    let asked = remote_work::not_taken_over(db_path, asked);
    if asked.is_empty() {
        return Ok(Stop::Done);
    }
    carry_out(host, Some(db_path), work, chat.as_deref()).await?;
    Database::open(db_path)
        .and_then(|db| db.remote_work_stopped(&asked))
        .map_err(|e| e.to_string())?;
    Ok(Stop::Done)
}

/// Stop `work`, whose chat is `chat`, and what its agent left running. `Err`
/// unless it is known that nothing of it runs any more.
async fn carry_out(
    host: &dyn RpcHost,
    db_path: Option<&Path>,
    work: &Work,
    chat: Option<&str>,
) -> Result<(), String> {
    match work {
        Work::Chat(id) => {
            // Stopping writes a note in the chat, so not without an agent.
            if host.has_live_agent(id).await {
                stop(host, "stop_agent", json!({ "chat_session_id": id })).await?;
            }
            // Also without an agent: what it set up can start another.
            host.end_agent(id).await?;
        }
        Work::Run(id) => {
            stop(host, "factory_run_stop", run_stop_params(id)).await?;
            // That succeeds once the run is settled, also when its agent
            // could not be stopped. A later run in the chat has its own row.
            if let (Some(db_path), Some(chat)) = (db_path, chat)
                && !Database::open(db_path)
                    .and_then(|db| db.another_run_is_in(chat, id))
                    .map_err(|e| e.to_string())?
            {
                host.end_agent(chat).await?;
            }
        }
        Work::Routine(_) => {}
    }
    Ok(())
}

async fn stop(host: &dyn RpcHost, method: &str, params: Value) -> Result<(), String> {
    let call = authorize_call(host, &cleanup_caller(method), method, params)
        .await
        .map_err(|e| e.to_string())?;
    // `dispatch_rpc`: the desktop serves factory methods only there.
    host.dispatch_rpc(call).await.map_err(|e| e.message)?;
    Ok(())
}

/// Stop `works` of `caller`, whose session lost its access, as far as they
/// are still theirs: one the machine's owner prompted since is not. What
/// cannot be stopped now is left to the [`Remover`], also when the database
/// cannot say whose it is. Only a host without a database just stops them.
pub(crate) async fn stop_started_by(host: &dyn RpcHost, caller: &CallerContext, works: &[Work]) {
    let Some(db_path) = host.db_path() else {
        let stops = works.iter().map(|work| async move {
            if let Err(error) = carry_out(host, None, work, None).await {
                tracing::warn!(target: "claudette::relay", ?work, %error, "could not stop what a relayed session started");
            }
        });
        futures_util::future::join_all(stops).await;
        return;
    };
    if works.is_empty() {
        return;
    }
    let starter = match Starter::from_caller(caller) {
        Ok(starter) => starter,
        Err(error) => {
            // Nothing they started was recorded as theirs either.
            tracing::warn!(target: "claudette::relay", ?works, %error, "cannot tell whose work this is; not stopping it");
            return;
        }
    };
    unrecorded().extend(works.iter().map(|work| Request {
        db_path: db_path.clone(),
        host: host.work_host(),
        starter: starter.clone(),
        work: work.clone(),
    }));
    let recorded = open(&db_path).and_then(|db| record_requests(&db, &db_path, host.work_host()));
    let done = match recorded {
        Ok(()) => stop_all(host, &db_path, works).await,
        Err(error) => {
            tracing::warn!(target: "claudette::relay", ?works, %error, "could not ask for the stop of what a relayed session started; trying again");
            false
        }
    };
    if !done {
        remote_work::changed();
    }
}

#[cfg(test)]
mod tests {
    use claudette::remote_access::AuthorizedCall;
    use claudette::remote_access::scope::Scope;
    use tokio::sync::broadcast;

    use super::*;

    /// A host whose database can be out of reach.
    struct Host {
        db_path: Mutex<Option<PathBuf>>,
        stopped: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl RpcHost for Host {
        async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
            self.stopped.lock().unwrap().push(call.method().into());
            Ok(Value::Null)
        }
        fn subscribe(&self) -> broadcast::Receiver<Value> {
            broadcast::channel(1).1
        }
        async fn session_bypasses_approval(&self, _id: &str) -> Option<bool> {
            None
        }
        fn db_path(&self) -> Option<PathBuf> {
            self.db_path.lock().unwrap().clone()
        }
    }

    /// Without the database nobody knows whose the work is: it may be the
    /// owner's by now. It is asked for again, not stopped.
    #[tokio::test]
    async fn work_is_not_stopped_while_the_database_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let host = Arc::new(Host {
            db_path: Mutex::default(),
            stopped: Mutex::default(),
        });
        let machine = Arc::new(Scope::Machine);
        let kim = CallerContext::relay_session("s", "l", Role::Owner, machine, "d", "kim")
            .with_account_identity("fp", None, false)
            .with_relay_origin(Some("https://relay.example.com".into()));
        let starter = Starter::from_caller(&kim).unwrap();
        // The owner has the first chat by now.
        let works = ["owners", "kims"].map(|c| Work::Chat(c.into()));
        let db = Database::open(&path).unwrap();
        for chat in ["owners", "kims"] {
            // Their grant is still there: one of their devices was revoked.
            let grant = claudette::db::PersonGrantRow {
                relay_origin: "https://relay.example.com".into(),
                account_id: "kim".into(),
                account_fingerprint: "fp".into(),
                display_name: None,
                role: "owner".into(),
                whole_machine: true,
                targets: Vec::new(),
                created_at: "0".into(),
                updated_at: "0".into(),
            };
            db.relay_grant_put(&grant).unwrap();
            assert!(db.begin_remote_chat("server", chat, &starter).unwrap());
        }
        db.take_over_chat("owners").unwrap();

        // The file is out of reach for a moment.
        let away = dir.path().join("away");
        std::fs::create_dir(&away).unwrap();
        *host.db_path.lock().unwrap() = Some(away.clone());
        stop_started_by(&*host, &kim, &works).await;
        assert!(host.stopped.lock().unwrap().is_empty());
        assert_eq!(unrecorded().len(), 2);
        for request in unrecorded().iter_mut() {
            assert_eq!(request.db_path, away);
            request.db_path = path.clone();
        }
        *host.db_path.lock().unwrap() = Some(path);

        let mut remover = Remover::new(host.clone(), dir.path().join("server.toml"));
        remover.pass(true).await;
        assert_eq!(*host.stopped.lock().unwrap(), ["stop_agent"]);
        assert!(unrecorded().is_empty());

        // A host that has no database at all just stops them.
        *host.db_path.lock().unwrap() = None;
        stop_started_by(&*host, &kim, &works).await;
        assert_eq!(host.stopped.lock().unwrap().len(), 3);
    }
}
