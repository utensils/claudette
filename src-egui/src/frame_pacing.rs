//! Cap repaint-loop frames at the display's refresh rate.
//!
//! Always on macOS (Metal), and elsewhere after a frame that was not shown
//! because it looked like the last one (`repaint`): nothing else then holds
//! the next one back, also when all that happens is that the pointer moves or
//! that a list is scrolled past its end. And on X11 when the CPU paints: the
//! server takes plain pixels without waiting for the display. There the event
//! loop waits ([`FramePacer::next`]), so that a click or key ends it.
//!
//! winit's macOS `request_redraw` isn't tied to the display: the next frame
//! starts as soon as the last one returns. Only a blocking present paces
//! frames. glow's `swap_buffers` blocks. A `CAMetalLayer` with two drawables
//! (egui-wgpu's low-latency setting) does not block, because the window
//! server hands a drawable back as soon as it has composited it. A
//! continuous repaint (an animation, a streaming agent turn, the bench
//! driver) then renders about 1.5 frames per 120 Hz refresh. The extra
//! frames are replaced before they reach the screen, so their CPU and GPU
//! time is wasted.
//!
//! [`FramePacer::pace`] runs in `App::raw_input_hook`, before the frame is
//! built. A frame that carries no input and starts less than one refresh
//! period after the previous frame waits out the remainder. `RawInput::time`
//! is then re-stamped, so animations still advance by wall time.
//!
//! Other frames with input events (trackpad scroll, pointer, keys) never wait,
//! so input latency is unchanged. The target interval is a little under the
//! period ([`SLACK`]), so every refresh still gets a fresh frame despite
//! sleep jitter.
//!
//! The wait can't be a single `thread::sleep`. macOS gives the process's
//! timers a leeway of half their duration (measured on this machine: a
//! 4.8 ms sleep returns 2.4 ms late), which would push a 120 Hz loop to
//! about 96 fps. [`sleep_until`] sleeps half of the remaining time per step,
//! so the overshoot shrinks with each step whatever the leeway.

use std::time::{Duration, Instant};

/// How far under the refresh period the target interval sits.
const SLACK: Duration = Duration::from_micros(500);

/// Refresh rates outside this range are treated as unknown (no pacing).
const HZ_RANGE: std::ops::RangeInclusive<f32> = 30.0..=500.0;

#[derive(Debug, Default)]
pub struct FramePacer {
    last_start: Option<Instant>,
    /// When the one after may start if nobody waits for it.
    #[cfg(not(target_os = "macos"))]
    next: Option<Instant>,
}

fn refresh_rate(raw: &egui::RawInput) -> Option<f32> {
    let root = raw.viewports.get(&egui::ViewportId::ROOT)?;
    root.monitor_refresh_rate
}

/// Comes in streams, of which only the last matters.
fn flows(e: &egui::Event) -> bool {
    matches!(
        e,
        egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_) | egui::Event::MouseWheel { .. }
    )
}

impl FramePacer {
    /// Wait if this frame would start too soon after the last one (see the
    /// module docs), then record its start. `skipped`: the last one was not
    /// shown, so not even the display holds back a busy mouse.
    #[cfg(any(target_os = "macos", test))]
    pub fn pace(&mut self, raw: &mut egui::RawInput, skipped: bool) {
        let refresh_hz = refresh_rate(raw);
        let has_input = raw.events.iter().any(|e| !(skipped && flows(e)));
        if let Some(prev) = self.last_start
            && let Some(wait) = wait_for(prev.elapsed(), refresh_hz, has_input)
        {
            let before = Instant::now();
            sleep_until(before + wait);
            if let Some(t) = &mut raw.time {
                *t += before.elapsed().as_secs_f64();
            }
        }
        self.last_start = Some(Instant::now());
    }

