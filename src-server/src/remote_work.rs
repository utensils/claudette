//! Carrying out the stops that a removal asked for (issue #1487). The rules
//! and the rows: [`claudette::remote_work`].
//!
//! One [`Remover`] per process, started with the app or the server and not
//! with the relay or "Share this machine": what a person started can still
//! run when neither does.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use claudette::db::Database;
use claudette::factory::starter::Starter;
use claudette::remote_access::{CallerContext, Role};
use claudette::remote_work::{self, PairedSessions, Work, chat_lock, is_starting};
use serde_json::{Value, json};

use crate::auth::ServerConfig;
use crate::host::{RpcHost, authorize_call};

/// How often `server.toml` is looked at. A subcommand or an editor changes
/// it without telling this process.
const INTERVAL: Duration = Duration::from_secs(5);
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
            swept: false,
            looked: None,
            pending: false,
        }
    }

    /// Run until the task is dropped.
    pub async fn run(mut self) {
        let changes = remote_work::changes();
        let mut retry = RETRY;
        let mut told = false;
        loop {
            self.pass(told).await;
            let wait = if self.pending {
                let wait = retry;
                retry = (retry * 2).min(MAX_RETRY);
                wait.min(INTERVAL)
            } else {
                retry = RETRY;
                INTERVAL
            };
            told = tokio::select! {
                _ = changes.notified() => true,
                _ = tokio::time::sleep(wait) => false,
            };
        }
    }

    /// Bring the database up to date with who has access: the paired devices
    /// of `server.toml` when they changed, and, the first time, people whose
    /// grant went while a version ran that did not look for their work.
    /// Returns whether there was anything to do. What fails is tried again.
    pub fn read_access(&mut self) -> bool {
        let held = paired_sessions(&self.config).filter(|now| self.synced.as_ref() != Some(now));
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
                remote_work::access_changed(db.sync_paired_sessions(&held)?);
                self.synced = Some(held);
            }
            Ok(())
        });
        if let Err(error) = done {
            tracing::warn!(target: "claudette::relay", %error, "could not record who has access; trying again");
        }
        true
    }

    /// Look once. `told`: something changed, so read the database too.
    pub async fn pass(&mut self, told: bool) {
        let Some(db_path) = self.host.db_path() else {
            return;
        };
        let changed = self.read_access();
        let due = self.looked.is_none_or(|t| t.elapsed() >= DATABASE_INTERVAL);
        if !(told || due || self.pending || changed) {
            return;
        }
        let requested =
            Database::open(&db_path).and_then(|db| db.requested_stops(self.host.work_host()));
        let removed = remote_work::take_removed();
        if !removed.is_empty() {
            self.host.people_removed(&removed);
        }
        match requested {
            Ok(works) => {
                self.looked = Some(Instant::now());
                self.pending = stop_all(&*self.host, &db_path, &works).await > 0;
            }
            Err(error) => {
                tracing::warn!(target: "claudette::relay", %error, "could not read what removed people started; trying again");
                self.pending = true;
            }
        }
    }
}

/// The sessions `config` holds. `None` when it cannot be read: that says
/// nothing about who is paired.
fn paired_sessions(config: &Path) -> Option<PairedSessions> {
    let session_ids = match std::fs::read_to_string(config) {
        Ok(text) => match ServerConfig::parse(&text, config) {
            Ok(parsed) => parsed.paired_devices().into_iter().map(|d| d.id).collect(),
            Err(error) => {
                tracing::debug!(target: "claudette::ws", %error, "could not read the paired devices");
                return None;
            }
        },
        // Nobody can connect without it.
        Err(e) if e.kind() == ErrorKind::NotFound => Default::default(),
        Err(_) => return None,
    };
    Some(PairedSessions {
        config: config.to_path_buf(),
        session_ids,
    })
}

/// Stop `works`, all at once: a factory run can wait minutes for its agent
/// to start. Returns how many are left to try again.
async fn stop_all(host: &dyn RpcHost, db_path: &Path, works: &[Work]) -> usize {
    let stops = works.iter().map(|work| async move {
        stop_requested(host, db_path, work)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(target: "claudette::relay", ?work, %error, "could not stop what a removed person started; trying again");
                false
            })
    });
    let done = futures_util::future::join_all(stops).await;
    done.iter().filter(|done| !**done).count()
}

/// Stop `work` if that is still asked for. `false`: not now, try again.
async fn stop_requested(host: &dyn RpcHost, db_path: &Path, work: &Work) -> Result<bool, String> {
    let chat = match work {
        Work::Chat(id) => Some(id.clone()),
        Work::Run(id) => Database::open(db_path)
            .and_then(|db| db.run_chat(id))
            .map_err(|e| e.to_string())?,
        Work::Routine(_) => return Ok(true),
    };
    // Not while the owner's prompt takes it over, nor while a prompt is
    // still starting the agent.
    let lock = chat.as_deref().map(chat_lock);
    let _stopping = match &lock {
        Some(lock) => match lock.try_write() {
            Ok(guard) => Some(guard),
            Err(_) => return Ok(false),
        },
        None => None,
    };
    if chat.as_deref().is_some_and(is_starting) {
        return Ok(false);
    }
    let asked = Database::open(db_path)
        .and_then(|db| db.stop_is_requested(host.work_host(), work))
        .map_err(|e| e.to_string())?;
    if !asked {
        return Ok(true);
    }
    match work {
        Work::Chat(id) => {
            // Stopping writes a note in the chat, so not without an agent.
            if host.has_live_agent(id).await {
                stop(host, "stop_agent", json!({ "chat_session_id": id })).await?;
            }
        }
        Work::Run(id) => stop(host, "factory_run_stop", run_stop_params(id)).await?,
        Work::Routine(_) => {}
    }
    Database::open(db_path)
        .and_then(|db| db.remote_work_stopped(host.work_host(), work))
        .map_err(|e| e.to_string())?;
    Ok(true)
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
/// cannot be stopped now is left to the [`Remover`]. A host without a
/// database just stops them.
pub(crate) async fn stop_started_by(host: &dyn RpcHost, caller: &CallerContext, works: &[Work]) {
    let requested = host.db_path().and_then(|path| {
        let starter = Starter::from_caller(caller).ok()?;
        let db = Database::open(&path).ok()?;
        for work in works {
            db.request_work_stop(host.work_host(), work, &starter)
                .ok()?;
        }
        Some(path)
    });
    if let Some(path) = requested {
        if stop_all(host, &path, works).await > 0 {
            remote_work::changed();
        }
        return;
    }
    let stops = works.iter().map(|work| async move {
        let stopped = match work {
            Work::Chat(id) => stop(host, "stop_agent", json!({ "chat_session_id": id })).await,
            Work::Run(id) => stop(host, "factory_run_stop", run_stop_params(id)).await,
            Work::Routine(_) => Ok(()),
        };
        if let Err(error) = stopped {
            tracing::warn!(target: "claudette::relay", ?work, %error, "could not stop what a relayed session started");
        }
    });
    futures_util::future::join_all(stops).await;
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
