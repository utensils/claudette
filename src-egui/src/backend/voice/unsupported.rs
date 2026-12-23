//! Linux's system provider (and macOS builds without the Swift bridge): no
//! recognizer to use, so every click says why without touching audio.

use super::engine::{Availability, Sink, SpeechEngine};

pub struct PlatformEngine;

impl PlatformEngine {
    pub const fn new() -> Self {
        Self
    }
}

pub const MESSAGE: &str = if cfg!(target_os = "macos") {
    "Voice input needs the Apple Speech bridge, which this build skipped (no Swift toolchain)."
} else {
    "Linux has no system speech recognizer. Use the offline Distil-Whisper provider in Settings → Plugins."
};

impl SpeechEngine for PlatformEngine {
    fn availability(&self) -> Availability {
        Availability::Unavailable(MESSAGE.to_string())
    }

    fn prepare(&self) -> Availability {
        Availability::Unavailable(MESSAGE.to_string())
    }

    fn start(&self, _sink: Sink) -> Result<(), String> {
        Err(MESSAGE.to_string())
    }

    fn stop(&self) {}
}