    /// Record the start of a frame. `unpaced`: the display never holds one
    /// back (X11 without a GPU), so an unknown refresh rate counts as 60 Hz.
    #[cfg(not(target_os = "macos"))]
    pub fn started(&mut self, raw: &egui::RawInput, unpaced: bool) {
        let now = Instant::now();
        // What a click or key did may take another frame to show.
        let awaited = !raw.events.iter().all(flows);
        let hz = refresh_rate(raw)
            .filter(|hz| HZ_RANGE.contains(hz))
            .or(unpaced.then_some(60.0));
        self.next = wait_for(Duration::ZERO, hz, awaited).map(|wait| now + wait);
        self.last_start = Some(now);
    }

    /// The earliest start of the next frame, for the event loop
    /// (`eframe::hold_next_frame`), if the display does not hold it back.
    #[cfg(not(target_os = "macos"))]
    pub fn next(&self) -> Option<Instant> {
        self.next
    }
}

/// How long a frame starting `since_prev` after the previous one should
/// wait, if at all.
pub fn wait_for(
    since_prev: Duration,
    refresh_hz: Option<f32>,
    has_input: bool,
) -> Option<Duration> {
    if has_input {
        return None;
    }
    let hz = refresh_hz.filter(|hz| HZ_RANGE.contains(hz))?;
    let target = Duration::from_secs_f64(1.0 / f64::from(hz)).saturating_sub(SLACK);
    (since_prev < target).then(|| target - since_prev)
}

/// Within this of the deadline, stop sleeping.
#[cfg(any(target_os = "macos", test))]
const CLOSE_ENOUGH: Duration = Duration::from_micros(100);

/// Sleep until `deadline` (to within [`CLOSE_ENOUGH`], plus that step's
/// leeway) by sleeping half of the remaining time per step.
#[cfg(any(target_os = "macos", test))]
pub fn sleep_until(deadline: Instant) {
    sleep_until_with(deadline, Instant::now, std::thread::sleep);
}

