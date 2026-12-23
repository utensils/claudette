//! Mic-only capture. Run Candle outside the GUI so closing a recording
//! releases its Metal buffers and a failed decoder cannot take down chat.
use super::engine::{Availability, EngineEvent, Sink, SpeechEngine};
use super::{macos, model};
use std::ffi::{c_char, c_void};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

type Receiver = extern "C" fn(*mut c_void, *const f32, usize, u32);
unsafe extern "C" {
    fn claudette_egui_local_status(message: *mut *mut c_char) -> i32;
    fn claudette_egui_local_prepare(message: *mut *mut c_char) -> i32;
    fn claudette_egui_local_start(level: extern "C" fn(f32)) -> *mut c_char;
    fn claudette_egui_local_stop(context: *mut c_void, receive: Receiver) -> *mut c_char;
}

#[derive(Default)]
struct Audio {
    bytes: Vec<u8>,
    rate: u32,
}

extern "C" fn receive(context: *mut c_void, pcm: *const f32, count: usize, rate: u32) {
    if context.is_null() || pcm.is_null() || count > 24 * 1024 * 1024 {
        return;
    }
    // SAFETY: stop supplies an exclusive Audio reference and Swift supplies
    // count contiguous samples. The callback is synchronous and retains neither.
    let (audio, samples) = unsafe {
        (
            &mut *context.cast::<Audio>(),
            std::slice::from_raw_parts(pcm, count),
        )
    };
    audio.bytes = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    audio.rate = rate;
}

struct Recording {
    sink: Sink,
    _access: tokio::sync::MutexGuard<'static, ()>,
}
pub(super) struct OfflineEngine(Mutex<Option<Recording>>);
pub(super) static LOCAL: OfflineEngine = OfflineEngine(Mutex::new(None));

/// Input levels, on the audio thread. Never waits: while a start or stop
/// holds the lock, the level is dropped.
extern "C" fn on_level(level: f32) {
    if let Ok(active) = LOCAL.0.try_lock()
        && let Some(recording) = active.as_ref()
    {
        (recording.sink)(EngineEvent::Level(level));
    }
}

/// Prompt-safe: reads the microphone authorization only.
pub(super) fn microphone() -> Availability {
    let mut msg = std::ptr::null_mut();
    // SAFETY: Swift initializes a string returned to macos::take.
    let code = unsafe { claudette_egui_local_status(&mut msg) };
    macos::availability(code, macos::take(msg))
}

impl SpeechEngine for OfflineEngine {
    fn availability(&self) -> Availability {
        if let Err(e) = model::paths() {
            return Availability::Unavailable(e);
        }
        let mut msg = std::ptr::null_mut();
        // SAFETY: Swift initializes a string returned to macos::take.
        let code = unsafe { claudette_egui_local_status(&mut msg) };
        macos::availability(code, macos::take(msg))
    }
    fn prepare(&self) -> Availability {
        let mut msg = std::ptr::null_mut();
        // SAFETY: same contract as status. This is the explicit click path.
        let code = unsafe { claudette_egui_local_prepare(&mut msg) };
        macos::availability(code, macos::take(msg))
    }
    fn start(&self, sink: Sink) -> Result<(), String> {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let access = model::ACCESS
            .try_lock()
            .map_err(|_| "The offline voice model is busy.")?;
        model::paths()?;
        // SAFETY: Swift serializes AVAudioEngine setup with its lifecycle lock.
        let error = unsafe { claudette_egui_local_start(on_level) };
        if !error.is_null() {
            return Err(macos::take(error));
        }
        *active = Some(Recording {
            sink,
            _access: access,
        });
        Ok(())
    }
    fn stop(&self) {
        let Some(recording) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        let mut audio = Audio::default();
        // SAFETY: the bridge only invokes receive during this call.
        let error =
            unsafe { claudette_egui_local_stop(std::ptr::from_mut(&mut audio).cast(), receive) };
        if !error.is_null() {
            (recording.sink)(EngineEvent::Error(macos::take(error)));
            return;
        }
        crate::backend::spawn_detached(async move {
            let result = tokio::time::timeout(Duration::from_secs(90), transcribe(audio)).await;
            let event = match result {
                Ok(Ok(text)) => EngineEvent::Final(text),
                Ok(Err(e)) => EngineEvent::Error(e),
                Err(_) => {
                    EngineEvent::Error("Offline transcription timed out after 90 seconds.".into())
                }
            };
            (recording.sink)(event);
            drop(recording);
        });
    }
}

async fn transcribe(audio: Audio) -> Result<String, String> {
    if audio.bytes.is_empty() {
        return Err("No recording was received.".into());
    }
    let (exe, dir) = model::paths()?;
    let mut cmd = claudette::process::command(exe);
    // The bundled binary needs neither shell startup code nor agent credentials.
    cmd.env_clear();
    for name in ["HOME", "TMPDIR", "LANG"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    let mut child = cmd
        .arg(dir)
        .arg(audio.rate.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Could not start local transcription. {e}"))?;
    let mut input = child.stdin.take().ok_or("Missing audio input pipe.")?;
    input
        .write_all(&audio.bytes)
        .await
        .map_err(|e| e.to_string())?;
    drop(input);
    drop(audio);
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    let result: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "The offline voice worker stopped unexpectedly.")?;
    if output.status.success()
        && let Some(text) = result["text"].as_str().filter(|t| !t.trim().is_empty())
    {
        return Ok(text.into());
    }
    Err(result["error"]
        .as_str()
        .unwrap_or("Could not transcribe this recording.")
        .into())
}
