//! Linux and Windows dictation: the bundled `claudette-voice` worker records
//! and transcribes, so the desktop links no audio or model library and
//! nothing runs before a mic click. The pipe protocol is in the worker's
//! `record.rs`. Also built in tests, which drive it with a shell script.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::ChildStdout;
use tokio::sync::oneshot;

use super::engine::{Availability, EngineEvent, Sink, SpeechEngine};
use super::model;

/// Opening a device can be slow; anything longer is a hang.
const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// Ceiling for transcription on a CPU.
pub(super) const TRANSCRIPTION_TIMEOUT: Duration = Duration::from_secs(300);
const STOPPED: &str = "The voice worker stopped unexpectedly.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The OS recognizer (Windows SAPI).
    #[cfg_attr(not(windows), allow(dead_code))]
    System,
    Distil,
}

struct Launch {
    exe: PathBuf,
    args: Vec<OsString>,
}

fn launch(kind: Kind) -> Result<Launch, String> {
    let mut args: Vec<OsString> = vec!["record".into()];
    let exe = match kind {
        Kind::System => {
            args.push("system".into());
            model::worker().ok_or("This build lacks the voice worker (claudette-voice).")?
        }
        Kind::Distil => {
            let (exe, dir) = model::paths()?;
            args.extend(["distil".into(), dir.into_os_string()]);
            exe
        }
    };
    Ok(Launch { exe, args })
}

/// `Ok` with the text, or the worker's own error.
fn reply(line: Option<String>) -> Result<serde_json::Value, String> {
    let value: serde_json::Value = line
        .and_then(|line| serde_json::from_str(&line).ok())
        .ok_or(STOPPED)?;
    match value["error"].as_str() {
        Some(error) => Err(error.into()),
        None => Ok(value),
    }
}

/// The worker's next line that is not an input level; levels go to `sink`.
/// Cancel safe.
async fn answer(lines: &mut Lines<BufReader<ChildStdout>>, sink: &Sink) -> Option<String> {
    loop {
        let line = lines.next_line().await.ok().flatten()?;
        let level = serde_json::from_str::<serde_json::Value>(&line)
            .ok()
            .and_then(|value| value["level"].as_f64());
        match level {
            Some(level) => sink(EngineEvent::Level(level as f32)),
            None => return Some(line),
        }
    }
}

