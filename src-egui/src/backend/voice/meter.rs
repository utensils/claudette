//! The input level while recording: the smoothing, noise gate and bar heights
//! of the composer's meter. Drawn by `views/chat/composer/voice_meter.rs`.

use std::time::Instant;

/// Windows of about 33 ms dropped at the start, before the buffers fill.
const SETTLE: u8 = 3;
/// Ambient hiss at or below this RMS draws nothing.
const NOISE_FLOOR: f32 = 0.002;
/// Typical speech is 0.05 to 0.15 RMS, so this leaves headroom for peaks.
const SATURATION: f32 = 0.4;
const BAR_MIN: f32 = 4.;
const BAR_RANGE: f32 = 10.;

#[derive(Debug)]
pub struct Meter {
    pub started: Instant,
    level: f32,
    skipped: u8,
}

impl Meter {
    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            level: 0.,
            skipped: 0,
        }
    }

    /// One window's linear RMS.
    pub(super) fn push(&mut self, rms: f32) {
        if self.skipped < SETTLE {
            self.skipped += 1;
        } else if rms.is_finite() {
            self.level = 0.6 * self.level + 0.4 * rms.clamp(0., 1.);
        }
    }

    /// Heights of the middle and the two outer bars. The square root expands
    /// quiet speech.
    pub fn bars(&self) -> (f32, f32) {
        let k = if self.level <= NOISE_FLOOR {
            0.
        } else {
            (self.level / SATURATION).sqrt().min(1.)
        };
        (BAR_MIN + k * BAR_RANGE, BAR_MIN + k * BAR_RANGE * 0.85)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled() -> Meter {
        let mut m = Meter::new();
        for _ in 0..SETTLE {
            m.push(1.);
        }
        m
    }

    fn at(rms: f32) -> (f32, f32) {
        let mut m = settled();
        for _ in 0..60 {
            m.push(rms);
        }
        m.bars()
    }

    #[test]
    fn hiss_is_gated_speech_is_expanded_and_peaks_saturate() {
        assert_eq!(settled().bars(), (4., 4.), "the first windows are dropped");
        assert_eq!(at(0.002), (4., 4.));
        assert_eq!(at(0.4), (14., 12.5));
        assert_eq!(at(1.), (14., 12.5));
        // A quarter of the saturation level reaches half the range.
        let (center, outer) = at(0.1);
        assert!((center - 9.).abs() < 0.01 && (outer - 8.25).abs() < 0.01);
    }

    #[test]
    fn levels_are_smoothed_and_bad_ones_ignored() {
        let mut m = settled();
        m.push(0.5);
        assert!((m.level - 0.2).abs() < 1e-6);
        m.push(0.5);
        assert!((m.level - 0.32).abs() < 1e-6);
        m.push(f32::NAN);
        assert!((m.level - 0.32).abs() < 1e-6);
    }
}
