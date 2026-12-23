//! The platform speech engine contract and the worker-side session runner.
//!
//! macOS privacy-prompt contract (root `AGENTS.md`): `availability()` only
//! reads the authorization state and never prompts. `prepare()` may show the
//! microphone and speech prompts, and has two call sites, one per user click:
//! [`begin`] for the composer mic and [`set_up`] for "Set up permissions" in
//! Settings. Keyboard starts must already be authorized.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Source, VoiceUpdate};

// Only the Apple bridge reports these; elsewhere every check is `Unavailable`.
#[cfg_attr(
    not(all(target_os = "macos", claudette_speech_bridge)),
    allow(dead_code)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Ready,
    /// The OS has not asked the user yet; `prepare()` will.
    NeedsPermission(String),
    /// Denied, unsupported, or missing from this build.
    Unavailable(String),
}

// Only the Apple bridge streams partial transcripts.
#[cfg_attr(
    not(all(target_os = "macos", claudette_speech_bridge)),
    allow(dead_code)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// Linear RMS of about 33 ms of input, 0 to 1.
    Level(f32),
    Partial(String),
    /// Terminal: the session is over.
    Final(String),
    /// Terminal: the session failed.
    Error(String),
}

/// Receives transcripts, on whatever thread the engine calls back on.
pub type Sink = Box<dyn Fn(EngineEvent) + Send + Sync + 'static>;

pub trait SpeechEngine: Send + Sync {
    /// Prompt-safe status: never requests authorization or opens audio.
    fn availability(&self) -> Availability;
    /// Request authorization (may show the OS prompts). Click paths only.
    fn prepare(&self) -> Availability;
    /// Open the microphone and stream into `sink` until stopped. The engine
    /// delivers exactly one terminal event after `Ok`, none after `Err`.
    fn start(&self, sink: Sink) -> Result<(), String>;
    /// Stop capturing; the final transcript follows on the sink.
    fn stop(&self);
}

/// "Set up permissions" in Settings: ask for what has not been asked yet,
/// without opening the microphone. A denied or granted permission is only read.
pub fn set_up(engine: &dyn SpeechEngine) -> Availability {
    match engine.availability() {
        Availability::NeedsPermission(_) => engine.prepare(),
        status => status,
    }
}

/// The mic-click path. Unsupported builds
/// fail on the prompt-safe check without asking for anything. Checks
/// `should_start()` after `prepare()` returns so a delayed permission prompt
/// never starts a session that was already stopped or superseded.
pub fn begin(
    engine: &dyn SpeechEngine,
    source: Source,
    should_start: impl FnOnce() -> bool,
    sink: Sink,
) -> Result<bool, String> {
    let status = match (engine.availability(), source) {
        (Availability::Unavailable(message), _) => return Err(message),
        (Availability::NeedsPermission(_), Source::Shortcut) => {
            return Err(
                "Click the microphone in chat to allow dictation before using its shortcut.".into(),
            );
        }
        (Availability::Ready, Source::Shortcut) => Availability::Ready,
        (_, Source::Mic) => engine.prepare(),
    };
    match status {
        Availability::Ready => {
            if !should_start() {
                return Ok(false);
            }
            engine.start(sink)?;
            Ok(true)
        }
        Availability::NeedsPermission(message) | Availability::Unavailable(message) => Err(message),
    }
}

/// How a start went, for the latency log.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Recording; how long opening the input took, without the permission wait.
    Opened(Duration),
    /// Stopped or superseded while the permission prompt was up.
    Cancelled,
    Failed(String),
}

pub type Emit = Arc<dyn Fn(VoiceUpdate) + Send + Sync + 'static>;

/// Generation-aware dictation state shared across blocking start/stop calls.
#[derive(Default)]
pub struct SessionGate {
    pub latest: AtomicU64,
    pub stopped: AtomicU64,
    pub active: AtomicU64,
}

impl SessionGate {
    pub const fn new() -> Self {
        Self {
            latest: AtomicU64::new(0),
            stopped: AtomicU64::new(0),
            active: AtomicU64::new(0),
        }
    }
}

/// Run one dictation session (blocking: `prepare()` waits on the prompts).
/// Checks generation ownership AFTER `prepare()` returns so a delayed
/// permission dialog never starts or clobbers a newer recording generation.
pub fn run_start(
    engine: &dyn SpeechEngine,
    gate: &SessionGate,
    generation: u64,
    source: Source,
    emit: Emit,
) -> Outcome {
    let on_event = emit.clone();
    let sink: Sink = Box::new(move |event| {
        on_event(match event {
            EngineEvent::Level(level) => VoiceUpdate::Level { generation, level },
            EngineEvent::Partial(text) => VoiceUpdate::Partial { generation, text },
            EngineEvent::Final(text) => VoiceUpdate::Final { generation, text },
            EngineEvent::Error(message) => VoiceUpdate::Failed {
                generation,
                message,
            },
        })
    });
    // `begin` asks this right before it opens the input.
    let mut opening = Instant::now();
    let still_current = || {
        opening = Instant::now();
        gate.stopped.load(Ordering::SeqCst) < generation
            && gate.latest.load(Ordering::SeqCst) <= generation
    };
    match begin(engine, source, still_current, sink) {
        Ok(true) => {
            let opened = opening.elapsed();
            gate.active.store(generation, Ordering::SeqCst);
            emit(VoiceUpdate::Started { generation });
            if (gate.stopped.load(Ordering::SeqCst) >= generation
                || gate.latest.load(Ordering::SeqCst) > generation)
                && gate.active.load(Ordering::SeqCst) == generation
            {
                engine.stop();
            }
            Outcome::Opened(opened)
        }
        Ok(false) => Outcome::Cancelled,
        Err(message) => {
            emit(VoiceUpdate::Failed {
                generation,
                message: message.clone(),
            });
            Outcome::Failed(message)
        }
    }
}

/// The user's stop for `generation`: only stops the engine if no newer
/// generation owns it.
pub fn run_stop(engine: &dyn SpeechEngine, gate: &SessionGate, generation: u64) {
    gate.stopped.fetch_max(generation, Ordering::SeqCst);
    if gate.active.load(Ordering::SeqCst) <= generation
        && gate.latest.load(Ordering::SeqCst) <= generation
    {
        engine.stop();
    }
}
