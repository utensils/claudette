//! Moves a scrolled view in the frame the wheel turns.
//!
//! egui's `ScrollArea` takes the wheel after it has drawn its contents, so
//! they move one frame later. Here the move is worked out before the contents
//! are drawn. The wheel is left in place while they are, for an area inside
//! this one to take: then this one goes back to where it was and the frame is
//! laid out again. Anything at or past an edge (rubber banding, passing the
//! wheel on to a parent, sticking to the end) stays with egui.

use egui::scroll_area::ScrollAreaOutput;
use egui::{Id, Rect, ScrollArea, Ui, Vec2};

/// Where the area was left by the last frame.
#[derive(Clone, Copy)]
struct Last {
    offset: f32,
    max: f32,
    rect: Rect,
    /// Pulled past an edge, which egui lets go of at its own pace.
    stretched: bool,
    /// An area inside took the wheel at this time.
    inner: Option<f64>,
    /// Go back here: the wheel was not for this area.
    back: Option<f32>,
}

/// While an inner area keeps the wheel, it is not guessed at again.
const INNER_KEEPS: f64 = 0.5;

/// A move made ahead of egui.
pub struct Ahead {
    key: Id,
    from: f32,
    delta: f32,
}

/// The offset for this frame if the wheel moves a view `from` one of
/// `0..=max`, drawn in `rect`.
pub fn ahead(ui: &Ui, key: Id, rect: Rect, from: f32, max: f32) -> Option<(f32, Ahead)> {
    let (delta, now) = ui.input(|i| (i.smooth_scroll_delta.y, i.time));
    let to = from - delta;
    if delta == 0. || to <= 0. || to >= max || from < 0. || from > max {
        return None;
    }
    let last = ui.data(|d| d.get_temp::<Last>(key));
    let inner = last.and_then(|l| l.inner);
    if last.is_some_and(|l| l.stretched) {
        return None;
    }
    if inner.is_some_and(|at| now - at < INNER_KEEPS)
        || !ui.is_enabled()
        || !ui.rect_contains_pointer(rect)
    {
        return None;
    }
    Some((to, Ahead { key, from, delta }))
}

/// Call at the end of the contents.
pub fn drawn(ui: &Ui, ahead: Option<Ahead>) {
    if let Some(ahead) = ahead {
        ahead.drawn(ui);
    }
}

impl Ahead {
    fn drawn(self, ui: &Ui) {
        let taken = ui.input_mut(|i| {
            let taken = i.smooth_scroll_delta.y != self.delta;
            if !taken {
                // A trace of it, so that egui still sees the area scroll
                // (the bar shows, sticking to the end stops).
                i.smooth_scroll_delta.y = self.delta.signum() * 1e-3;
            }
            taken
        });
        if taken {
            let now = ui.input(|i| i.time);
            ui.data_mut(|d| {
                let last = Last {
                    offset: self.from,
                    max: 0.,
                    rect: Rect::NOTHING,
                    stretched: false,
                    inner: Some(now),
                    back: Some(self.from),
                };
                d.insert_temp(self.key, last);
            });
            ui.ctx().request_discard("an inner area scrolls");
        }
    }
}

/// Where to go back to after an inner area took the wheel.
pub fn back(ui: &Ui, key: Id) -> Option<f32> {
    ui.data_mut(|d| {
        let mut last = d.get_temp::<Last>(key)?;
        let back = last.back.take()?;
        d.insert_temp(key, last);
        Some(back)
    })
}

/// `area`, moved ahead. Pair with [`end`]; not for a frame that places the
/// area itself.
pub fn begin(ui: &Ui, key: Id, area: ScrollArea) -> (ScrollArea, Option<Ahead>) {
    if let Some(back) = back(ui, key) {
        return (area.vertical_scroll_offset(back), None);
    }
    let last = ui.data(|d| d.get_temp::<Last>(key));
    match last.and_then(|l| ahead(ui, key, l.rect, l.offset, l.max)) {
        Some((to, ahead)) => (area.vertical_scroll_offset(to), Some(ahead)),
        None => (area, None),
    }
}

