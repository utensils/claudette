//! `bench_wheel`: replay a macOS trackpad gesture (finger scroll, lift, OS
//! momentum coast) into the transcript as raw `MouseWheelUnit::Point`
//! events, one step per frame, and measure how far the content trails the
//! fingers.
//!
//! The events go in through `App::raw_input_hook`, ahead of the trackpad
//! normalisation in `scroll_input`, so they take the same path as AppKit's:
//! egui's wheel state, then the transcript's `ScrollArea`. After each frame
//! the bench compares the transcript offset against the motion injected so
//! far. A 1:1 scroll has zero error on every frame. `stock: true` bypasses
//! `scroll_input` for the bench, to measure egui's own handling.

use std::time::Instant;

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, TouchPhase, vec2};
use serde_json::{Value, json};

/// The scripted gesture: one `Vec` of events per frame.
pub fn gesture(finger_px: f32, finger_frames: usize, coast_px: f32) -> Vec<Vec<Event>> {
    let ev = |phase, source, dy: f32| Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, dy),
        phase,
        source,
        modifiers: Modifiers::NONE,
    };
    let pad = |phase, dy| ev(phase, MouseWheelSource::Trackpad, dy);
    let coast = |phase, dy| ev(phase, MouseWheelSource::Momentum, dy);
    let mut frames = Vec::new();
    // AppKit's `Began` carries the first step of motion.
    frames.push(vec![pad(TouchPhase::Start, finger_px * 0.5)]);
    for i in 0..finger_frames {
        if i + 1 == finger_frames {
            // The last step and the lift land in one frame.
            frames.push(vec![
                pad(TouchPhase::Move, finger_px),
                pad(TouchPhase::End, 0.0),
            ]);
        } else {
            frames.push(vec![pad(TouchPhase::Move, finger_px)]);
        }
    }
    // The momentum `Began` carries the largest coast step.
    frames.push(vec![coast(TouchPhase::Start, coast_px)]);
    let mut v = coast_px * 0.95;
    while v >= 0.5 {
        frames.push(vec![coast(TouchPhase::Move, v)]);
        v *= 0.95;
    }
    frames.push(vec![coast(TouchPhase::End, 0.0)]);
    frames
}

/// What the driver should do after a frame.
pub enum Step {
    Continue,
    /// Park the transcript at this offset first (mid-content, away from the
    /// stick-to-bottom end and the top edge).
    PlaceAt(f32),
    Done(Value),
}

pub struct WheelBench {
    pub session: String,
    pub stock: bool,
    script: Vec<Vec<Event>>,
    injected: usize,
    placed: bool,
    pointer: Option<Pos2>,
    start_offset: Option<f32>,
    want: f32,
    /// Per injected frame: (motion asked for so far, offset moved so far).
    samples: Vec<(f32, f32)>,
    intervals: Vec<f64>,
    last: Option<Instant>,
    /// Frames to keep sampling after the script ends (catches trailing
    /// smoothed motion).
    tail: usize,
}

impl WheelBench {
    pub fn new(session: String, stock: bool, script: Vec<Vec<Event>>) -> Self {
        Self {
            session,
            stock,
            script,
            injected: 0,
            placed: false,
            pointer: None,
            start_offset: None,
            want: 0.0,
            samples: Vec::new(),
            intervals: Vec::new(),
            last: None,
            tail: 30,
        }
    }

    /// Before the frame: this frame's step, once the transcript is placed.
    pub fn inject(&mut self, raw: &mut egui::RawInput) {
        let Some(pos) = self.pointer else { return };
        let events = self.script.get(self.injected).cloned().unwrap_or_default();
        for e in &events {
            if let Event::MouseWheel { delta, .. } = e {
                // A positive delta moves the content down: the offset shrinks.
                self.want -= delta.y;
            }
        }
        raw.events.push(Event::PointerMoved(pos));
        raw.events.extend(events);
        self.injected += 1;
    }

