//! Mobile-side connection registry. Holds the active `Transport` for each
//! paired server so the webview can issue RPC calls without re-establishing
//! the WSS connection on every invoke, and (#1181) the state of each
//! supervised connection: the [`crate::link::Supervisor`] that reconnects
//! it, its [`LinkState`] and when data last arrived. The heavy lifting
//! lives in `claudette::transport::ws::WebSocketTransport` and
//! [`crate::link`].

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use claudette::transport::Transport;
use tokio::sync::{Notify, RwLock, oneshot};
use tokio::task::JoinHandle;

use crate::link::{
    ConnectionStatus, Connector, LinkEnv, LinkSpec, LinkState, SuperviseError, Supervisor,
    close_within,
};

/// One live remote connection on the phone — either to a desktop GUI's
/// embedded server or to a standalone `claudette-server`. The
/// `event_forwarder` field holds a background task that consumes the
/// transport's broadcast stream and re-emits each `ServerEvent` to the
/// webview via `app_handle.emit`. Cancelled on drop so reconnecting
/// doesn't leak duplicate forwarders.
pub struct Connection {
    pub id: String,
    pub route: Route,
    pub server_name: String,
    pub transport: Arc<dyn Transport>,
    pub event_forwarder: Option<JoinHandle<()>>,
}

/// How a connection reaches its server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Direct WSS to a paired server, its TLS certificate pinned.
    Direct {
        host: String,
        port: u16,
        fingerprint: String,
    },
    /// A relayed session to one of the account's devices (#1122),
    /// end-to-end encrypted to that device's key.
    Relay { origin: String, device_id: String },
}

impl Clone for Connection {
    fn clone(&self) -> Self {
        // The event-forwarder task is owned by the registry entry; clones
        // (handed out to RPC commands) don't take a join handle. Only the
        // canonical entry in `ConnectionManager` keeps `event_forwarder`
        // populated, and removing that entry aborts the task.
        Self {
            id: self.id.clone(),
            route: self.route.clone(),
            server_name: self.server_name.clone(),
            transport: Arc::clone(&self.transport),
            event_forwarder: None,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(handle) = self.event_forwarder.take() {
            handle.abort();
        }
    }
}

/// The bookkeeping of a supervised connection or a relayed session.
struct Link {
    /// Which task (a supervisor, or a relayed session's watcher) owns the id
    /// now. One whose generation is no longer current (replaced or removed)
    /// can change nothing.
    generation: u64,
    status: ConnectionStatus,
    /// Wakes the supervisor: skip a backoff wait, or check a live link.
    kick: Arc<Notify>,
    task: Option<JoinHandle<()>>,
}

/// Registry of currently-open connections, keyed by an opaque connection
/// id the mobile app generates on first pair. Cheap to clone: clones share
/// the same registry (supervisor tasks hold one).
#[derive(Default, Clone)]
pub struct ConnectionManager {
    inner: Arc<RwLock<HashMap<String, Connection>>>,
    /// Lock order: `inner` before `links`, and `links` is never held across
    /// an await.
    links: Arc<Mutex<HashMap<String, Link>>>,
    next_generation: Arc<AtomicU64>,
    /// Ids [`Self::forget`] removed. Never supervised again (ids are UUIDs
    /// and never reused). Changed and checked only under the `links` lock.
    forgotten: Arc<Mutex<HashSet<String>>>,
    /// When relayed sessions were left; see [`OpenTicket`].
    left: Arc<Mutex<Left>>,
}

#[derive(Default)]
struct Left {
    all: u64,
    ids: HashMap<String, u64>,
}

/// Taken when a relayed session starts to open. Opening takes seconds; if
/// the user leaves the machine or turns the relay off meanwhile, the ticket
/// is void and the finished session is closed instead of registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenTicket {
    all: u64,
    id: u64,
}

/// Stop a connection's task and wait until it has stopped.
async fn stop(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
}

impl ConnectionManager {
    pub async fn insert(&self, conn: Connection) {
        let mut map = self.inner.write().await;
        map.insert(conn.id.clone(), conn);
    }

    pub async fn get(&self, id: &str) -> Option<Connection> {
        let map = self.inner.read().await;
        map.get(id).cloned()
    }

    /// Remove a connection. A supervised one stops reconnecting first, so a
    /// socket closing after a disconnect or forget never brings it back.
    pub async fn remove(&self, id: &str) -> Option<Connection> {
        let (conn, task) = {
            let mut map = self.inner.write().await;
            self.take(&mut map, id)
        };
        stop(task).await;
        conn
    }

    /// Take the connection and the link of `id` out in one step under both
    /// locks, so a session registered meanwhile is taken whole or not at
    /// all. Once its link is gone a task can install or report nothing; it
    /// is aborted here, and [`stop`] waits for it.
    fn take(
        &self,
        map: &mut HashMap<String, Connection>,
        id: &str,
    ) -> (Option<Connection>, Option<JoinHandle<()>>) {
        let task = self.links().remove(id).and_then(|l| l.task);
        if let Some(task) = &task {
            task.abort();
        }
        (map.remove(id), task)
    }

