//! Microphone capture with cpal (ALSA on Linux, WASAPI on Windows). Nothing here runs until a recording is requested.

use std::sync::{Arc, Mutex, PoisonError};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SizedSample};

use crate::record::Recording;

/// The same ceiling as the PCM accepted on stdin; later audio is dropped.
const MAX_SAMPLES: usize = (crate::MAX_BYTES / 4) as usize;

#[derive(Default)]
struct Buffer {
    samples: Vec<f32>,
    error: Option<String>,
}

struct Microphone {
    stream: cpal::Stream,
    buffer: Arc<Mutex<Buffer>>,
    rate: u32,
    /// Samples already counted in a level.
    metered: usize,
}

impl Recording for Microphone {
    fn level(&mut self) -> Option<f32> {
        let buffer = self.buffer.lock().unwrap_or_else(PoisonError::into_inner);
        let level = crate::record::rms(&buffer.samples[self.metered..]);
        self.metered = buffer.samples.len();
        level
    }

    fn finish(self: Box<Self>) -> Result<(Vec<f32>, u32), String> {
        drop(self.stream);
        let mut buffer = self.buffer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(error) = buffer.error.take() {
            return Err(failed("Microphone input failed", error));
        }
        if buffer.samples.is_empty() {
            return Err("No audio was captured".into());
        }
        Ok((std::mem::take(&mut buffer.samples), self.rate))
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> String {
    let fix = if cfg!(windows) {
        "Allow microphone access in Windows Settings → Privacy & security → Microphone, including desktop apps."
    } else {
        "Check that a microphone is connected and selected in your sound settings."
    };
    format!("{what}: {error}. {fix}")
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    buffer: &Arc<Mutex<Buffer>>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f64: FromSample<T>,
{
    let (samples, errors) = (buffer.clone(), buffer.clone());
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            let mut buffer = samples.lock().unwrap_or_else(PoisonError::into_inner);
            let room = MAX_SAMPLES.saturating_sub(buffer.samples.len());
            buffer
                .samples
                .extend(data.chunks(channels).take(room).map(|frame| {
                    let sum: f64 = frame
                        .iter()
                        .map(|&s| f64::from_sample(s).clamp(-1., 1.))
                        .sum();
                    (sum / frame.len() as f64) as f32
                }));
        },
        move |error| {
            errors.lock().unwrap_or_else(PoisonError::into_inner).error = Some(error.to_string());
        },
        None,
    )
}

pub fn open() -> Result<Box<dyn Recording>, String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| failed("No default microphone", "no input device is available"))?;
    let supported = device
        .default_input_config()
        .map_err(|e| failed("Failed to read the microphone's format", e))?;
    let rate = supported.sample_rate();
    let channels = usize::from(supported.channels().max(1));
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let buffer = Arc::default();
    macro_rules! build {
        ($ty:ty) => {
            build::<$ty>(&device, &config, channels, &buffer)
        };
    }
    use cpal::SampleFormat as F;
    let stream = match format {
        F::I8 => build!(i8),
        F::I16 => build!(i16),
        F::I24 => build!(cpal::I24),
        F::I32 => build!(i32),
        F::I64 => build!(i64),
        F::U8 => build!(u8),
        F::U16 => build!(u16),
        F::U24 => build!(cpal::U24),
        F::U32 => build!(u32),
        F::U64 => build!(u64),
        F::F32 => build!(f32),
        F::F64 => build!(f64),
        other => return Err(format!("Unsupported microphone sample format: {other:?}")),
    }
    .map_err(|e| failed("Failed to open the microphone", e))?;
    stream
        .play()
        .map_err(|e| failed("Failed to start the microphone", e))?;
    Ok(Box::new(Microphone {
        stream,
        buffer,
        rate,
        metered: 0,
    }))
}
