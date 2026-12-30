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
/// The same when the program starts, where nothing else goes on meanwhile.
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
    /// The paired sessions last written to the database.
    synced: Option<PairedSessions>,
    /// Sessions that are missing from the config, and since when.
    missing: HashMap<String, Instant>,
    /// Whether what changed before this process started was looked for.
    swept: bool,
    /// When the database was last read for stops.
    looked: Option<Instant>,
    /// Stops are left to try again.
    pending: bool,
}

impl Remover {
    /// `config` is the `server.toml` this process pairs devices with.
    pub fn new(host: Arc<dyn RpcHost>, config: PathBuf) -> Self {
        Self {
            host,
            config,
            synced: None,
            missing: HashMap::new(),
            swept: false,
            looked: None,
            pending: false,
        }
    }

    /// Run until the task is dropped.
    pub async fn run(mut self) {
        let changes = remote_work::changes();
        let mut backoff = RETRY;
        let mut told = false;
        // When the stops that are left are tried again. The config is looked
        // at in between.
        let mut retry_at: Option<Instant> = None;
        loop {
            let due = retry_at.is_some_and(|at| at <= Instant::now());
            if told {
                backoff = RETRY;
            }
            if let Some(left) = self.look(told || due).await {
                retry_at = left.wait(&mut backoff).map(|wait| Instant::now() + wait);
            }
            let mut wait = match self.missing.is_empty() {
                true => INTERVAL,
                false => SETTLE,
            };
            if let Some(at) = retry_at {
                wait = wait.min(at.saturating_duration_since(Instant::now()));
            }
            told = tokio::select! {
                _ = changes.notified() => true,
                _ = tokio::time::sleep(wait) => false,
            };
        }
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
            // Whatever is missing is missing from the next good file or not.
            self.missing.clear();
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

    /// Look once, and try again what is left. `told`: something changed, so
    /// read the database too.
    pub async fn pass(&mut self, told: bool) {
        self.look(told || self.pending).await;
    }

    /// `stops`: look for stops too, else only every [`DATABASE_INTERVAL`] or
    /// when somebody's access changed. Returns what is left of them, or
    /// `None` when it did not look.
    async fn look(&mut self, stops: bool) -> Option<Left> {
        let db_path = self.host.db_path()?;
        let changed = self.read_access(SETTLE);
        let due = self.looked.is_none_or(|t| t.elapsed() >= DATABASE_INTERVAL);
        if !(stops || due || changed) {
            return None;
        }
        let host = self.host.work_host();
        let requested = open(&db_path).and_then(|db| {
            record_requests(&db, &db_path, host)?;
            db.requested_stops(host).map_err(|e| e.to_string())
        });
        let removed = remote_work::take_removed();
        if !removed.is_empty() {
            self.host.people_removed(&removed);
        }
        let left = match requested {
            Ok(works) => {
                self.looked = Some(Instant::now());
                stop_all(&*self.host, &db_path, &works).await
            }
            Err(error) => {
                tracing::warn!(target: "claudette::relay", %error, "could not read what removed people started; trying again");
                Left { busy: 0, failed: 1 }
            }
        };
        self.pending = left != Left::default();
        Some(left)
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

/// How many stops are to be tried again.
#[derive(Debug, Default, PartialEq, Eq)]
struct Left {
    busy: usize,
    failed: usize,
}

impl Left {
    /// How long until then. What fails is tried less and less often.
    fn wait(&self, backoff: &mut Duration) -> Option<Duration> {
        if self.busy > 0 {
            return Some(RETRY);
        }
        if self.failed == 0 {
            *backoff = RETRY;
            return None;
        }
        let wait = *backoff;
        *backoff = (wait * 2).min(MAX_RETRY);
        Some(wait)
    }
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

/// Stop `works`, all at once: a factory run can wait minutes for its agent
/// to start. Returns how many are left to try again.
async fn stop_all(host: &dyn RpcHost, db_path: &Path, works: &[Work]) -> Left {
    let stops = works.iter().map(|work| async move {
        let stopped = stop_requested(host, db_path, work).await;
        if let Err(error) = &stopped {
            tracing::warn!(target: "claudette::relay", ?work, %error, "could not stop what a removed person started; trying again");
        }
        stopped
    });
    let mut left = Left::default();
    for stopped in futures_util::future::join_all(stops).await {
        match stopped {
            Ok(Stop::Done) => {}
            Ok(Stop::Busy) => left.busy += 1,
            Err(_) => left.failed += 1,
        }
    }
    left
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
                host.end_agent(id).await?;
            }
        }
        Work::Run(id) => {
            stop(host, "factory_run_stop", run_stop_params(id)).await?;
            // That succeeds once the run is settled, also when its agent
            // could not be stopped. A later run in the chat has its own row.
            if let (Some(db_path), Some(chat)) = (db_path, chat)
                && !Database::open(db_path)
                    .and_then(|db| db.another_run_is_in(chat, id))
                    .map_err(|e| e.to_string())?
                && host.has_live_agent(chat).await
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
    let left = match recorded {
        Ok(()) => stop_all(host, &db_path, works).await != Left::default(),
        Err(error) => {
            tracing::warn!(target: "claudette::relay", ?works, %error, "could not ask for the stop of what a relayed session started; trying again");
            true
        }
    };
    if left {
        remote_work::changed();
    }
}

/// A call by `caller` started these factory runs: they are theirs.
pub(crate) fn record_runs(host: &dyn RpcHost, caller: &CallerContext, runs: &[String]) {
    let Some(path) = host.db_path().filter(|_| !runs.is_empty()) else {
        return;
    };
    let recorded = Starter::from_caller(caller)
        .map_err(|e| e.to_string())
        .and_then(|starter| {
            let db = Database::open(&path).map_err(|e| e.to_string())?;
            for run in runs {
                // Removed meanwhile: its stop is asked for.
                if !db
                    .record_remote_run(host.work_host(), run, &starter)
                    .map_err(|e| e.to_string())?
                {
                    remote_work::changed();
                }
            }
            Ok(())
        });
    if let Err(error) = recorded {
        tracing::warn!(target: "claudette::relay", ?runs, %error, "could not record who started a factory run");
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