/// Remember where the area is now.
pub fn end<R>(ui: &Ui, key: Id, out: &ScrollAreaOutput<R>) {
    ui.data_mut(|d| {
        let old = d.get_temp::<Last>(key);
        let last = Last {
            offset: out.state.clamped_offset().y,
            max: (out.content_size - out.inner_rect.size()).max(Vec2::ZERO).y,
            rect: out.inner_rect,
            stretched: out.state.unclamped_offset().y != out.state.clamped_offset().y,
            inner: old.and_then(|l| l.inner),
            back: old.and_then(|l| l.back),
        };
        d.insert_temp(key, last);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, MouseWheelSource, MouseWheelUnit, RawInput, Sense};
    use egui::{TouchPhase, pos2, vec2};

    struct Page {
        ctx: Context,
        time: f64,
        /// The first row's top and the inner area's first row's top.
        tops: (f32, f32),
    }

    impl Page {
        fn new() -> Self {
            let mut page = Self {
                ctx: Context::default(),
                time: 0.,
                tops: (0., 0.),
            };
            page.frame(None);
            page.frame(None);
            page
        }

        fn frame(&mut self, wheel: Option<(f32, f32)>) {
            let mut events = Vec::new();
            if let Some((y, dy)) = wheel {
                events.push(Event::PointerMoved(pos2(50., y)));
                for (phase, dy) in [(TouchPhase::Start, 0.), (TouchPhase::Move, dy)] {
                    events.push(Event::MouseWheel {
                        unit: MouseWheelUnit::Point,
                        delta: vec2(0., dy),
                        phase,
                        modifiers: Modifiers::NONE,
                        source: MouseWheelSource::Unknown,
                    });
                }
            }
            self.events(events);
        }

        fn events(&mut self, events: Vec<Event>) {
            self.time += 1. / 60.;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(200., 300.))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let tops = &mut self.tops;
            let mut out = self.ctx.run_ui(input, |ui| {
                let key = Id::unique("page");
                let area = ScrollArea::vertical().auto_shrink([false, false]);
                let (area, ahead) = begin(ui, key, area);
                let out = area.show(ui, |ui| {
                    tops.0 = ui.max_rect().top();
                    ui.allocate_exact_size(vec2(100., 100.), Sense::hover());
                    ScrollArea::vertical()
                        .id_salt("inner")
                        .max_height(50.)
                        .show(ui, |ui| {
                            tops.1 = ui.max_rect().top();
                            ui.allocate_exact_size(vec2(100., 500.), Sense::hover());
                        });
                    ui.allocate_exact_size(vec2(100., 2000.), Sense::hover());
                    drawn(ui, ahead);
                });
                end(ui, key, &out);
            });
            out.textures_delta.clear(); // no renderer here
        }
    }

    #[test]
    fn the_contents_move_in_the_frame_of_the_wheel() {
        let mut p = Page::new();
        p.frame(Some((250., -20.)));
        assert!((p.tops.0 + 20.).abs() < 0.1, "{:?}", p.tops);
        p.frame(Some((250., -20.)));
        assert!((p.tops.0 + 40.).abs() < 0.1, "{:?}", p.tops);
        // And no further once it stops.
        for _ in 0..3 {
            p.frame(None);
        }
        assert!((p.tops.0 + 40.).abs() < 0.1, "{:?}", p.tops);
    }

    #[test]
    fn an_inner_area_keeps_its_wheel() {
        let mut p = Page::new();
        let (outer, inner) = p.tops;
        for _ in 0..3 {
            p.frame(Some((120., -20.)));
            assert_eq!(p.tops.0, outer, "the page stays");
        }
        p.frame(None);
        assert_eq!(p.tops.0, outer);
        assert!((inner - p.tops.1 - 60.).abs() < 0.1, "{inner} {:?}", p.tops);
    }

    #[test]
    fn the_top_edge_stops_the_page() {
        let mut p = Page::new();
        p.frame(Some((250., -30.)));
        p.frame(Some((250., 500.)));
        p.frame(None);
        assert_eq!(p.tops.0, 0.);
    }

    /// A trackpad pulls the page past its top, then turns back.
    #[test]
    fn a_stretched_page_lets_go_at_eguis_pace() {
        let mut p = Page::new();
        let pad = |phase, dy| {
            vec![
                Event::PointerMoved(pos2(50., 250.)),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0., dy),
                    phase,
                    modifiers: Modifiers::NONE,
                    source: MouseWheelSource::Trackpad,
                },
            ]
        };
        p.events(pad(TouchPhase::Start, 0.));
        for _ in 0..4 {
            p.events(pad(TouchPhase::Move, 40.));
        }
        p.events(pad(TouchPhase::Move, 0.));
        let stretched = p.tops.0;
        assert!(stretched > 5., "pulled past the top: {stretched}");
        p.events(pad(TouchPhase::Move, -2.));
        p.events(pad(TouchPhase::Move, 0.));
        let after = p.tops.0;
        assert!(after > 0. && after <= stretched, "{stretched} to {after}");
    }
}
