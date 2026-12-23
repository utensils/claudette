//! Trackpad scroll input: make precise (`MouseWheelUnit::Point`) trackpad
//! and momentum deltas land 1:1 in the frame they arrive, in every
//! `ScrollArea`.
//!
//! macOS already produces smooth, per-frame trackpad motion, including the
//! kinetic "momentum" coast after the fingers lift. egui 0.38's wheel state
//! (`egui/src/input_state/wheel_state.rs`) loses or delays some of that
//! motion in three ways:
//!
//! - **It drops the delta of a `Start` event.** `TouchPhase::Start` only
//!   enters the touch state and never adds its delta. AppKit can put real
//!   motion on both the finger `Began` event and the momentum `Began` event
//!   (winit maps either to `Started`). The first step of a gesture is lost,
//!   and the coast hitches as the fingers lift.
//! - **An `End` wipes the frame's motion.** `End` and `Cancel` zero the
//!   accumulated delta, including `Move`s that arrived earlier in the same
//!   frame. The End's own delta is dropped too. When the last finger step
//!   and the lift share a frame, that step never reaches the `ScrollArea`.
//! - **It smooths a large delta outside a touch.** egui treats a `Move` of
//!   8 pt or more as a discrete wheel click when it arrives outside a
//!   `Start` … `End` pair, and feeds it through an exponential filter (90% in
//!   100 ms). That is about 17% per frame at 120 Hz, so a fast flick trails by
//!   several frames. This happens when a gesture's `Start` was missed, or when
//!   egui's 150 ms momentum timeout ended the touch first.
//!
//! [`TrackpadScroll::normalize`] rewrites each frame's raw events before
//! egui sees them:
//!
//! - A `Start` with a delta becomes a zero-delta `Start` followed by a `Move`.
//! - An `End` or `Cancel` becomes a `Move` carrying its delta, and the phase
//!   event itself moves to the start of the next frame, after this frame's
//!   `ScrollArea`s have consumed the motion. A `Start` in the same frame
//!   supersedes it.
//! - A trackpad or momentum `Move` with no live touch gets a `Start` first, so
//!   egui applies it immediately.
//!
//! Only `Point` events are touched. egui-winit names their source on macOS
//! (`Trackpad` or `Momentum`) and reports `Unknown` elsewhere, where winit
//! sends pixels for touchpads and lines for wheels. Discrete mouse wheels
//! (`Line` / `Page`, or `MouseWheelSource::Wheel`) keep egui's smooth wheel
//! stepping.

use egui::{Event, MouseWheelSource, MouseWheelUnit, RawInput, TouchPhase, Vec2};

/// Gap after which a touch is assumed over even without an `End`. This is
/// below egui's 150 ms `SCROLL_ACTION_TIMEOUT` for momentum, so egui never
/// sees a `Move` after it has already left the touch state.
const TOUCH_GAP_S: f64 = 0.1;

/// Tracks whether egui is inside a trackpad touch, across frames.
#[derive(Debug, Default)]
pub struct TrackpadScroll {
    in_touch: bool,
    last_event: Option<f64>,
    /// An `End` / `Cancel` held back to the start of the next frame.
    deferred_end: Option<Event>,
}

impl TrackpadScroll {
    /// Rewrite this frame's trackpad wheel events (see the module docs).
    ///
    /// Returns `true` when a phase event is held for the next frame. The
    /// caller must then request a repaint, so the touch ends even if nothing
    /// else wakes the app.
    pub fn normalize(&mut self, raw: &mut RawInput) -> bool {
        let held = self.deferred_end.take();
        if held.is_none() && !raw.events.iter().any(is_precise_trackpad) {
            return false;
        }
        let now = raw.time;
        let events = std::mem::take(&mut raw.events);
        raw.events.reserve(events.len() + 3);
        raw.events.extend(held);
        for event in events {
            let Event::MouseWheel {
                unit,
                delta,
                phase,
                source,
                modifiers,
            } = event
            else {
                raw.events.push(event);
                continue;
            };
            if !is_precise(unit, source) {
                raw.events.push(event);
                continue;
            }
            let wheel = |phase, delta| Event::MouseWheel {
                unit,
                delta,
                phase,
                source,
                modifiers,
            };
            let stale = match (now, self.last_event) {
                (Some(now), Some(last)) => now - last > TOUCH_GAP_S,
                _ => false,
            };
            let explicit_start = phase == TouchPhase::Start;
            let needs_start = explicit_start || (delta != Vec2::ZERO && (!self.in_touch || stale));
            if needs_start {
                raw.events.push(wheel(TouchPhase::Start, Vec2::ZERO));
                self.deferred_end = None;
                self.in_touch = true;
            }
            if delta != Vec2::ZERO || phase == TouchPhase::Move {
                raw.events.push(wheel(TouchPhase::Move, delta));
            }
            if matches!(phase, TouchPhase::End | TouchPhase::Cancel) {
                self.deferred_end = Some(wheel(phase, Vec2::ZERO));
                self.in_touch = false;
            }
            if now.is_some() {
                self.last_event = now;
            }
        }
        self.deferred_end.is_some()
    }
}