#[cfg(any(target_os = "macos", test))]
fn sleep_until_with(
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) {
    loop {
        let left = deadline.saturating_duration_since(now());
        if left <= CLOSE_ENOUGH {
            return;
        }
        sleep(left / 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(f64) -> Duration = |ms| Duration::from_secs_f64(ms / 1000.0);

    #[test]
    fn input_frames_never_wait() {
        assert_eq!(wait_for(MS(1.0), Some(120.0), true), None);
    }

    #[test]
    fn repaint_loop_frames_wait_out_the_refresh_period() {
        // 120 Hz: target 8.333 - 0.5 = 7.833 ms between frame starts.
        let w = wait_for(MS(3.0), Some(120.0), false).expect("should wait");
        assert!((w.as_secs_f64() * 1000.0 - 4.833).abs() < 0.01, "{w:?}");
        assert_eq!(wait_for(MS(8.0), Some(120.0), false), None);
        // 60 Hz display: about 16.2 ms between starts.
        let w = wait_for(MS(1.0), Some(60.0), false).expect("should wait");
        assert!((w.as_secs_f64() * 1000.0 - 15.167).abs() < 0.01, "{w:?}");
    }

    #[test]
    fn sleep_until_does_not_overshoot_like_a_plain_sleep() {
        // Under simulated 50% macOS timer leeway (where a plain 8 ms sleep
        // would overshoot by 4 ms), halving steps converge well under 1 ms.
        let target = MS(8.0);
        let origin = Instant::now();
        let clock = std::cell::Cell::new(origin);
        let mut steps = Vec::new();
        sleep_until_with(
            origin + target,
            || clock.get(),
            |d| {
                steps.push(d);
                clock.set(clock.get() + d + d / 2);
            },
        );
        let simulated = clock.get().saturating_duration_since(origin);
        assert!(steps.len() >= 3, "expected halving steps, got {steps:?}");
        assert!(
            simulated + CLOSE_ENOUGH >= target,
            "woke early: {simulated:?}"
        );
        assert!(
            simulated < target + MS(0.5),
            "halving overshot under 50% leeway: {simulated:?}"
        );

        // Real clock: never wakes early and returns once the deadline arrives.
        let start = Instant::now();
        sleep_until(start + target);
        let took = start.elapsed();
        assert!(took + CLOSE_ENOUGH >= target, "woke early: {took:?}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_frame_that_changed_nothing_holds_the_next_one_unless_someone_waits() {
        let next_after = |events: Vec<egui::Event>| {
            let mut raw = egui::RawInput {
                events,
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .monitor_refresh_rate = Some(120.0);
            let mut p = FramePacer::default();
            p.started(&raw, false);
            p.next()
        };
        let moved = egui::Event::PointerMoved(egui::Pos2::ZERO);
        for events in [vec![], vec![moved.clone()]] {
            let next = next_after(events).expect("it waits");
            let left = next.saturating_duration_since(Instant::now());
            assert!(MS(5.0) < left && left < MS(8.0), "{left:?}");
        }
        assert_eq!(next_after(vec![moved, egui::Event::Copy]), None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn an_unknown_refresh_rate_counts_as_60_hz_when_nothing_else_paces() {
        for hz in [None, Some(0.0)] {
            let mut raw = egui::RawInput::default();
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .monitor_refresh_rate = hz;
            let mut p = FramePacer::default();
            p.started(&raw, false);
            assert_eq!(p.next(), None);
            p.started(&raw, true);
            let next = p.next().expect("it waits");
            let left = next.saturating_duration_since(Instant::now());
            assert!(MS(12.0) < left && left < MS(16.5), "{left:?}");
            raw.events.push(egui::Event::Copy);
            p.started(&raw, true);
            assert_eq!(p.next(), None, "someone waits");
        }
    }

    #[test]
    fn unknown_refresh_rate_does_not_pace() {
        assert_eq!(wait_for(MS(1.0), None, false), None);
        assert_eq!(wait_for(MS(1.0), Some(0.0), false), None);
        assert_eq!(wait_for(MS(1.0), Some(f32::NAN), false), None);
    }

    #[test]
    fn pace_restamps_time_and_skips_input_frames() {
        let mut p = FramePacer::default();
        let raw_at = |t: f64, events: Vec<egui::Event>| {
            let mut raw = egui::RawInput {
                time: Some(t),
                events,
                ..Default::default()
            };
            raw.viewports.insert(
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    monitor_refresh_rate: Some(120.0),
                    ..Default::default()
                },
            );
            raw
        };
        let mut first = raw_at(1.0, Vec::new());
        p.pace(&mut first, false);
        assert_eq!(first.time, Some(1.0), "the first frame never waits");

        let started = Instant::now();
        let mut idle = raw_at(1.001, Vec::new());
        p.pace(&mut idle, false);
        let waited = started.elapsed().as_secs_f64();
        assert!(
            waited > 0.005,
            "should wait most of a period, waited {waited}"
        );
        assert!(idle.time.unwrap() > 1.001 + 0.005);

        let started = Instant::now();
        let mut input = raw_at(1.02, vec![egui::Event::PointerGone]);
        p.pace(&mut input, true);
        assert!(started.elapsed() < MS(2.0));
        assert_eq!(input.time, Some(1.02));

        let moved = || vec![egui::Event::PointerMoved(egui::Pos2::ZERO)];
        let started = Instant::now();
        p.pace(&mut raw_at(1.03, moved()), false);
        assert!(started.elapsed() < MS(2.0));
        p.pace(&mut raw_at(1.03, moved()), true);
        assert!(MS(5.0) < started.elapsed(), "nothing was shown");

        let wheel = || egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 40.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        };
        let started = Instant::now();
        p.pace(&mut raw_at(1.04, vec![wheel()]), false);
        assert!(started.elapsed() < MS(2.0));
        p.pace(&mut raw_at(1.04, vec![wheel()]), true);
        assert!(MS(5.0) < started.elapsed(), "nothing was shown");
        // A click or key beside it goes at once.
        let started = Instant::now();
        p.pace(&mut raw_at(1.05, vec![wheel(), egui::Event::Copy]), true);
        assert!(started.elapsed() < MS(2.0));
    }
}