    /// After the frame, given the transcript's offset, maximum offset and
    /// viewport (`None` until it has painted).
    pub fn after_frame(&mut self, offset: f32, max: f32, viewport: Option<egui::Rect>) -> Step {
        let Some(start) = self.start_offset else {
            let Some(r) = viewport else {
                return Step::Continue;
            };
            if !self.placed {
                self.placed = true;
                return Step::PlaceAt(max * 0.5);
            }
            self.pointer = Some(r.center());
            self.start_offset = Some(offset);
            return Step::Continue;
        };
        let now = Instant::now();
        if let Some(last) = self.last {
            self.intervals.push((now - last).as_secs_f64() * 1000.0);
        }
        self.last = Some(now);
        if self.injected == 0 {
            return Step::Continue;
        }
        self.samples.push((self.want, offset - start));
        if self.injected < self.script.len() + self.tail {
            return Step::Continue;
        }
        Step::Done(self.report())
    }

    fn report(&self) -> Value {
        let gesture = &self.samples[..self.script.len().min(self.samples.len())];
        let errors: Vec<f32> = gesture.iter().map(|(w, g)| (g - w).abs()).collect();
        let behind = errors.iter().filter(|&&e| e > 0.5).count();
        let max_err = errors.iter().copied().fold(0.0, f32::max);
        let mean_err = if errors.is_empty() {
            0.0
        } else {
            errors.iter().sum::<f32>() / errors.len() as f32
        };
        let (want, got_end) = gesture.last().copied().unwrap_or_default();
        let settled = self.samples.last().map_or(0.0, |s| s.1);
        // Frames until the content first reaches half the finger motion of
        // the gesture's first 10 frames, against the fingers' own count.
        let r2 = |v: f32| (v * 100.0).round() / 100.0;
        json!({
            "stock": self.stock,
            "frames": gesture.len(),
            "asked_px": r2(-want),
            "moved_px_at_end_of_gesture": r2(-got_end),
            "moved_px_settled": r2(-settled),
            "lost_px": r2((settled - want).abs()),
            "frames_behind": behind,
            "max_trail_px": r2(max_err),
            "mean_trail_px": r2(mean_err),
            "intervals": crate::debug_server::bench_stats(&self.intervals, None),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gesture_has_start_lift_coast_and_end() {
        let g = gesture(14.0, 5, 30.0);
        let phases: Vec<TouchPhase> = g
            .iter()
            .flatten()
            .filter_map(|e| match e {
                Event::MouseWheel { phase, .. } => Some(*phase),
                _ => None,
            })
            .collect();
        assert_eq!(phases.first(), Some(&TouchPhase::Start));
        assert_eq!(phases.last(), Some(&TouchPhase::End));
        assert_eq!(
            phases.iter().filter(|p| **p == TouchPhase::Start).count(),
            2
        );
        assert_eq!(phases.iter().filter(|p| **p == TouchPhase::End).count(), 2);
    }

    #[test]
    fn report_counts_trailing_frames() {
        let mut b = WheelBench::new("cs".into(), false, gesture(10.0, 2, 4.0));
        b.tail = 0;
        let vp = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)));
        assert!(matches!(
            b.after_frame(0.0, 2000.0, vp),
            Step::PlaceAt(1000.0)
        ));
        assert!(matches!(b.after_frame(1000.0, 2000.0, vp), Step::Continue));
        let mut offset = 1000.0;
        let mut out = None;
        while out.is_none() {
            let mut raw = egui::RawInput::default();
            b.inject(&mut raw);
            // Apply only half of each step: always behind.
            for e in &raw.events {
                if let Event::MouseWheel { delta, .. } = e {
                    offset -= delta.y * 0.5;
                }
            }
            if let Step::Done(v) = b.after_frame(offset, 2000.0, vp) {
                out = Some(v);
            }
        }
        let v = out.unwrap();
        assert_eq!(v["frames"], b.script.len());
        assert_eq!(v["frames_behind"], b.script.len());
        assert!(v["lost_px"].as_f64().unwrap() > 1.0);
    }
}