    /// Forget `id` for good, then [`Self::remove`] it: a `supervise` of
    /// `id` that was already under way (say a `connect_saved` that read the
    /// record before it was deleted) is either stopped here or refused, so
    /// no supervisor outlives the forget.
    pub async fn forget(&self, id: &str) -> Option<Connection> {
        {
            let _links = self.links();
            self.forgotten
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(id.to_string());
        }
        self.remove(id).await
    }

    pub async fn list(&self) -> Vec<Connection> {
        let map = self.inner.read().await;
        map.values().cloned().collect()
    }

    fn links(&self) -> std::sync::MutexGuard<'_, HashMap<String, Link>> {
        self.links.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Supervise connection `spec.id`: replace whatever ran under that id,
    /// connect (or start from `initial`, an already-authenticated
    /// transport), and keep it connected until [`Self::remove`]. Returns the
    /// state once the first connect has settled: connected, or reconnecting
    /// after a network failure (it keeps retrying), or the auth failure that
    /// stopped it (also reported as `auth_failed`; nothing retries).
    pub async fn supervise(
        &self,
        spec: LinkSpec,
        connector: Arc<dyn Connector>,
        env: LinkEnv,
        initial: Option<Arc<dyn Transport>>,
    ) -> Result<ConnectionStatus, SuperviseError> {
        if let Some(old) = self.remove(&spec.id).await {
            let _ = old.transport.close().await;
        }
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let kick = Arc::new(Notify::new());
        let (tx, rx) = oneshot::channel();
        let id = spec.id.clone();
        let id_for_status = id.clone();
        let supervisor = Supervisor {
            spec,
            connector,
            env,
            manager: self.clone(),
            generation,
            kick: Arc::clone(&kick),
            first: Some(tx),
            initial,
        };
        let old = {
            let mut links = self.links();
            // Checked under the lock `forget` marks under: either the mark
            // is seen here, or this link is in place for `forget` to stop.
            if self
                .forgotten
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(&id)
            {
                return Err(SuperviseError::Forgotten);
            }
            // Spawned under the lock, so a concurrent `supervise` of the same
            // id either sees this link (and stops it) or is seen by it.
            let task = tokio::spawn(supervisor.run());
            links.insert(
                id.clone(),
                Link {
                    generation,
                    status: ConnectionStatus {
                        connection_id: id,
                        state: LinkState::Connecting,
                        last_data_at: None,
                    },
                    kick,
                    task: Some(task),
                },
            )
        };
        if let Some(task) = old.and_then(|l| l.task) {
            task.abort();
            let _ = task.await;
        }
        // `tx` is dropped unsent only when the supervisor was stopped before
        // its first connect settled: replaced by another `supervise` (report
        // what that one says), or removed or forgotten (an error: nothing
        // supervises the id).
        match rx.await {
            Ok(outcome) => outcome.map_err(SuperviseError::Auth),
            Err(_) => self
                .link_status(&id_for_status)
                .ok_or(SuperviseError::Forgotten),
        }
    }

    fn left(&self) -> std::sync::MutexGuard<'_, Left> {
        self.left.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A relayed session `id` starts to open.
    pub fn open_ticket(&self, id: &str) -> OpenTicket {
        let left = self.left();
        OpenTicket {
            all: left.all,
            id: left.ids.get(id).copied().unwrap_or_default(),
        }
    }

    /// The user leaves `id`: void its open tickets and remove it, in one step.
    /// An open that finishes before is removed, one that finishes later is
    /// refused, and one started later is left alone.
    pub async fn leave(&self, id: &str) -> Option<Connection> {
        let (conn, task) = {
            let mut map = self.inner.write().await;
            *self.left().ids.entry(id.to_string()).or_default() += 1;
            self.take(&mut map, id)
        };
        stop(task).await;
        conn
    }

    /// [`Self::leave`] for every connection whose id starts with `prefix`,
    /// and every one still opening, in one step.
    pub async fn leave_all(&self, prefix: &str) -> Vec<Connection> {
        let taken: Vec<_> = {
            let mut map = self.inner.write().await;
            self.left().all += 1;
            // An ended session has a link and no connection.
            let ids: Vec<String> = self.links().keys().cloned().collect();
            ids.iter()
                .filter(|id| id.starts_with(prefix))
                .map(|id| self.take(&mut map, id))
                .collect()
        };
        let mut conns = Vec::new();
        for (conn, task) in taken {
            stop(task).await;
            conns.extend(conn);
        }
        conns
    }

