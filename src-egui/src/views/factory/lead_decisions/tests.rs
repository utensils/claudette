use serde_json::json;

use super::*;

fn decision(id: i64) -> DecisionItem {
    DecisionItem {
        event_id: id,
        seq: Some(id),
        task_id: None,
        text: format!("Decision body {id}"),
        reason: None,
        created_at: "2026-12-07T10:00:00Z".into(),
    }
}

fn overview(decisions: Vec<DecisionItem>) -> FactoryOverview {
    let mut o: FactoryOverview = serde_json::from_value(json!({
        "factory_id": "f", "name": "F", "status": "active",
        "health": {"kind": "on_track"}, "lead": {"state": "working"}
    }))
    .unwrap();
    o.decisions = decisions;
    o
}

fn recent(lines: &[(i64, &str)]) -> Vec<EventLine> {
    lines
        .iter()
        .map(|(id, text)| EventLine {
            event_id: *id,
            seq: Some(*id),
            task_id: None,
            summary: (*text).into(),
            created_at: "2026-12-07T08:00:00Z".into(),
        })
        .collect()
}

#[test]
fn the_overview_wins_and_an_older_one_falls_back_to_the_snapshot() {
    let snap = recent(&[(2, "Second"), (5, "Fifth"), (3, "Third")]);
    let full = vec![decision(5), decision(4)];
    assert_eq!(*newest_first(&overview(full.clone()), &snap), full);
    let old: Vec<_> = newest_first(&overview(vec![]), &snap)
        .iter()
        .map(|d| (d.seq, d.text.clone(), d.reason.clone()))
        .collect();
    let want = [(5, "Fifth"), (3, "Third"), (2, "Second")];
    assert_eq!(old, want.map(|(n, s)| (Some(n), s.to_string(), None)));
    assert!(newest_first(&overview(vec![]), &[]).is_empty());
}

struct Harness {
    ctx: egui::Context,
    tokens: Arc<ThemeTokens>,
}

/// What a frame drew: each text with where it is and what clips it.
struct Frame {
    texts: Vec<(String, Rect, Rect)>,
    /// The list's height in its panel.
    height: f32,
    laid_out: usize,
    repaint: bool,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        ctx.enable_accesskit();
        let tokens = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
        // The first frame has no fonts laid out yet.
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        Self { ctx, tokens }
    }

    fn frame(&self, list: &[DecisionItem], width: f32, events: Vec<egui::Event>) -> Frame {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 800.0))),
            events,
            ..Default::default()
        };
        let id = Id::unique(("lead-decisions", "f"));
        let before = self.memory().map_or(0, |m| m.laid_out);
        let mut height = 0.0;
        let mut out = self.ctx.run_ui(input, |ui| {
            let top = ui.cursor().top();
            show(ui, &self.tokens, "f", list);
            height = ui.min_rect().bottom() - top;
        });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.take().unwrap().nodes;
        assert!(
            nodes
                .iter()
                .any(|(n, node)| *n == id.accesskit_id() && node.label() == Some("Lead decisions"))
        );
        let texts = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_string(),
                    t.visual_bounding_rect(),
                    s.clip_rect,
                )),
                _ => None,
            })
            .collect();
        Frame {
            texts,
            height,
            laid_out: self.memory().unwrap().laid_out - before,
            repaint: out
                .viewport_output
                .values()
                .any(|v| v.repaint_delay == std::time::Duration::ZERO),
        }
    }

    fn memory(&self) -> Option<Memory> {
        self.ctx
            .data(|d| d.get_temp(Id::unique(("lead-decisions", "f"))))
    }

    /// Frames until the list asks for no more.
    fn settle(&self, list: &[DecisionItem], width: f32) -> Frame {
        for _ in 0..60 {
            let f = self.frame(list, width, vec![]);
            if !f.repaint {
                return f;
            }
        }
        panic!("the list never rests");
    }
}

fn press(key: Key) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

#[test]
fn decisions_are_drawn_in_full_newest_first_with_their_reason() {
    let long = format!(
        "Owner confirmed both: {}\nSecond line stays intact.",
        "details ".repeat(35).trim()
    );
    let mut list: Vec<_> = (1..=6).rev().map(decision).collect();
    list[0].text = long.clone();
    list[0].reason = Some("Avoids single-model blind spots.".into());
    let f = Harness::new().settle(&list, 420.0);
    let at = |s: &str| {
        let found = f.texts.iter().find(|(text, ..)| text == s);
        found.unwrap_or_else(|| panic!("{s:?} is not drawn")).1
    };
    // Whole, on several lines, with nothing over it.
    assert!(at(&long).height() > 5.0 * LINE);
    let reason = at("Reason: Avoids single-model blind spots.");
    assert!(reason.top() >= at(&long).bottom() - 1.0);
    assert!(at("D-5").top() > reason.bottom());
    // Not capped at four.
    let tops: Vec<_> = (1..=6).rev().map(|n| at(&format!("D-{n}")).top()).collect();
    assert!(tops.is_sorted(), "{tops:?}");
    // A short list takes its own height.
    let short = Harness::new().settle(&list[3..], 420.0).height;
    assert!((short - 3.0 * ESTIMATE).abs() < 1.0, "{short}");
}