/// Start the worker and wait for its microphone. Sending on the returned
/// channel ends the recording; dropping it discards the recording. `hold`
/// lives as long as the worker. Call from a runtime's blocking thread.
fn start_worker(
    launch: Launch,
    sink: Sink,
    hold: impl Send + 'static,
) -> Result<oneshot::Sender<()>, String> {
    let runtime = tokio::runtime::Handle::current();
    runtime.block_on(async {
        let mut command = claudette::process::command(launch.exe);
        let mut child = command
            .args(launch.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Could not start voice recording. {e}"))?;
        let mut input = child.stdin.take().ok_or(STOPPED)?;
        let mut lines = BufReader::new(child.stdout.take().ok_or(STOPPED)?).lines();
        let ready = tokio::time::timeout(READY_TIMEOUT, lines.next_line())
            .await
            .map_err(|_| "The microphone did not open in time.")?;
        reply(ready.ok().flatten())?;
        let (stop, mut stopped) = oneshot::channel();
        runtime.spawn(async move {
            let _hold = hold;
            // Only levels come while recording, unless the worker dies.
            let line = tokio::select! {
                line = answer(&mut lines, &sink) => Ok(line),
                stop = &mut stopped => {
                    if stop.is_err() {
                        return;
                    }
                    let _ = input.write_all(b"stop\n").await;
                    drop(input);
                    tokio::time::timeout(TRANSCRIPTION_TIMEOUT, answer(&mut lines, &sink)).await
                }
            };
            let result = match line {
                Ok(line) => reply(line),
                Err(_) => {
                    Err("Transcription timed out after 5 minutes. Try a shorter recording.".into())
                }
            };
            let failed = result.is_err();
            sink(match result {
                Ok(value) => match value["text"].as_str() {
                    Some(text) => EngineEvent::Final(text.into()),
                    None => EngineEvent::Error(STOPPED.into()),
                },
                Err(error) => EngineEvent::Error(error),
            });
            // Never await a wedged worker forever while holding `_hold`
            // (`model::ACCESS`): terminate immediately on error/timeout, or
            // after a short grace window on normal completion.
            if failed
                || tokio::time::timeout(Duration::from_secs(2), child.wait())
                    .await
                    .is_err()
            {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        });
        Ok(stop)
    })
}

pub(super) struct WorkerEngine {
    kind: Kind,
    stop: Mutex<Option<oneshot::Sender<()>>>,
}

impl WorkerEngine {
    pub(super) const fn new(kind: Kind) -> Self {
        Self {
            kind,
            stop: Mutex::new(None),
        }
    }

    fn session(&self) -> std::sync::MutexGuard<'_, Option<oneshot::Sender<()>>> {
        self.stop.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The offline provider's engine off macOS.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(super) static DISTIL: WorkerEngine = WorkerEngine::new(Kind::Distil);

impl SpeechEngine for WorkerEngine {
    /// Looks at files only: no device is listed or opened.
    fn availability(&self) -> Availability {
        match launch(self.kind) {
            Ok(_) => Availability::Ready,
            Err(e) => Availability::Unavailable(e),
        }
    }

    /// Neither OS has a permission prompt to raise here.
    fn prepare(&self) -> Availability {
        self.availability()
    }

    fn start(&self, sink: Sink) -> Result<(), String> {
        // The model must not be removed or replaced while it is in use.
        let access = match self.kind {
            Kind::Distil => Some(
                model::ACCESS
                    .try_lock()
                    .map_err(|_| "The offline voice model is busy.")?,
            ),
            Kind::System => None,
        };
        let stop = start_worker(launch(self.kind)?, sink, access)?;
        *self.session() = Some(stop);
        Ok(())
    }

    fn stop(&self) {
        if let Some(stop) = self.session().take() {
            let _ = stop.send(());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn script(body: &str) -> Launch {
        Launch {
            exe: "/bin/sh".into(),
            args: vec!["-c".into(), body.into()],
        }
    }

    fn sink() -> (Sink, mpsc::Receiver<EngineEvent>) {
        let (tx, rx) = mpsc::channel();
        (Box::new(move |e| drop(tx.send(e))), rx)
    }

    async fn start(
        body: &str,
    ) -> (
        Result<oneshot::Sender<()>, String>,
        mpsc::Receiver<EngineEvent>,
    ) {
        let (sink, events) = sink();
        let launch = script(body);
        let stop = tokio::task::spawn_blocking(move || start_worker(launch, sink, ()))
            .await
            .unwrap();
        (stop, events)
    }

    fn next(events: &mpsc::Receiver<EngineEvent>) -> Option<EngineEvent> {
        events.recv_timeout(Duration::from_secs(20)).ok()
    }

    const READY: &str = r#"echo '{"ready":true}'; "#;

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_delivers_the_transcript_or_the_workers_error() {
        for (answer, expected) in [
            (r#"{"text":"hello"}"#, EngineEvent::Final("hello".into())),
            (
                r#"{"error":"no speech"}"#,
                EngineEvent::Error("no speech".into()),
            ),
            ("garbage", EngineEvent::Error(STOPPED.into())),
        ] {
            let body = format!(r#"{READY} read line; [ "$line" = stop ] && echo '{answer}'"#);
            let (stop, events) = start(&body).await;
            stop.unwrap().send(()).unwrap();
            assert_eq!(next(&events), Some(expected));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn levels_stream_while_recording_and_never_end_it() {
        let body = format!(
            r#"{READY} echo '{{"level":0.25}}'; read line; echo '{{"level":0.5}}'; echo '{{"text":"hi"}}'"#
        );
        let (stop, events) = start(&body).await;
        assert_eq!(next(&events), Some(EngineEvent::Level(0.25)));
        stop.unwrap().send(()).unwrap();
        assert_eq!(next(&events), Some(EngineEvent::Level(0.5)));
        assert_eq!(next(&events), Some(EngineEvent::Final("hi".into())));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_worker_without_a_microphone_fails_the_start() {
        let (stop, events) = start(r#"echo '{"error":"No microphone"}'"#).await;
        assert_eq!(stop.unwrap_err(), "No microphone");
        assert_eq!(next(&events), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dying_worker_reports_and_a_discarded_one_is_silent() {
        let (_stop, events) = start(READY).await;
        assert_eq!(next(&events), Some(EngineEvent::Error(STOPPED.into())));
        let (stop, events) = start(&format!("{READY} read line")).await;
        drop(stop);
        // The sink is dropped unused.
        assert_eq!(next(&events), None);
    }
}
