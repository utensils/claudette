//! Recording mode, for desktops whose GUI does not capture audio itself
//! (Linux and Windows). One request per process, over pipes:
//! the worker opens the microphone, prints `{"ready":true}`, then an input
//! level (`{"level":0.12}`, linear RMS) about 30 times a second until it reads
//! `stop`, then prints `{"text":..}` or `{"error":..}`. A closed pipe without
//! `stop` (the app quit) discards the audio.

use std::io::{BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

const LEVEL_INTERVAL: Duration = Duration::from_millis(33);

/// An open microphone.
pub trait Recording {
    /// The input level since the last call; `None` when nothing arrived.
    fn level(&mut self) -> Option<f32>;
    /// Close the device and hand over mono samples and their rate.
    fn finish(self: Box<Self>) -> Result<(Vec<f32>, u32), String>;
}

/// Linear RMS, at most 1.
pub fn rms(samples: &[f32]) -> Option<f32> {
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (!samples.is_empty()).then(|| (sum / samples.len() as f32).sqrt().min(1.))
}

fn reply(out: &mut impl Write, value: serde_json::Value) {
    let _ = writeln!(out, "{value}").and_then(|()| out.flush());
}

/// Returns false when something failed (the exit code).
pub fn session(
    open: impl FnOnce() -> Result<Box<dyn Recording>, String>,
    mut input: impl BufRead + Send,
    mut out: impl Write,
    transcribe: impl FnOnce(Vec<f32>) -> Result<String, String>,
) -> bool {
    let mut recording = match open() {
        Ok(recording) => recording,
        Err(error) => {
            reply(&mut out, serde_json::json!({ "error": error }));
            return false;
        }
    };
    reply(&mut out, serde_json::json!({ "ready": true }));
    // The read blocks, so it gets a thread; the device stays on this one.
    let stop = std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        scope.spawn(move || {
            let mut line = String::new();
            let stop = input.read_line(&mut line).is_ok() && line.trim() == "stop";
            let _ = tx.send(stop);
        });
        loop {
            match rx.recv_timeout(LEVEL_INTERVAL) {
                Ok(stop) => return stop,
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(level) = recording.level() {
                        reply(&mut out, serde_json::json!({ "level": level }));
                    }
                }
            }
        }
    });
    if !stop {
        return true;
    }
    let result = recording
        .finish()
        .and_then(|(samples, rate)| crate::prepare(samples, rate))
        .and_then(transcribe)
        .and_then(|text| match text.trim() {
            "" => Err("No speech was recognized. Try again closer to the microphone.".into()),
            text => Ok(text.to_owned()),
        });
    match result {
        Ok(text) => {
            reply(&mut out, serde_json::json!({ "text": text }));
            true
        }
        Err(error) => {
            reply(&mut out, serde_json::json!({ "error": error }));
            false
        }
    }
}

/// A 16-bit mono WAV file, the input the Windows recognizer reads.
#[cfg(any(windows, test))]
pub fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    // PCM, one channel.
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        let pcm = (sample.clamp(-1., 1.) * f32::from(i16::MAX)).round() as i16;
        bytes.extend_from_slice(&pcm.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Vec<f32>);
    impl Recording for Fake {
        fn level(&mut self) -> Option<f32> {
            None
        }
        fn finish(self: Box<Self>) -> Result<(Vec<f32>, u32), String> {
            Ok((self.0, 32_000))
        }
    }

    fn run(input: &str, samples: Vec<f32>) -> (bool, String) {
        let mut out = Vec::new();
        let ok = session(
            || Ok(Box::new(Fake(samples))),
            input.as_bytes(),
            &mut out,
            |samples| Ok(format!(" {} samples ", samples.len())),
        );
        (ok, String::from_utf8(out).unwrap())
    }

    #[test]
    fn stop_transcribes_and_a_closed_pipe_discards_the_audio() {
        let (ok, out) = run("stop\n", vec![0.5; 8]);
        assert!(ok);
        assert_eq!(out, "{\"ready\":true}\n{\"text\":\"4 samples\"}\n");
        assert_eq!(run("", vec![0.5; 8]), (true, "{\"ready\":true}\n".into()));
        let (ok, out) = run("stop\n", vec![0.; 8]);
        assert!(!ok && out.contains("No sound detected"), "{out}");
    }

    /// Sends `stop` only once two levels were taken.
    struct Metered(mpsc::Sender<()>);
    impl Recording for Metered {
        fn level(&mut self) -> Option<f32> {
            let _ = self.0.send(());
            Some(0.25)
        }
        fn finish(self: Box<Self>) -> Result<(Vec<f32>, u32), String> {
            Ok((vec![0.5; 4], 16_000))
        }
    }
    struct AfterTwo(mpsc::Receiver<()>);
    impl std::io::Read for AfterTwo {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.recv().unwrap();
            self.0.recv().unwrap();
            buf[..5].copy_from_slice(b"stop\n");
            Ok(5)
        }
    }

    #[test]
    fn levels_are_printed_between_ready_and_the_transcript() {
        let (tx, rx) = mpsc::channel();
        let mut out = Vec::new();
        assert!(session(
            || Ok(Box::new(Metered(tx))),
            std::io::BufReader::new(AfterTwo(rx)),
            &mut out,
            |_| Ok("hi".into()),
        ));
        let out = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], r#"{"ready":true}"#);
        let levels = &lines[1..lines.len() - 1];
        assert!(levels.len() >= 2 && levels.iter().all(|l| *l == r#"{"level":0.25}"#));
        assert_eq!(*lines.last().unwrap(), r#"{"text":"hi"}"#);
    }

    #[test]
    fn rms_is_linear_and_capped() {
        assert_eq!(rms(&[]), None);
        assert_eq!(rms(&[0.5, -0.5]), Some(0.5));
        assert_eq!(rms(&[3., 3.]), Some(1.));
    }

    #[test]
    fn an_unopened_microphone_never_reports_ready() {
        let mut out = Vec::new();
        let ok = session(
            || Err("No default microphone input device is available".into()),
            "stop\n".as_bytes(),
            &mut out,
            |_| unreachable!(),
        );
        assert!(!ok);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"error\":\"No default microphone input device is available\"}\n"
        );
    }

    #[test]
    fn writes_a_riff_header_around_pcm() {
        let bytes = wav(&[0., 1., -2.], 16_000);
        assert_eq!(bytes.len(), 50);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            16_000
        );
        assert_eq!(&bytes[44..], [0, 0, 255, 127, 1, 128]);
    }
}