#[test]
fn a_long_list_scrolls_and_lays_out_only_what_is_in_view() {
    let mut list: Vec<_> = (1..=200).rev().map(decision).collect();
    for d in &mut list {
        d.text = format!("{}. {}", d.event_id, "words ".repeat(40).trim());
    }
    let h = Harness::new();
    let first = h.frame(&list, 420.0, vec![]);
    assert!(first.laid_out <= MEASURED_AHEAD + 12, "{}", first.laid_out);
    let rest = h.settle(&list, 420.0);
    assert!((rest.height - MAX_HEIGHT).abs() < 1.0, "{}", rest.height);
    assert_eq!(h.memory().unwrap().heights.len(), 200);
    assert!(rest.laid_out <= 12, "{} rows at rest", rest.laid_out);
    assert!(rest.texts.iter().all(|(s, ..)| s != "D-1"));

    // Reached with the keyboard, to the oldest one.
    let id = Id::unique(("lead-decisions", "f"));
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(&list, 420.0, vec![]);
    h.frame(&list, 420.0, press(Key::ArrowDown));
    assert_eq!(h.memory().unwrap().offset, STEP);
    h.frame(&list, 420.0, press(Key::End));
    let end = h.settle(&list, 420.0);
    let (_, at, clip) = end.texts.iter().find(|(s, ..)| s == "D-1").unwrap();
    assert!(clip.contains_rect(at.shrink(1.0)), "{at:?} in {clip:?}");
    assert!(end.laid_out <= 12, "{} rows at rest", end.laid_out);
    assert!(h.ctx.memory(|m| m.has_focus(id)));
    h.frame(&list, 420.0, press(Key::Home));
    assert_eq!(h.memory().unwrap().offset, 0.0);

    // Another width measures again, a few rows a frame.
    let narrow = h.frame(&list, 360.0, vec![]);
    assert!(narrow.laid_out <= MEASURED_AHEAD + 12);
}

/// Decisions `1..=n`, newest first, of one to several lines.
fn uneven(n: i64) -> Vec<DecisionItem> {
    let mut list: Vec<_> = (1..=n).rev().map(decision).collect();
    for d in &mut list {
        let words = 3 + (d.event_id as usize % 7) * 9;
        d.text = format!("{}. {}", d.event_id, "words ".repeat(words).trim());
    }
    list
}

#[test]
fn new_decisions_and_another_width_keep_the_readers_place() {
    let h = Harness::new();
    h.settle(&uneven(150), 420.0);
    h.ctx
        .memory_mut(|m| m.request_focus(Id::unique(("lead-decisions", "f"))));
    h.frame(&uneven(150), 420.0, vec![]);
    for _ in 0..12 {
        h.frame(&uneven(150), 420.0, press(Key::PageDown));
    }
    h.frame(&uneven(150), 420.0, press(Key::ArrowDown));
    let (event, into) = h.memory().unwrap().anchor.unwrap();
    assert!((20..140).contains(&event), "{event}");
    let place = |f: &Frame| {
        // Its number may be above the view, its text is not.
        let text = format!("{event}. ");
        let found = f.texts.iter().find(|(s, ..)| s.starts_with(&text));
        found.unwrap_or_else(|| panic!("{text} is gone")).1.top()
    };
    let was = place(&h.settle(&uneven(150), 420.0));
    // In every frame on the way, not only at rest.
    for (n, width) in [(152, 420.0), (152, 600.0), (153, 360.0), (153, 420.0)] {
        for frame in 0..20 {
            let now = place(&h.frame(&uneven(n), width, vec![]));
            assert!((now - was).abs() < 1.0, "{n} {width} {frame}: {was} {now}");
        }
    }
    let (same, still) = h.memory().unwrap().anchor.unwrap();
    assert!(same == event && (still - into).abs() < 1.0);

    // At the end too, where the list has only just grown.
    h.frame(&uneven(153), 420.0, press(Key::End));
    let last = |f: &Frame| {
        let found = f.texts.iter().find(|(s, ..)| s == "D-1");
        found.expect("D-1 is gone").1.top()
    };
    let was = last(&h.settle(&uneven(153), 420.0));
    for _ in 0..20 {
        let now = last(&h.frame(&uneven(156), 420.0, vec![]));
        assert!((now - was).abs() < 1.0, "{was} {now}");
    }

    // At the very top the new ones show.
    h.frame(&uneven(156), 420.0, press(Key::Home));
    let top = h.settle(&uneven(158), 420.0);
    assert_eq!(h.memory().unwrap().offset, 0.0);
    assert!(top.texts.iter().any(|(s, ..)| s == "D-158"));
}

#[test]
fn a_click_gives_the_list_the_keys_and_end_reaches_an_unmeasured_end() {
    let list = uneven(200);
    let h = Harness::new();
    let first = h.frame(&list, 420.0, vec![]);
    let at = first.texts.iter().find(|(s, ..)| s == "D-199").unwrap();
    let at = at.1.center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(&list, 420.0, vec![egui::Event::PointerMoved(at)]);
    h.frame(&list, 420.0, vec![button(true)]);
    h.frame(&list, 420.0, vec![button(false)]);
    assert!(h.memory().unwrap().heights.len() < 200);
    h.frame(&list, 420.0, press(Key::End));
    let end = h.settle(&list, 420.0);
    let (_, at, clip) = end.texts.iter().find(|(s, ..)| s == "D-1").unwrap();
    assert!(clip.contains_rect(at.shrink(1.0)), "{at:?} in {clip:?}");
}
