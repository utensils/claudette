//! Streamed text types itself out behind a blinking caret. Text a paused
//! turn or a finished one leaves behind shows whole.

use std::time::Duration;

use egui::{Id, Rect, Sense, Ui, pos2, vec2};

use crate::state::LiveTurn;
use crate::theme::ThemeTokens;

/// Characters a second while the reveal keeps up.
const RATE: f64 = 60.;
/// A longer backlog drains within this many seconds.
const LAG: f64 = 0.2;
/// Long replies lay out less often: Markdown is parsed again each time.
const LONG: usize = 2_000;
const STEP: Duration = Duration::from_millis(33);
const LONG_STEP: Duration = Duration::from_millis(80);
/// One blink, in four steps.
const BLINK: f64 = 0.9;

/// How much of one session's newest text is showing.
#[derive(Clone, Copy)]
struct Reveal {
    started: std::time::Instant,
    segment: usize,
    shown: f64,
    at: f64,
}

/// Characters showing after `dt` seconds, of `len`.
fn advance(shown: f64, len: f64, dt: f64) -> f64 {
    // A shorter text is another text.
    let shown = if shown > len { 0. } else { shown };
    let rate = RATE.max((len - shown) / LAG);
    (shown + dt * rate).min(len)
}

/// The part of segment `i` to draw now.
pub(super) fn visible<'a>(ui: &Ui, cs: &str, live: &LiveTurn, i: usize, text: &'a str) -> &'a str {
    if i + 1 != live.segments.len() || crate::theme::motion::still(ui.ctx()) {
        return text;
    }
    let id = Id::unique(("typing", cs));
    let now = ui.input(|i| i.time);
    let len = text.chars().count();
    let step = if len > LONG { LONG_STEP } else { STEP };
    let last = ui
        .data(|d| d.get_temp::<Reveal>(id))
        .filter(|r| r.started == live.started && r.segment == i);
    let mut next = last.unwrap_or(Reveal {
        started: live.started,
        segment: i,
        shown: 0.,
        at: now - step.as_secs_f64(),
    });
    // One step at a time, however often something else repaints.
    let dt = now - next.at;
    if last.is_none() || dt >= step.as_secs_f64() * 0.9 {
        next.shown = advance(next.shown, len as f64, dt);
        next.at = now;
        ui.data_mut(|d| d.insert_temp(id, next));
    }
    let shown = next.shown as usize;
    if shown >= len {
        return text;
    }
    ui.ctx().request_repaint_after(step);
    let end = text.char_indices().nth(shown).map_or(text.len(), |c| c.0);
    &text[..end]
}

/// The caret, on its own line under the text.
pub(super) fn caret(ui: &mut Ui, t: &ThemeTokens) {
    let line = 14. * 1.7;
    let (rect, _) = ui.allocate_exact_size(vec2(2., line), Sense::hover());
    let quarter = BLINK / 4.;
    let still = crate::theme::motion::still(ui.ctx());
    let now = ui.input(|i| i.time);
    let step = if still {
        0
    } else {
        (now / quarter) as usize % 4
    };
    let alpha = [1., 0.5, 0., 0.5][step];
    let bar = Rect::from_min_size(pos2(rect.left() + 1., rect.top() + 6.), vec2(1., 14.));
    ui.painter()
        .rect_filled(bar, 0., t.c.text_primary.gamma_multiply(alpha));
    if !still {
        let next = Duration::from_secs_f64(quarter - now % quarter);
        ui.ctx().request_repaint_after(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::LiveSegment;

    #[test]
    fn the_reveal_is_steady_and_catches_up_with_a_burst() {
        assert_eq!(advance(0., 10., 0.05), 3.);
        assert_eq!(advance(0., 1000., 0.1), 500.);
        assert_eq!(advance(9., 10., 1.), 10.);
        // The next message starts over.
        assert_eq!(advance(50., 6., 0.05), 3.);
    }

    #[test]
    fn reduced_motion_shows_streamed_text_at_once() {
        let ctx = egui::Context::default();
        crate::theme::motion::set(&ctx, true);
        let mut live = LiveTurn::new("w".into());
        live.segments.push(LiveSegment::Text("hello there".into()));
        let mut out = ctx.run_ui(Default::default(), |ui| {
            assert_eq!(visible(ui, "cs", &live, 0, "hello there"), "hello there");
        });
        out.textures_delta.clear();
    }

    #[test]
    fn only_the_newest_text_types_and_a_new_turn_starts_over() {
        let ctx = egui::Context::default();
        let text = "Žluťoučký kůň úpěl";
        let mut live = LiveTurn::new("w".into());
        live.segments.push(LiveSegment::Text(text.into()));
        let show = |live: &LiveTurn, i: usize, time: f64| {
            let mut shown = String::new();
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| shown = visible(ui, "c", live, i, text).into());
            out.textures_delta.clear();
            shown
        };
        let first = show(&live, 0, 1.);
        assert!(!first.is_empty() && first.len() < text.len());
        assert!(text.starts_with(&first));
        assert_eq!(show(&live, 0, 2.), text);
        live.started += Duration::from_secs(1);
        assert!(show(&live, 0, 3.).len() < text.len());
        live.segments.push(LiveSegment::Text(text.into()));
        assert_eq!(show(&live, 0, 3.), text);
    }
}
