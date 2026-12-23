//! Composer voice dictation: the mic button streams native speech
//! recognition into the chat's draft.
//!
//! - [`controller`]: the pure state machine and draft splicing (UI thread).
//! - [`engine`]: the `SpeechEngine` contract and the worker-side runner.
//! - `macos`: Apple Speech via the Swift bridge `build.rs` compiles.
//! - [`worker_engine`]: Linux and Windows, through the `claudette-voice` worker.
//! - `unsupported`: Linux's system provider, and macOS without the bridge.
//!
//! The mic button and dictation shortcuts move the controller and send
//! `VoiceCmd::Start`/`Stop`; the worker runs the engine on the blocking pool,
//! and its transcripts come back as `Event::Voice` updates.
//!
//! At launch the engine is a unit value. Only an explicit mic click or
//! keyboard gesture can issue a Start. A mic click and "Set up permissions" in
//! Settings are the only two routes to a permission prompt.

pub mod controller;
pub mod engine;
pub(crate) mod hotkeys;
mod latency;
#[cfg(all(target_os = "macos", claudette_speech_bridge))]
mod macos;
pub(crate) mod meter;
pub(crate) mod model;
#[cfg(all(target_os = "macos", claudette_speech_bridge))]
mod offline;
#[cfg(not(any(windows, all(target_os = "macos", claudette_speech_bridge))))]
mod unsupported;
#[cfg(any(test, not(target_os = "macos")))]
mod worker_engine;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{Command, Event, ToastKind, Worker};
use crate::state::AppState;
use controller::{Controller, Directive};
#[cfg(all(target_os = "macos", claudette_speech_bridge))]
use macos::PlatformEngine;
#[cfg(not(any(windows, all(target_os = "macos", claudette_speech_bridge))))]
use unsupported::PlatformEngine;

/// The enable flag for system dictation
/// (`enabled_key("voice-platform-system")`): `"false"` turns the mic off.
pub const PLATFORM_ENABLED_KEY: &str = "voice:voice-platform-system:enabled";
pub const SELECTED_KEY: &str = "voice:selected_provider";
pub const SYSTEM_ID: &str = "voice-platform-system";
pub const DISTIL_ID: &str = "voice-distil-whisper-candle";
pub const DISTIL_ENABLED_KEY: &str = "voice:voice-distil-whisper-candle:enabled";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    #[default]
    System,
    Offline,
}
impl Provider {
    fn id(self) -> &'static str {
        match self {
            Self::System => SYSTEM_ID,
            Self::Offline => DISTIL_ID,
        }
    }
    fn engine(self) -> &'static dyn engine::SpeechEngine {
        match self {
            Self::System => &ENGINE,
            #[cfg(all(target_os = "macos", claudette_speech_bridge))]
            Self::Offline => &offline::LOCAL,
            #[cfg(all(target_os = "macos", not(claudette_speech_bridge)))]
            Self::Offline => &unsupported::PlatformEngine,
            #[cfg(not(target_os = "macos"))]
            Self::Offline => &worker_engine::DISTIL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Mic,
    Shortcut,
}

/// How long to wait for the final transcript after a stop before giving up
/// (the bridge's own fallback fires after 3 s).
const FINAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Past the engine's own limit, so its message is the one shown. Off macOS
/// both providers transcribe after the stop.
fn stop_timeout(provider: Provider) -> std::time::Duration {
    #[cfg(not(target_os = "macos"))]
    if cfg!(windows) || provider == Provider::Offline {
        return worker_engine::TRANSCRIPTION_TIMEOUT + FINAL_TIMEOUT;
    }
    match provider {
        Provider::System => FINAL_TIMEOUT,
        Provider::Offline => std::time::Duration::from_secs(95),
    }
}

#[cfg(not(windows))]
static ENGINE: PlatformEngine = PlatformEngine::new();
#[cfg(windows)]
static ENGINE: worker_engine::WorkerEngine =
    worker_engine::WorkerEngine::new(worker_engine::Kind::System);
/// Generation-aware gate so stale permission waits never start or stop a newer recording.
static GATE: engine::SessionGate = engine::SessionGate::new();

#[derive(Debug, Clone)]
pub enum VoiceCmd {
    Status,
    /// Ask for the system provider's permissions, without recording.
    Prepare,
    Model(model::Task),
    Start {
        generation: u64,
        source: Source,
        provider: Provider,
    },
    Stop {
        generation: u64,
        provider: Provider,
    },
}

#[derive(Debug, Clone)]
pub enum VoiceUpdate {
    Status(engine::Availability),
    /// The answer to `VoiceCmd::Prepare`.
    Prepared(engine::Availability),
    /// Microphone access for offline recording (macOS).
    #[cfg_attr(
        not(all(target_os = "macos", claudette_speech_bridge)),
        allow(dead_code)
    )]
    Microphone(engine::Availability),
    Model(model::State),
    Started {
        generation: u64,
    },
    Level {
        generation: u64,
        level: f32,
    },
    Partial {
        generation: u64,
        text: String,
    },
    Final {
        generation: u64,
        text: String,
    },
    Failed {
        generation: u64,
        message: String,
    },
    Timeout {
        generation: u64,
    },
}

