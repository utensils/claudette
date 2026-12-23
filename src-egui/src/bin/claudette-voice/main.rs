//! Local transcription worker, no network client. On macOS the desktop
//! supplies mono, little-endian 32-bit float PCM on stdin; on Linux and
//! Windows the worker records the microphone itself (`record.rs`).
#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(not(target_os = "macos"))]
mod capture;
mod decoder;
#[cfg(any(test, not(target_os = "macos")))]
mod record;
#[cfg(windows)]
mod sapi;

use decoder::TARGET_SAMPLE_RATE;
use std::io::Read;
use std::path::PathBuf;
const MAX_BYTES: u64 = 96 * 1024 * 1024;

fn read_audio(reader: impl Read, rate: u32) -> Result<Vec<f32>, String> {
    if !(8_000..=192_000).contains(&rate) {
        return Err("Unsupported microphone sample rate".into());
    }
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES || !bytes.len().is_multiple_of(4) {
        return Err("Invalid or oversized voice recording".into());
    }
    let mut samples = Vec::with_capacity(bytes.len() / 4);
    let mut peak = 0_f32;
    for &chunk in bytes.as_chunks::<4>().0 {
        let sample = f32::from_le_bytes(chunk);
        if !sample.is_finite() {
            return Err("Invalid audio sample".into());
        }
        peak = peak.max(sample.abs());
        samples.push(sample.clamp(-1., 1.));
    }
    drop(bytes);
    check_signal(peak)?;
    Ok(resample(samples, rate))
}

/// Recorded samples, as the recognizers take them.
#[cfg(any(test, not(target_os = "macos")))]
fn prepare(samples: Vec<f32>, rate: u32) -> Result<Vec<f32>, String> {
    if !(8_000..=192_000).contains(&rate) {
        return Err("Unsupported microphone sample rate".into());
    }
    check_signal(samples.iter().fold(0_f32, |peak, s| peak.max(s.abs())))?;
    Ok(resample(samples, rate))
}

fn check_signal(peak: f32) -> Result<(), String> {
    if peak < 0.001 {
        return Err("No sound detected. Check your microphone input.".into());
    }
    Ok(())
}

fn resample(samples: Vec<f32>, rate: u32) -> Vec<f32> {
    if rate == TARGET_SAMPLE_RATE {
        return samples;
    }
    let output_len =
        (samples.len() as u64 * u64::from(TARGET_SAMPLE_RATE) / u64::from(rate)).max(1);
    let ratio = rate as f64 / TARGET_SAMPLE_RATE as f64;
    (0..output_len)
        .map(|i| {
            let src = i as f64 * ratio;
            let a = src.floor() as usize;
            let b = (a + 1).min(samples.len() - 1);
            samples[a] + (samples[b] - samples[a]) * (src - a as f64) as f32
        })
        .collect()
}

#[cfg(windows)]
fn system_transcribe(samples: &[f32]) -> Result<String, String> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix("claudette-speech-")
        .suffix(".wav")
        .tempfile()
        .map_err(|e| e.to_string())?;
    file.write_all(&record::wav(samples, TARGET_SAMPLE_RATE))
        .map_err(|e| e.to_string())?;
    // Closed for SAPI to open it; deleted when the path drops.
    let path = file.into_temp_path();
    sapi::transcribe_wav_path(&path)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn system_transcribe(_: &[f32]) -> Result<String, String> {
    Err("This desktop has no system speech recognizer.".into())
}

/// `record distil <model dir>` or `record system`.
#[cfg(not(target_os = "macos"))]
fn record(mut args: std::env::ArgsOs) -> Option<bool> {
    let root = match args.next()?.to_str()? {
        "system" => None,
        "distil" => Some(PathBuf::from(args.next()?)),
        _ => return None,
    };
    if args.next().is_some() || root.as_ref().is_some_and(|r| !r.is_absolute()) {
        return None;
    }
    Some(record::session(
        capture::open,
        std::io::BufReader::new(std::io::stdin()),
        std::io::stdout().lock(),
        |samples| match &root {
            Some(root) => decoder::transcribe(root, &samples),
            None => system_transcribe(&samples),
        },
    ))
}

fn run() -> Result<String, String> {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("Missing model directory")?);
    let rate = args
        .next()
        .and_then(|v| v.to_str()?.parse().ok())
        .ok_or("Missing sample rate")?;
    if args.next().is_some() || !root.is_absolute() {
        return Err("Invalid voice request".into());
    }
    let samples = read_audio(std::io::stdin().lock(), rate)?;
    let text = decoder::transcribe(&root, &samples)?;
    if text.trim().is_empty() {
        return Err("No speech was recognized.".into());
    }
    Ok(text)
}
fn main() -> std::process::ExitCode {
    #[cfg(not(target_os = "macos"))]
    if std::env::args_os().nth(1).is_some_and(|a| a == "record") {
        let mut args = std::env::args_os();
        args.nth(1);
        return match record(args) {
            Some(true) => std::process::ExitCode::SUCCESS,
            _ => std::process::ExitCode::FAILURE,
        };
    }
    match run() {
        Ok(text) => {
            println!("{}", serde_json::json!({"text":text}));
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", serde_json::json!({"error":error}));
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_pcm_and_refuses_silence_or_invalid_buffers() {
        let input = [0., 0.5, -1., -0.5, 1., 0.5]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(read_audio(input.as_slice(), 32_000).unwrap(), [0., -1., 1.]);
        assert!(read_audio(input.as_slice(), 0).is_err());
        assert!(read_audio(&[0u8; 20][..], 48_000).is_err());
        assert!(read_audio(&input[..5], 16_000).is_err());
        assert!(read_audio(&f32::NAN.to_le_bytes()[..], 16_000).is_err());
    }
}
