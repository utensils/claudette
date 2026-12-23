use super::*;
use crate::theme::{self, ThemeRegistry};

const HEADLINE: &str = "Sessions that finished cleanly";

fn sessions() -> MetricModal {
    let mut m = MetricModal::new(MetricKind::Success, MetricsRange::ThirtyDays);
    let _ = m.request();
    let mut v = model::unavailable_view(MetricKind::Success);
    v.value = Some(("90%".into(), Tone::Normal));
    v.context = Some(vec![(HEADLINE.into(), Tone::Muted)]);
    v.rows = (0..32)
        .map(|i| Row {
            id: i.to_string(),
            date: None,
            filter: None,
            open: Some(("w".into(), i.to_string())),
            hint: None,
            cells: vec![
                Some(model::Cell {
                    text: format!("Session {i}"),
                    tone: Tone::Normal,
                }),
                None,
                None,
                None,
                None,
            ],
        })
        .collect();
    m.load = Load::Ready(Box::new(v));
    m
}

struct Harness {
    ctx: egui::Context,
    state: AppState,
    theme: std::sync::Arc<ThemeTokens>,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let theme = ThemeRegistry::load().get(theme::DEFAULT_DARK);
        ctx.set_fonts(theme::fonts::definitions());
        ctx.global_style_mut(|st| theme::visuals::apply(st, &theme));
        Self {
            ctx,
            state: AppState {
                metric_modal: Some(sessions()),
                ..Default::default()
            },
            theme,
        }
    }
    fn frame(&mut self, size: egui::Vec2, events: Vec<egui::Event>) -> egui::FullOutput {
        let mut out = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| show(ui.ctx(), &self.theme, &mut self.state),
        );
        out.textures_delta.clear();
        out
    }
    fn settle(&mut self, size: egui::Vec2) -> egui::FullOutput {
        for _ in 0..4 {
            self.frame(size, vec![]);
        }
        self.frame(size, vec![])
    }
}

fn text(out: &egui::FullOutput, label: &str) -> (Rect, Rect, usize) {
    out.shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(s) if s.galley.job.text == label => Some((
                s.galley.rect.translate(s.pos.to_vec2()),
                shape.clip_rect,
                s.galley.rows.len(),
            )),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {label}"))
}

#[test]
fn headline_and_controls_reflow_with_text_zoom() {
    let mut h = Harness::new();
    let out = h.settle(vec2(468., 312.)); // 720 x 480 at 20/13 zoom
    let (label, clip, lines) = text(&out, HEADLINE);
    assert_eq!(lines, 1, "{label:?}");
    let (copy, _, _) = text(&out, tr(NS, "detail_copy_csv"));
    assert!(clip.contains_rect(copy) && clip.contains_rect(label));
    assert!(copy.top() > label.bottom(), "{copy:?} {label:?}");
    let out = h.settle(vec2(1400., 840.));
    let (copy, clip, _) = text(&out, tr(NS, "detail_copy_csv"));
    let (label, _, _) = text(&out, HEADLINE);
    assert!(copy.left() > label.right() && copy.bottom() < label.top());
    assert!(clip.height() > 660. && clip.height() < 740., "{clip:?}");
}

#[test]
fn a_refused_copy_says_so_instead_of_copied() {
    let mut h = Harness::new();
    crate::os::clipboard::refuse_copies(&h.ctx);
    let size = vec2(1400., 840.);
    let out = h.settle(size);
    let at = text(&out, tr(NS, "detail_copy_csv")).0.center();
    for pressed in [true, false] {
        h.frame(
            size,
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let out = h.settle(size);
    text(&out, tr(NS, "detail_copy_failed"));
    text(&out, tr(NS, "detail_copy_csv"));
}

#[test]
fn reopening_starts_at_the_controls_after_scrolling_the_table() {
    let mut h = Harness::new();
    let size = vec2(800., 640.);
    let initial = h.settle(size);
    let key = tr(NS, "detail_copy_csv");
    let y = text(&initial, key).0.top();
    h.frame(
        size,
        vec![
            egui::Event::PointerMoved(egui::pos2(400., 300.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -530.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            },
        ],
    );
    let scrolled = h.settle(size);
    assert!(
        scrolled
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,egui::Shape::Text(x) if x.galley.job.text=="Session 9"))
    );
    // End the wheel gesture so no further input is delivered to the new report.
    h.frame(
        size,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::Vec2::ZERO,
            phase: egui::TouchPhase::End,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Wheel,
        }],
    );
    h.state.metric_modal = None;
    h.settle(size);
    h.state.metric_modal = Some(sessions());
    let reopened = h.settle(size);
    let y2 = text(&reopened, key).0.top();
    assert!(
        (y2 - y).abs() < 1.,
        "{y}->{y2}, delta {:?}",
        h.ctx.input(|i| i.smooth_scroll_delta)
    );
}

#[test]
fn split_hint_and_table_keep_dates_and_numbers_legible() {
    let mut h = Harness::new();
    let Load::Ready(v) = &mut h.state.metric_modal.as_mut().unwrap().load else {
        unreachable!()
    };
    v.days.push(model::Day {
        date: "2026-12-20".into(),
        values: Vec::new(),
        recorded: true,
    });
    let fields = [
        ("session", "Session", "smooth-oregano", false),
        ("repository", "Repository", "Fresh Project", false),
        ("turns", "Turns", "12", true),
        ("started", "Started", "Dec 18", false),
        ("length", "Length", "40s", true),
        ("ended", "Ended", "Dec 20", false),
    ];
    v.columns = fields
        .iter()
        .map(|&(key, label, _, numeric)| model::Column {
            key,
            label,
            numeric,
        })
        .collect();
    v.rows.truncate(1);
    v.rows[0].cells = fields
        .iter()
        .map(|&(_, _, value, _)| {
            Some(model::Cell {
                text: value.into(),
                tone: Tone::Normal,
            })
        })
        .collect();
    let wide = h.settle(vec2(1400., 840.));
    let hint = text(&wide, tr(NS, "detail_day_hint")).0;
    let split = text(&wide, tr(NS, "detail_split_by")).0;
    assert!(
        hint.y_range().intersects(split.y_range()),
        "{split:?}, {hint:?}"
    );
    let narrow = h.settle(vec2(468., 830.));
    for label in [
        "Turns", "Started", "Ended", "Length", "Dec 18", "Dec 20", "12", "40s",
    ] {
        let (r, clip, _) = text(&narrow, label);
        assert!(clip.contains_rect(r), "{r:?}, {clip:?}");
        assert!(!narrow.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(x) if x.galley.job.text==label && x.galley.elided)),"truncated {label}");
    }
}

#[test]
fn keyboard_can_close_the_report_and_reopen_its_tile() {
    let mut h = Harness::new();
    let size = vec2(1200., 900.);
    h.settle(size);
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = h.frame(size, vec![enter(true), enter(false)]);
    assert!(
        h.state.metric_modal.is_none(),
        "Enter should activate Close"
    );
    // eframe paints one pass to release the modal layer and another to
    // return focus before the next input sequence.
    for i in 0..3 {
        let events = if i == 2 {
            vec![enter(true), enter(false)]
        } else {
            vec![]
        };
        let mut output = h.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                let clicked = crate::views::dashboard::stats::show(ui, &h.state, &h.theme);
                assert_eq!(clicked, (i == 2).then_some(MetricKind::Success));
            },
        );
        output.textures_delta.clear();
    }
}