#[derive(Debug, Default)]
pub struct VoiceUi {
    pub controller: Controller,
    pub model: model::State,
    provider: Provider,
    pub availability: Option<engine::Availability>,
    pub microphone: Option<engine::Availability>,
    /// "Set up permissions" was clicked and the prompts are up.
    pub preparing: bool,
    /// The running (or last) recording's input level.
    pub meter: Option<meter::Meter>,
    hold: Option<(hotkeys::Button, u64)>,
    pub(crate) captured_modifier: Option<&'static str>,
}

impl VoiceUi {
    /// The recording provider's name.
    pub fn provider_name(&self) -> &'static str {
        match self.provider {
            Provider::System => "System dictation",
            Provider::Offline => "Distil-Whisper Large v3",
        }
    }
    pub fn stop(&self, generation: u64) -> VoiceCmd {
        VoiceCmd::Stop {
            generation,
            provider: self.provider,
        }
    }
    pub fn can_manage_model(&self) -> bool {
        self.model.progress.is_none()
            && matches!(
                self.controller.phase(),
                controller::Phase::Idle | controller::Phase::Error(_)
            )
    }
    pub fn indicator(&self, chat_session_id: &str) -> controller::Indicator {
        self.controller.indicator(chat_session_id)
    }
}

#[derive(Debug, Clone)]
pub enum VoiceAction {
    Model(model::Task),
    /// "Set up permissions" in Settings, the one prompt besides the mic's.
    SetUp,
    /// The composer mic: start dictating at char index `caret` of the
    /// draft (its end when `None`), or stop the running session.
    Toggle {
        chat_session_id: String,
        caret: Option<usize>,
    },
}

pub async fn dispatch(w: &Worker, cmd: VoiceCmd) {
    match cmd {
        VoiceCmd::Model(task) => model::run(w, task).await,
        VoiceCmd::Status => {
            model::refresh(w).await;
            use engine::SpeechEngine;
            let emitter = w.emitter.clone();
            drop(super::blocking(move || {
                emitter.emit(Event::Voice(Box::new(VoiceUpdate::Status(
                    ENGINE.availability(),
                ))));
                #[cfg(all(target_os = "macos", claudette_speech_bridge))]
                emitter.emit(Event::Voice(Box::new(VoiceUpdate::Microphone(
                    offline::microphone(),
                ))));
            }));
        }
        VoiceCmd::Prepare => {
            let emitter = w.emitter.clone();
            drop(super::blocking(move || {
                emitter.emit(Event::Voice(Box::new(VoiceUpdate::Prepared(
                    engine::set_up(&ENGINE),
                ))));
                #[cfg(all(target_os = "macos", claudette_speech_bridge))]
                emitter.emit(Event::Voice(Box::new(VoiceUpdate::Microphone(
                    offline::microphone(),
                ))));
            }));
        }
        VoiceCmd::Start {
            generation,
            source,
            provider,
        } => {
            let clicked = std::time::Instant::now();
            GATE.latest.fetch_max(generation, Ordering::SeqCst);
            let emitter = w.emitter.clone();
            let emit: engine::Emit = Arc::new(move |u| emitter.emit(Event::Voice(Box::new(u))));
            drop(super::blocking(move || {
                let outcome = engine::run_start(provider.engine(), &GATE, generation, source, emit);
                latency::log(provider.id(), clicked.elapsed(), &outcome);
            }));
        }
        VoiceCmd::Stop {
            generation,
            provider,
        } => {
            drop(super::blocking(move || {
                engine::run_stop(provider.engine(), &GATE, generation)
            }));
            let emitter = w.emitter.clone();
            super::spawn_detached(async move {
                tokio::time::sleep(stop_timeout(provider)).await;
                emitter.emit(Event::Voice(Box::new(VoiceUpdate::Timeout { generation })));
            });
        }
    }
}

pub fn apply(s: &mut AppState, a: VoiceAction) {
    match a {
        VoiceAction::Model(task) => {
            if s.voice.can_manage_model() {
                s.voice.model.progress = Some(0);
                s.voice.model.error = None;
                s.send(Command::Voice(VoiceCmd::Model(task)));
            }
        }
        VoiceAction::SetUp => {
            if !std::mem::replace(&mut s.voice.preparing, true) {
                s.send(Command::Voice(VoiceCmd::Prepare));
            }
        }
        VoiceAction::Toggle {
            chat_session_id,
            caret,
        } => mic(s, &chat_session_id, caret),
    }
}