fn is_precise(unit: MouseWheelUnit, source: MouseWheelSource) -> bool {
    unit == MouseWheelUnit::Point && source != MouseWheelSource::Wheel
}

fn is_precise_trackpad(event: &Event) -> bool {
    matches!(event, Event::MouseWheel { unit, source, .. } if is_precise(*unit, *source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, Pos2, Rect, ScrollArea, pos2, vec2};

    const ROWS: usize = 400;
    const ROW_H: f32 = 20.0;

    fn wheel(phase: TouchPhase, source: MouseWheelSource, unit: MouseWheelUnit, dy: f32) -> Event {
        Event::MouseWheel {
            unit,
            delta: vec2(0.0, dy),
            phase,
            source,
            modifiers: Modifiers::NONE,
        }
    }

    fn pad(phase: TouchPhase, dy: f32) -> Event {
        wheel(phase, MouseWheelSource::Trackpad, MouseWheelUnit::Point, dy)
    }

    fn coast(phase: TouchPhase, dy: f32) -> Event {
        wheel(phase, MouseWheelSource::Momentum, MouseWheelUnit::Point, dy)
    }

    /// A tall vertical `ScrollArea` under the pointer, fed one 120 Hz frame
    /// of raw events per call.
    struct Harness {
        ctx: egui::Context,
        normalize: Option<TrackpadScroll>,
        time: f64,
        frames: u32,
    }

    impl Harness {
        fn new(normalize: bool) -> Self {
            Self {
                ctx: egui::Context::default(),
                normalize: normalize.then(TrackpadScroll::default),
                time: 0.0,
                frames: 0,
            }
        }

        /// Run one frame with `events` and return the scroll offset after it.
        fn frame(&mut self, mut events: Vec<Event>) -> f32 {
            let seed = self.frames == 0;
            if seed {
                events.insert(0, Event::PointerMoved(Pos2::new(200.0, 200.0)));
            }
            self.frames += 1;
            self.time += 1.0 / 120.0;
            let mut raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
                time: Some(self.time),
                predicted_dt: 1.0 / 120.0,
                events,
                ..Default::default()
            };
            if let Some(n) = &mut self.normalize {
                n.normalize(&mut raw);
            }
            let mut offset = 0.0;
            let mut output = self.ctx.run_ui(raw, |ui| {
                let mut area = ScrollArea::vertical()
                    .id_salt("probe")
                    .auto_shrink([false, false]);
                if seed {
                    // Start mid-content so neither edge rubber-bands.
                    area = area.vertical_scroll_offset(2000.0);
                }
                let out = area.show(ui, |ui| {
                    for _ in 0..ROWS {
                        ui.allocate_exact_size(vec2(100.0, ROW_H), egui::Sense::hover());
                    }
                });
                offset = out.state.unclamped_offset().y;
            });
            output.textures_delta.clear();
            offset
        }
    }

    /// Runs one frame per entry and returns how far the offset moved after
    /// each, relative to the settled start.
    fn run(normalize: bool, frames: &[Vec<Event>]) -> Vec<f32> {
        let mut h = Harness::new(normalize);
        h.frame(Vec::new());
        let start = h.frame(Vec::new());
        frames
            .iter()
            .map(|events| h.frame(events.clone()) - start)
            .collect()
    }

    /// Cumulative content motion the events ask for after each frame
    /// (a positive wheel delta moves the content down, the offset up).
    fn expected(frames: &[Vec<Event>]) -> Vec<f32> {
        let mut sum = 0.0;
        frames
            .iter()
            .map(|events| {
                for e in events {
                    if let Event::MouseWheel { delta, .. } = e {
                        sum -= delta.y;
                    }
                }
                sum
            })
            .collect()
    }

    /// A finger scroll whose `Start` carries motion, the lift, then an OS
    /// momentum coast whose `Start` carries the biggest step.
    fn flick() -> Vec<Vec<Event>> {
        let mut f = vec![vec![pad(TouchPhase::Start, 6.0)]];
        f.extend((0..10).map(|_| vec![pad(TouchPhase::Move, 14.0)]));
        f.push(vec![pad(TouchPhase::End, 0.0)]);
        f.push(vec![coast(TouchPhase::Start, 30.0)]);
        let mut v = 28.0;
        for _ in 0..20 {
            f.push(vec![coast(TouchPhase::Move, v)]);
            v *= 0.9;
        }
        f.push(vec![coast(TouchPhase::End, 0.0)]);
        f
    }

    fn assert_tracks(got: &[f32], want: &[f32]) {
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert!(
                (g - w).abs() < 0.01,
                "frame {i}: offset moved {g}, fingers moved {w}\n got {got:?}\nwant {want:?}"
            );
        }
    }

    #[test]
    fn trackpad_flick_applies_one_to_one_in_the_same_frame() {
        let frames = flick();
        assert_tracks(&run(true, &frames), &expected(&frames));
    }

    /// Pins why `normalize` exists: stock egui 0.38 drops the `Start`
    /// deltas, so the content ends up behind the fingers by exactly those.
    #[test]
    fn stock_egui_drops_start_phase_deltas() {
        let frames = flick();
        let got = run(false, &frames);
        let want = expected(&frames);
        let lost = got.last().unwrap() - want.last().unwrap();
        assert!(
            (lost - (6.0 + 30.0)).abs() < 0.01,
            "expected to lose the two Start deltas (36 pt), lost {lost}"
        );
    }

    #[test]
    fn momentum_without_start_is_not_smoothed() {
        // Momentum `Move`s with no `Start` (missed, or after egui's timeout):
        // stock egui filters every one of these >= 8 pt steps over ~100 ms.
        let frames: Vec<Vec<Event>> = (0..8)
            .map(|_| vec![coast(TouchPhase::Move, 20.0)])
            .collect();
        let want = expected(&frames);
        assert_tracks(&run(true, &frames), &want);
        let stock = run(false, &frames);
        assert!(
            stock[0].abs() < 20.0 * 0.5,
            "stock egui should trail on the first frame, moved {}",
            stock[0]
        );
    }

    #[test]
    fn end_phase_delta_is_applied() {
        let frames = vec![
            vec![pad(TouchPhase::Start, 0.0)],
            vec![pad(TouchPhase::Move, 10.0)],
            vec![pad(TouchPhase::End, 5.0)],
        ];
        assert_tracks(&run(true, &frames), &expected(&frames));
    }

    #[test]
    fn lift_in_the_same_frame_keeps_the_last_step() {
        // The last finger step and the lift arrive together, then the coast
        // starts in the next frame (and in the frame after, a lift and a new
        // touch arrive together).
        let frames = vec![
            vec![pad(TouchPhase::Start, 0.0)],
            vec![pad(TouchPhase::Move, 12.0)],
            vec![pad(TouchPhase::Move, 12.0), pad(TouchPhase::End, 0.0)],
            vec![coast(TouchPhase::Start, 20.0)],
            vec![
                coast(TouchPhase::Move, 15.0),
                coast(TouchPhase::End, 0.0),
                pad(TouchPhase::Start, 3.0),
            ],
            vec![pad(TouchPhase::Move, 4.0)],
        ];
        assert_tracks(&run(true, &frames), &expected(&frames));
        // Stock egui loses the step that shares a frame with `End`.
        let stock = run(false, &frames);
        assert!(
            (stock[2] - stock[1]).abs() < 0.01,
            "stock egui should drop the step before the lift, got {stock:?}"
        );
    }

    #[test]
    fn deferred_end_lands_first_next_frame_and_asks_for_a_repaint() {
        let mut n = TrackpadScroll::default();
        let mut raw = RawInput {
            time: Some(1.0),
            events: vec![pad(TouchPhase::Move, 5.0), pad(TouchPhase::End, 2.0)],
            ..Default::default()
        };
        assert!(n.normalize(&mut raw), "the held End needs another frame");
        assert_eq!(
            raw.events,
            vec![
                pad(TouchPhase::Start, 0.0),
                pad(TouchPhase::Move, 5.0),
                pad(TouchPhase::Move, 2.0),
            ]
        );
        let mut raw = RawInput {
            time: Some(1.01),
            events: vec![Event::PointerMoved(pos2(1.0, 1.0))],
            ..Default::default()
        };
        assert!(!n.normalize(&mut raw));
        assert_eq!(
            raw.events,
            vec![
                pad(TouchPhase::End, 0.0),
                Event::PointerMoved(pos2(1.0, 1.0))
            ]
        );
        // Nothing held, no trackpad input: untouched and no repaint.
        let mut raw = RawInput::default();
        assert!(!n.normalize(&mut raw));
        assert!(raw.events.is_empty());
    }

    #[test]
    fn several_events_in_one_frame_all_land_that_frame() {
        // macOS can deliver two trackpad events between frames.
        let frames = vec![
            vec![pad(TouchPhase::Start, 4.0), pad(TouchPhase::Move, 9.0)],
            vec![pad(TouchPhase::Move, 9.0), pad(TouchPhase::Move, 9.0)],
        ];
        assert_tracks(&run(true, &frames), &expected(&frames));
    }

    #[test]
    fn discrete_mouse_wheel_keeps_smooth_stepping() {
        // One notch of a wheel: egui spreads it over ~100 ms, which we keep.
        let notch = wheel(
            TouchPhase::Move,
            MouseWheelSource::Wheel,
            MouseWheelUnit::Line,
            1.0,
        );
        let mut frames = vec![vec![notch]];
        frames.extend((0..30).map(|_| Vec::new()));
        let got = run(true, &frames);
        let full = *got.last().unwrap();
        assert!(full < -10.0, "the notch should scroll, moved {full}");
        assert!(
            got[0].abs() < full.abs() * 0.5,
            "first frame should only start the smooth step: {} of {full}",
            got[0]
        );
    }

    #[test]
    fn a_linux_touchpad_moves_the_content_in_the_frame_it_reports() {
        let touchpad =
            |phase, dy| wheel(phase, MouseWheelSource::Unknown, MouseWheelUnit::Point, dy);
        let mut frames = vec![vec![touchpad(TouchPhase::Start, -14.0)]];
        frames.extend((0..10).map(|_| vec![touchpad(TouchPhase::Move, -40.0)]));
        frames.push(vec![touchpad(TouchPhase::End, 0.0)]);
        assert_eq!(run(true, &frames), expected(&frames));
    }

    #[test]
    fn non_trackpad_events_pass_through_untouched() {
        let mut n = TrackpadScroll::default();
        let events = vec![
            Event::PointerMoved(pos2(1.0, 2.0)),
            wheel(
                TouchPhase::Start,
                MouseWheelSource::Unknown,
                MouseWheelUnit::Line,
                5.0,
            ),
            wheel(
                TouchPhase::Move,
                MouseWheelSource::Wheel,
                MouseWheelUnit::Line,
                1.0,
            ),
        ];
        let mut raw = RawInput {
            events: events.clone(),
            ..Default::default()
        };
        n.normalize(&mut raw);
        assert_eq!(raw.events, events);
    }

    #[test]
    fn start_with_delta_is_split() {
        let mut n = TrackpadScroll::default();
        let mut raw = RawInput {
            time: Some(1.0),
            events: vec![pad(TouchPhase::Start, 6.0)],
            ..Default::default()
        };
        n.normalize(&mut raw);
        assert_eq!(
            raw.events,
            vec![pad(TouchPhase::Start, 0.0), pad(TouchPhase::Move, 6.0)]
        );
        // A long pause re-opens the touch before the next step.
        let mut raw = RawInput {
            time: Some(1.5),
            events: vec![pad(TouchPhase::Move, 3.0)],
            ..Default::default()
        };
        n.normalize(&mut raw);
        assert_eq!(
            raw.events,
            vec![pad(TouchPhase::Start, 0.0), pad(TouchPhase::Move, 3.0)]
        );
    }
}
