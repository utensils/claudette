//! Relay path counters (issue #1130): which path each relayed session ran
//! on, for how long, how many bytes it carried, and how its direct
//! upgrades went. Kept on this machine only.
//!
//! - [`PathMeter`]: one logical session's counters. The host keeps one on
//!   each [`super::session::LogicalSession`], the guest one per
//!   [`super::session::RelayTransport`].
//! - [`PathBytes`]: a transport's byte counter, tagged with its path. The
//!   hot path is one relaxed atomic add per frame; nothing else happens
//!   per frame.
//! - [`PathStatsRecorder`]: takes a meter's deltas when the session
//!   changes path, detaches or ends (and once a minute while it is live)
//!   and writes them to SQLite off the async threads.
//!
//! **Privacy.** Nothing here talks to the network: the recorder's only
//! output is the local database (a test scans this file for network
//! imports). A row holds a random id of its own, the side, path kinds,
//! durations, byte counts and upgrade counts: no device, account, name,
//! fingerprint or address, and never an error message (a probe error can
//! name a host and port). The row's id is not the logical session id:
//! that one appears next to the device and account in
//! `chat_attributions` and next to the peer address in the direct
//! listener's logs, so storing it would let a row be joined to who
//! connected.
//!
//! **Churn.** A session gets a row only once a transport attaches: a
//! guest that opens sessions and abandons them before attaching cannot
//! push real history out of the retention cap.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::db::{Database, RelayPathDelta, RelayPathUsage};
pub use crate::model::{RelayPathKind, RelayPathStats, RelaySessionSide};

/// Live sessions are flushed this often, so the totals move during a long
/// session too.
pub const LIVE_FLUSH_INTERVAL: Duration = Duration::from_secs(60);

/// Deltas kept for a retry while the database cannot be written. Past
/// this the oldest go: the counters are a convenience, and an unwritable
/// database must not grow memory without bound.
const MAX_QUEUED: usize = 10_000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_ms() -> u64 {
    crate::relay::encoding::now_ms()
}

impl From<super::session::TransportPath> for RelayPathKind {
    fn from(p: super::session::TransportPath) -> Self {
        match p {
            super::session::TransportPath::Pipe => Self::Pipe,
            super::session::TransportPath::Direct => Self::Direct,
        }
    }
}

#[derive(Debug, Default)]
struct ByteCells {
    inbound: AtomicU64,
    outbound: AtomicU64,
}

impl ByteCells {
    fn take(&self) -> (u64, u64) {
        (
            self.inbound.swap(0, Ordering::Relaxed),
            self.outbound.swap(0, Ordering::Relaxed),
        )
    }
}

/// One path's byte counter. Cheap to clone; clones count into the same
/// cells. Every transport on the same path of a session shares them, so
/// a pipe still draining after a cutover keeps counting as the pipe.
#[derive(Debug, Clone, Default)]
pub struct PathBytes(Arc<ByteCells>);

impl PathBytes {
    /// A counter nothing reads (no session to count for).
    pub fn detached() -> Self {
        Self::default()
    }

    #[inline]
    pub fn add_in(&self, n: usize) {
        self.0.inbound.fetch_add(n as u64, Ordering::Relaxed);
    }