    /// Register `conn`, a relayed session that is already up, and run
    /// `watcher` to report its state ([`crate::relay_link`]). Whatever ran
    /// under that id is stopped and closed first. `watcher` gets its
    /// generation, the foreground kick, and whether it replaced a session
    /// that was still registered. `None`: `ticket` is void, and `conn` was
    /// closed.
    pub(crate) async fn adopt<F>(
        &self,
        ticket: OpenTicket,
        conn: Connection,
        watcher: impl FnOnce(u64, Arc<Notify>, bool) -> F,
    ) -> Option<ConnectionStatus>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let id = conn.id.clone();
        let status = ConnectionStatus {
            connection_id: id.clone(),
            state: LinkState::Connected,
            last_data_at: None,
        };
        // The check, the removal of the old session and the registration are
        // one step: a refused session touches nothing, and `leave` comes
        // either before or after all of it.
        let mut map = self.inner.write().await;
        if self.open_ticket(&id) != ticket {
            drop(map);
            close_within(conn.transport.as_ref()).await;
            return None;
        }
        let (old, old_task) = self.take(&mut map, &id);
        // In place before the watcher reports `connected`: the webview may
        // send a request at once.
        map.insert(id.clone(), conn);
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let kick = Arc::new(Notify::new());
        let watching = watcher(generation, Arc::clone(&kick), old.is_some());
        {
            // Held across the spawn: a watcher that reports before its link
            // is in place would not be heard.
            let mut links = self.links();
            let task = tokio::spawn(async move {
                // So a state the old one reports never follows this one's.
                stop(old_task).await;
                watching.await;
            });
            links.insert(
                id,
                Link {
                    generation,
                    status: status.clone(),
                    kick,
                    task: Some(task),
                },
            );
        }
        drop(map);
        if let Some(old) = old {
            close_within(old.transport.as_ref()).await;
        }
        Some(status)
    }

    /// The status of `id` if it is supervised.
    pub fn link_status(&self, id: &str) -> Option<ConnectionStatus> {
        self.links().get(id).map(|l| l.status.clone())
    }

    /// Connect `spec.id` unless a supervisor is already keeping it
    /// connected: then a connected link is left alone (and checked), and
    /// one between retries retries now; the returned status is its state at
    /// that moment, so a caller never mistakes a dead link for a live one.
    /// A connection that failed authentication, or has no supervisor, is
    /// supervised afresh. So tapping a server again never replaces a live
    /// link or a running reconnect loop.
    pub async fn ensure_supervised(
        &self,
        spec: LinkSpec,
        connector: Arc<dyn Connector>,
        env: LinkEnv,
    ) -> Result<ConnectionStatus, SuperviseError> {
        {
            let links = self.links();
            if let Some(link) = links.get(&spec.id)
                && !matches!(
                    link.status.state,
                    LinkState::AuthFailed { .. } | LinkState::Connecting
                )
            {
                link.kick.notify_one();
                return Ok(link.status.clone());
            }
        }
        self.supervise(spec, connector, env, None).await
    }

    /// Record `state` for the current supervisor of `id`; the status to
    /// emit, or `None` if `generation` is stale.
    pub(crate) fn set_link_state(
        &self,
        id: &str,
        generation: u64,
        state: LinkState,
    ) -> Option<ConnectionStatus> {
        let mut links = self.links();
        let link = links.get_mut(id).filter(|l| l.generation == generation)?;
        link.status.state = state;
        Some(link.status.clone())
    }

    /// Install `conn` if `generation` still owns its id. Otherwise `conn` is
    /// dropped, which aborts its forwarder.
    pub(crate) async fn install(&self, generation: u64, conn: Connection) {
        let mut map = self.inner.write().await;
        let current = self
            .links()
            .get(&conn.id)
            .is_some_and(|l| l.generation == generation);
        if current {
            map.insert(conn.id.clone(), conn);
        }
    }

    /// Drop the registry entry of `id` (aborting its forwarder) without
    /// stopping the supervisor, if `generation` still owns it.
    pub(crate) async fn detach(&self, id: &str, generation: u64) {
        let mut map = self.inner.write().await;
        let current = self
            .links()
            .get(id)
            .is_some_and(|l| l.generation == generation);
        if current {
            map.remove(id);
        }
    }

    /// Record that data arrived on `id` at `now_ms`. Not emitted by itself:
    /// the next state event and [`Self::statuses`] carry it.
    pub fn touch(&self, id: &str, now_ms: i64) {
        if let Some(link) = self.links().get_mut(id) {
            link.status.last_data_at = Some(now_ms);
        }
    }

    /// The state of every supervised connection and relayed session, for a
    /// cold UI start.
    pub fn statuses(&self) -> Vec<ConnectionStatus> {
        let mut all: Vec<_> = self.links().values().map(|l| l.status.clone()).collect();
        all.sort_by(|a, b| a.connection_id.cmp(&b.connection_id));
        all
    }

    /// The state of `id` if it is supervised.
    pub fn link_state(&self, id: &str) -> Option<LinkState> {
        self.links().get(id).map(|l| l.status.state.clone())
    }

    /// The app is back in the foreground: every supervisor checks its link
    /// now, and one waiting out a backoff retries at once. Connections that
    /// failed authentication have no supervisor and stay as they are.
    pub fn resume_all(&self) {
        for link in self.links().values() {
            link.kick.notify_one();
        }
    }
}