/// A mic click: start or stop, but abandon a capture that is still opening
/// or waiting for its transcript.
fn mic(s: &mut AppState, cs: &str, caret: Option<usize>) {
    use controller::Indicator;
    if matches!(
        s.voice.indicator(cs),
        Indicator::Starting | Indicator::Finishing
    ) {
        if let Some(generation) = s.voice.controller.cancel(cs) {
            s.send(Command::Voice(s.voice.stop(generation)));
        }
        return;
    }
    toggle(s, cs, caret, Source::Mic);
}

fn provider(s: &AppState) -> Result<Provider, &'static str> {
    let enabled = |key: &str| s.settings.get(key).is_none_or(|v| v != "false");
    match s.settings.get(SELECTED_KEY).map(String::as_str) {
        Some(DISTIL_ID) => {
            if !enabled(DISTIL_ENABLED_KEY) {
                return Err("Distil-Whisper is turned off in Settings → Plugins.");
            }
            let model = &s.voice.model;
            if model.progress.is_some() {
                return Err("Wait for the offline voice model to finish updating.");
            }
            if !model.worker {
                return Err("This build lacks offline voice input. Check Settings → Plugins.");
            }
            if !model.installed {
                return Err("Download Distil-Whisper in Settings → Plugins before recording.");
            }
            return Ok(Provider::Offline);
        }
        Some(SYSTEM_ID) => {}
        None if enabled("voice:auto_provider") => {
            // A ready offline model comes first.
            if enabled(DISTIL_ENABLED_KEY) && offline_ready(s) {
                return Ok(Provider::Offline);
            }
        }
        _ => return Err(crate::i18n::t("modals", "voice_no_ready_provider")),
    }
    enabled(PLATFORM_ENABLED_KEY)
        .then_some(Provider::System)
        .ok_or_else(|| crate::i18n::t("modals", "voice_no_enabled_provider"))
}

fn offline_ready(s: &AppState) -> bool {
    let model = &s.voice.model;
    model.worker && model.installed && model.progress.is_none()
}

fn toggle(s: &mut AppState, cs: &str, caret: Option<usize>, source: Source) {
    let idle = matches!(
        s.voice.controller.phase(),
        controller::Phase::Idle | controller::Phase::Error(_)
    );
    if idle {
        match provider(s) {
            Ok(p) => s.voice.provider = p,
            Err(message) => {
                if s.settings.get(SELECTED_KEY).is_some_and(|v| v == DISTIL_ID)
                    && s.settings
                        .get(DISTIL_ENABLED_KEY)
                        .is_none_or(|v| v != "false")
                    && s.voice.model.worker
                    && !s.voice.model.installed
                    && s.voice.model.progress.is_none()
                {
                    crate::views::settings::open_at(s, "plugins");
                    s.settings_ui.focus_search = false;
                    let plugins = &mut s.settings_ui.system.plugins;
                    plugins.expanded.insert(DISTIL_ID.into());
                    plugins.focus_download = true;
                    return;
                }
                s.toasts.push(ToastKind::Info, message);
                return;
            }
        }
    }
    let draft = s.composer(cs).text.clone();
    match s.voice.controller.toggle(cs, &draft, caret) {
        Directive::Start { generation } => s.send(Command::Voice(VoiceCmd::Start {
            generation,
            source,
            provider: s.voice.provider,
        })),
        Directive::Stop { generation } => s.send(Command::Voice(s.voice.stop(generation))),
        Directive::Wait => {}
    }
}

pub fn apply_update(s: &mut AppState, u: VoiceUpdate) {
    let c = &mut s.voice.controller;
    let mut scratch = String::new();
    let draft = match c.session().and_then(|cs| s.composers.get_mut(cs)) {
        Some(composer) => &mut composer.text,
        None => &mut scratch,
    };
    match u {
        VoiceUpdate::Model(state) => s.voice.model = state,
        VoiceUpdate::Status(status) => s.voice.availability = Some(status),
        VoiceUpdate::Microphone(status) => s.voice.microphone = Some(status),
        VoiceUpdate::Prepared(status) => {
            s.voice.preparing = false;
            s.voice.availability = Some(status);
        }
        VoiceUpdate::Started { generation } => {
            c.started(generation);
            if c.recording(generation) {
                s.voice.meter = Some(meter::Meter::new());
            }
        }
        VoiceUpdate::Level { generation, level } => {
            if c.recording(generation)
                && let Some(meter) = &mut s.voice.meter
            {
                meter.push(level);
            }
        }
        VoiceUpdate::Partial { generation, text } => c.partial(generation, &text, draft),
        VoiceUpdate::Final { generation, text } => c.finish(generation, &text, draft),
        VoiceUpdate::Failed {
            generation,
            message,
        } => {
            if let Some(message) = c.fail(generation, &message) {
                s.toasts.push(ToastKind::Error, message);
            }
        }
        VoiceUpdate::Timeout { generation } => c.timeout(generation),
    }
}