    #[inline]
    pub fn add_out(&self, n: usize) {
        self.0.outbound.fetch_add(n as u64, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct Segments {
    /// The path the session is on now, and since when. `None` while no
    /// transport is attached.
    current: Option<(RelayPathKind, Instant)>,
    /// The path it is on, or was on last.
    last: RelayPathKind,
    /// Time per path not yet flushed.
    durations_ms: [u64; 3],
    /// A transport has carried the session at least once. Nothing is
    /// recorded before (see the module docs on churn).
    attached: bool,
    /// The row exists (a first flush was recorded).
    written: bool,
    ended: bool,
}

/// One logical session's counters (see the module docs).
#[derive(Debug)]
pub struct PathMeter {
    /// This meter's own random row id, never the logical session id.
    record_id: String,
    side: RelaySessionSide,
    started_at_ms: u64,
    bytes: [PathBytes; 3],
    offers: AtomicU64,
    attempts: AtomicU64,
    successes: AtomicU64,
    failures: AtomicU64,
    fallbacks: AtomicU64,
    segments: Mutex<Segments>,
    recorder: OnceLock<PathStatsRecorder>,
}

impl PathMeter {
    /// Counters for a session not yet on any path, under a fresh random
    /// row id (see the module docs on privacy). Nothing is recorded until
    /// [`Self::record_to`] and the first [`Self::enter`].
    pub fn new(side: RelaySessionSide) -> Arc<Self> {
        Arc::new(Self {
            record_id: Uuid::new_v4().to_string(),
            side,
            started_at_ms: now_ms(),
            bytes: Default::default(),
            offers: AtomicU64::new(0),
            attempts: AtomicU64::new(0),
            successes: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            fallbacks: AtomicU64::new(0),
            segments: Mutex::new(Segments {
                current: None,
                last: RelayPathKind::Pipe,
                durations_ms: [0; 3],
                attached: false,
                written: false,
                ended: false,
            }),
            recorder: OnceLock::new(),
        })
    }

    /// Record this session's counters through `recorder` from now on.
    /// What was counted before is kept and goes out with the first flush
    /// after a transport attached. Only the first recorder counts.
    pub fn record_to(self: &Arc<Self>, recorder: &PathStatsRecorder) {
        if self.recorder.set(recorder.clone()).is_ok() {
            recorder.track(self);
            self.flush();
        }
    }

    /// The id this session's row is stored under: random, and unrelated
    /// to the logical session id.
    pub fn record_id(&self) -> &str {
        &self.record_id
    }

    /// The byte counter of `path`, for the transport on it.
    pub fn bytes(&self, path: RelayPathKind) -> PathBytes {
        self.bytes[path.index()].clone()
    }

    /// A direct offer was sent (host) or received (guest).
    pub fn upgrade_offered(&self) {
        self.offers.fetch_add(1, Ordering::Relaxed);
    }

    /// A direct upgrade was tried.
    pub fn upgrade_attempted(&self) {
        self.attempts.fetch_add(1, Ordering::Relaxed);
    }

    /// The upgrade tried last did not work; the session stays where it
    /// was.
    pub fn upgrade_failed(&self) {
        self.failures.fetch_add(1, Ordering::Relaxed);
        self.flush();
    }

    /// The session moved to a direct path after an upgrade.
    pub fn upgrade_succeeded(&self, path: RelayPathKind) {
        self.successes.fetch_add(1, Ordering::Relaxed);
        self.enter(path);
    }

    /// A transport on `path` now carries the session. Coming back to the
    /// pipe from a direct path counts as a fallback.
    pub fn enter(&self, path: RelayPathKind) {
        let mut s = lock(&self.segments);
        if s.ended {
            return;
        }
        Self::close_segment(&mut s);
        if path == RelayPathKind::Pipe && s.last != RelayPathKind::Pipe {
            self.fallbacks.fetch_add(1, Ordering::Relaxed);
        }
        s.current = Some((path, Instant::now()));
        s.last = path;
        s.attached = true;
        self.flush_locked(&mut s);
    }

    /// No transport carries the session any more (it may resume).
    pub fn leave(&self) {
        let mut s = lock(&self.segments);
        if s.ended {
            return;
        }
        Self::close_segment(&mut s);
        self.flush_locked(&mut s);
    }

    /// The session ended. Later calls change nothing.
    pub fn close(&self) {
        let mut s = lock(&self.segments);
        if s.ended {
            return;
        }
        Self::close_segment(&mut s);
        s.ended = true;
        self.flush_locked(&mut s);
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.segments).ended
    }

    /// Flush what was counted so far, the live segment included.
    pub fn flush(&self) {
        let mut s = lock(&self.segments);
        if s.ended {
            return;
        }
        self.flush_locked(&mut s);
    }

    fn close_segment(s: &mut Segments) {
        if let Some((path, since)) = s.current.take() {
            s.durations_ms[path.index()] += since.elapsed().as_millis() as u64;
        }
    }

    fn flush_locked(&self, s: &mut Segments) {
        let Some(recorder) = self.recorder.get() else {
            // Nothing records yet: keep counting.
            return;
        };
        if !s.attached {
            // Never carried: no row (see the module docs on churn).
            return;
        }
        // The live segment up to now; it continues from here.
        if let Some((path, since)) = s.current {
            s.durations_ms[path.index()] += since.elapsed().as_millis() as u64;
            s.current = Some((path, Instant::now()));
        }
        let mut paths = [RelayPathUsage::default(); 3];
        for kind in RelayPathKind::ALL {
            let (bytes_in, bytes_out) = self.bytes[kind.index()].0.take();
            paths[kind.index()] = RelayPathUsage {
                duration_ms: std::mem::take(&mut s.durations_ms[kind.index()]),
                bytes_in,
                bytes_out,
            };
        }
        let delta = RelayPathDelta {
            session_id: self.record_id.clone(),
            side: self.side,
            started_at_ms: self.started_at_ms,
            at_ms: now_ms(),
            ended: s.ended,
            last_path: s.last,
            paths,
            upgrade_offers: self.offers.swap(0, Ordering::Relaxed),
            upgrade_attempts: self.attempts.swap(0, Ordering::Relaxed),
            upgrade_successes: self.successes.swap(0, Ordering::Relaxed),
            upgrade_failures: self.failures.swap(0, Ordering::Relaxed),
            fallbacks: self.fallbacks.swap(0, Ordering::Relaxed),
        };
        let empty = paths.iter().all(RelayPathUsage::is_zero)
            && delta.upgrade_offers == 0
            && delta.upgrade_attempts == 0
            && delta.upgrade_successes == 0
            && delta.upgrade_failures == 0
            && delta.fallbacks == 0;
        // A live session with nothing new and a row already written has
        // nothing to say (the periodic flush of an idle session).
        if empty && s.written && !s.ended {
            return;
        }
        s.written = true;
        recorder.push(delta);
    }
}

#[derive(Debug)]
struct RecorderInner {
    db_path: PathBuf,
    queue: Mutex<Vec<RelayPathDelta>>,
    wake: tokio::sync::Notify,
    live: Mutex<Vec<Weak<PathMeter>>>,
    writer_running: AtomicBool,
    /// Start a writer task when there is work ([`PathStatsRecorder::for_database`]);
    /// an [`PathStatsRecorder::unstarted`] one never does.
    autostart: bool,
}

/// Writes meters' deltas to one database (see the module docs). Cheap to
/// clone.
#[derive(Debug, Clone)]
pub struct PathStatsRecorder(Arc<RecorderInner>);

static RECORDERS: OnceLock<Mutex<HashMap<PathBuf, PathStatsRecorder>>> = OnceLock::new();

/// Clears the writer flag if its task ends without doing so itself (the
/// runtime shutting down), so the next use starts another.
struct WriterRunning {
    inner: Arc<RecorderInner>,
    armed: bool,
}

impl Drop for WriterRunning {
    fn drop(&mut self) {
        if self.armed {
            self.inner.writer_running.store(false, Ordering::SeqCst);
        }
    }
}

impl PathStatsRecorder {
    /// The recorder for `db_path`, shared by every caller in this process
    /// (the host and the guest side). Its writer task runs on the current
    /// Tokio runtime while a session is tracked or a delta waits, and
    /// starts again with the next one; with no runtime, deltas wait for
    /// [`Self::write_pending`].
    pub fn for_database(db_path: &Path) -> Self {
        let mut all = lock(RECORDERS.get_or_init(Default::default));
        all.entry(db_path.to_path_buf())
            .or_insert_with(|| Self::new(db_path, true))
            .clone()
    }

    /// A recorder with no writer task: deltas queue until
    /// [`Self::write_pending`] (or [`Self::take_pending`] in tests).
    pub fn unstarted(db_path: &Path) -> Self {
        Self::new(db_path, false)
    }

    fn new(db_path: &Path, autostart: bool) -> Self {
        Self(Arc::new(RecorderInner {
            db_path: db_path.to_path_buf(),
            queue: Mutex::new(Vec::new()),
            wake: tokio::sync::Notify::new(),
            live: Mutex::new(Vec::new()),
            writer_running: AtomicBool::new(false),
            autostart,
        }))
    }

    /// Start the writer task unless one runs. Called after work was added
    /// (a tracked session or a queued delta), outside the locks.
    fn ensure_writer(&self) {
        if !self.0.autostart {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.0.writer_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let guard = WriterRunning {
            inner: Arc::clone(&self.0),
            armed: true,
        };
        let recorder = self.clone();
        rt.spawn(async move {
            // Bind the whole guard: a field use alone would capture only
            // the field, and the guard would drop before the task runs.
            let mut guard = guard;
            recorder.run_writer().await;
            // `run_writer` cleared the flag itself; a writer started since
            // must not see it cleared again.
            guard.armed = false;
            drop(guard);
        });
    }

    async fn run_writer(&self) {
        let mut tick = tokio::time::interval(LIVE_FLUSH_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            // Work queued before this task started is written first.
            let recorder = self.clone();
            let written = tokio::task::spawn_blocking(move || recorder.write_pending()).await;
            if let Ok(Err(e)) = written {
                tracing::warn!(target: "claudette::relay", error = %e, "could not save relay path counters");
            }
            if self.stop_if_idle() {
                return;
            }
            tokio::select! {
                _ = self.0.wake.notified() => {}
                _ = tick.tick() => self.flush_live(),
            }
        }
    }

    /// With no live session and nothing queued, clear the writer flag and
    /// say so. Both locks are held while deciding, and [`Self::push`] and
    /// [`Self::track`] add work under them before calling
    /// [`Self::ensure_writer`], so work added after this sees the flag
    /// cleared and starts a new writer.
    fn stop_if_idle(&self) -> bool {
        let mut live = lock(&self.0.live);
        live.retain(still_live);
        let queue = lock(&self.0.queue);
        if !live.is_empty() || !queue.is_empty() {
            return false;
        }
        self.0.writer_running.store(false, Ordering::SeqCst);
        true
    }

    fn push(&self, delta: RelayPathDelta) {
        lock(&self.0.queue).push(delta);
        self.0.wake.notify_one();
        self.ensure_writer();
    }

    fn track(&self, meter: &Arc<PathMeter>) {
        {
            let mut live = lock(&self.0.live);
            live.retain(still_live);
            live.push(Arc::downgrade(meter));
        }
        self.ensure_writer();
    }

    /// Flush every live session's counters (the periodic flush).
    pub fn flush_live(&self) {
        let meters: Vec<Arc<PathMeter>> = {
            let mut live = lock(&self.0.live);
            live.retain(still_live);
            live.iter().filter_map(Weak::upgrade).collect()
        };
        for m in meters {
            m.flush();
        }
    }

    /// Write every queued delta now, on this thread (blocking). The
    /// writer task calls it off the async threads; a host stopping calls
    /// it so the last sessions' ends are not lost on quit.
    ///
    /// The write is one transaction, so when opening or writing fails
    /// nothing was stored and the deltas go back on the queue, ahead of
    /// any queued since, for the next try.
    pub fn write_pending(&self) -> Result<(), String> {
        let deltas = std::mem::take(&mut *lock(&self.0.queue));
        if deltas.is_empty() {
            return Ok(());
        }
        let written = Database::open(&self.0.db_path)
            .map_err(|e| e.to_string())
            .and_then(|db| {
                db.relay_path_record(&deltas, now_ms())
                    .map_err(|e| e.to_string())
            });
        if written.is_err() {
            self.requeue(deltas);
        }
        written
    }

    /// Put `deltas` back at the front of the queue, keeping at most
    /// [`MAX_QUEUED`] (the newest).
    fn requeue(&self, mut deltas: Vec<RelayPathDelta>) {
        let mut queue = lock(&self.0.queue);
        deltas.append(&mut queue);
        let excess = deltas.len().saturating_sub(MAX_QUEUED);
        deltas.drain(..excess);
        *queue = deltas;
    }

    /// Whether a writer task is running (tests).
    #[cfg(test)]
    fn writer_running(&self) -> bool {
        self.0.writer_running.load(Ordering::SeqCst)
    }

    /// The queued deltas, taken (tests).
    #[cfg(any(test, feature = "relay-test-support"))]
    pub fn take_pending(&self) -> Vec<RelayPathDelta> {
        std::mem::take(&mut *lock(&self.0.queue))
    }
}

/// Still held by a session that has not ended.
fn still_live(m: &Weak<PathMeter>) -> bool {
    m.upgrade().is_some_and(|m| !m.is_closed())
}

/// The totals in the database at `db_path` (the panel and the CLI).
pub fn read_stats(db_path: &Path) -> Result<RelayPathStats, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    db.relay_path_stats().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
