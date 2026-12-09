//! Fakes for the reconnect tests: a transport, a connector and a recording
//! sink, driven by tokio's paused clock.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use claudette::transport::{ServerEvent, Transport};
use tokio::sync::{Notify, broadcast, watch};

use crate::link::{
    Backoff, Clock, ConnectError, ConnectionStatus, Connector, LinkEnv, LinkSink, LinkSpec,
};
use crate::state::Route;

/// How a [`FakeTransport`] answers `send`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// `{"result": "ok"}`.
    Ok,
    /// Never answers (a socket iOS suspended under us).
    Hang,
}

pub struct FakeTransport {
    pub events: broadcast::Sender<ServerEvent>,
    closed: watch::Sender<bool>,
    connected: AtomicBool,
    reply: Mutex<Reply>,
    pub sends: AtomicUsize,
    pub closes: AtomicUsize,
}

impl FakeTransport {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            events: broadcast::channel(16).0,
            closed: watch::channel(false).0,
            connected: AtomicBool::new(true),
            reply: Mutex::new(Reply::Ok),
            sends: AtomicUsize::new(0),
            closes: AtomicUsize::new(0),
        })
    }

    /// The socket dropped.
    pub fn drop_link(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.closed.send_replace(true);
    }

    /// The socket is gone but `closed()` has not fired yet.
    pub fn close_quietly(&self) {
        self.connected.store(false, Ordering::SeqCst);
    }

    pub fn set_reply(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    pub fn emit(&self, name: &str) {
        let _ = self.events.send(ServerEvent {
            event: name.into(),
            payload: serde_json::json!({}),
        });
    }
}

#[async_trait::async_trait]
impl Transport for FakeTransport {
    async fn send(&self, _request: serde_json::Value) -> Result<serde_json::Value, String> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        if !self.connected.load(Ordering::SeqCst) {
            return Err("Connection closed".into());
        }
        let reply = *self.reply.lock().unwrap();
        match reply {
            Reply::Ok => Ok(serde_json::json!({ "result": "ok" })),
            Reply::Hang => std::future::pending().await,
        }
    }
    fn event_stream(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }
    async fn close(&self) -> Result<(), String> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        self.connected.store(false, Ordering::SeqCst);
        Ok(())
    }
    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
    fn closed(&self) -> watch::Receiver<bool> {
        self.closed.subscribe()
    }
}

/// One scripted connect outcome.
pub enum Outcome {
    Connect(Arc<FakeTransport>),
    Fail(ConnectError),
    /// Wait until the gate is opened, then connect.
    Gated(Arc<Notify>, Arc<FakeTransport>),
}

/// Plays scripted outcomes; once they run out, every attempt is
/// unreachable. Records when each attempt started.
#[derive(Default)]
pub struct FakeConnector {
    script: Mutex<VecDeque<Outcome>>,
    pub attempts: Mutex<Vec<tokio::time::Instant>>,
}

impl FakeConnector {
    pub fn new(script: impl IntoIterator<Item = Outcome>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into_iter().collect()),
            attempts: Mutex::new(Vec::new()),
        })
    }

    pub fn push(&self, outcome: Outcome) {
        self.script.lock().unwrap().push_back(outcome);
    }

    pub fn count(&self) -> usize {
        self.attempts.lock().unwrap().len()
    }
}

#[async_trait::async_trait]
impl Connector for FakeConnector {
    async fn connect(&self) -> Result<Arc<dyn Transport>, ConnectError> {
        self.attempts
            .lock()
            .unwrap()
            .push(tokio::time::Instant::now());
        let next = self.script.lock().unwrap().pop_front();
        match next {
            Some(Outcome::Connect(t)) => Ok(t),
            Some(Outcome::Fail(e)) => Err(e),
            Some(Outcome::Gated(gate, t)) => {
                gate.notified().await;
                Ok(t)
            }
            None => Err(ConnectError::Unreachable),
        }
    }
}

/// Everything a sink was told.
#[derive(Default)]
pub struct Recorder {
    pub states: Mutex<Vec<ConnectionStatus>>,
    pub resumed: Mutex<Vec<String>>,
    pub events: Mutex<Vec<(String, String)>>,
}

impl Recorder {
    pub fn last_state(&self) -> Option<ConnectionStatus> {
        self.states.lock().unwrap().last().cloned()
    }
    pub fn resumed_count(&self) -> usize {
        self.resumed.lock().unwrap().len()
    }
    pub fn event_count(&self) -> usize {
        self.events.lock().unwrap().len()
    }
}

impl LinkSink for Recorder {
    fn state(&self, status: &ConnectionStatus) {
        self.states.lock().unwrap().push(status.clone());
    }
    fn resumed(&self, connection_id: &str) {
        self.resumed.lock().unwrap().push(connection_id.to_string());
    }
    fn event(&self, connection_id: &str, event: ServerEvent) {
        self.events
            .lock()
            .unwrap()
            .push((connection_id.to_string(), event.event));
    }
}

/// Wall time that follows tokio's (paused) clock from a fixed epoch.
pub struct TestClock {
    start: tokio::time::Instant,
}

pub const EPOCH_MS: i64 = 1_800_000_000_000;

impl TestClock {
    pub fn new() -> Self {
        Self {
            start: tokio::time::Instant::now(),
        }
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        EPOCH_MS + self.start.elapsed().as_millis() as i64
    }
}

/// A test environment: full jitter (delays at their maximum), the default
/// backoff, a one-second probe.
pub fn env(sink: Arc<Recorder>) -> LinkEnv {
    LinkEnv {
        sink,
        clock: Arc::new(TestClock::new()),
        jitter: Arc::new(|| 1.0),
        // Every drop counts as after a stable link unless a test says
        // otherwise (the flap test uses the default).
        backoff: Backoff {
            stable_after: std::time::Duration::ZERO,
            ..Backoff::default()
        },
        probe_timeout: std::time::Duration::from_secs(1),
    }
}

pub fn spec(id: &str) -> LinkSpec {
    LinkSpec {
        id: id.into(),
        route: Route::Direct {
            host: "mac.local".into(),
            port: 7683,
            fingerprint: "pinned".into(),
        },
        server_name: "Mac".into(),
    }
}

/// Let spawned tasks run until they are all waiting.
pub async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}
