use egui::{Event, PointerButton, Pos2};

use super::*;
use crate::theme::{DEFAULT_DARK, ThemeRegistry};

struct Shown {
    texts: Vec<(String, Rect)>,
    names: Vec<String>,
}

impl Shown {
    fn text(&self, want: &str) -> Option<Rect> {
        self.texts.iter().find(|(t, _)| t == want).map(|(_, r)| *r)
    }
}

/// One pass of the rows in a sidebar `width` wide.
fn frame(ctx: &egui::Context, s: &mut AppState, width: f32, events: Vec<Event>) -> Shown {
    let tokens = ThemeRegistry::load().get(DEFAULT_DARK);
    ctx.set_fonts(crate::theme::fonts::definitions());
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 200.))),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| show(ui, s, &tokens));
    out.textures_delta.clear();
    let texts = out.shapes.iter().filter_map(|c| match &c.shape {
        egui::Shape::Text(t) => Some((
            t.galley.text().to_owned(),
            t.galley.rect.translate(t.pos.to_vec2()),
        )),
        _ => None,
    });
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes);
    Shown {
        texts: texts.collect(),
        names: nodes
            .into_iter()
            .flatten()
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .collect(),
    }
}

fn with_documents(total: u64) -> AppState {
    let mut s = AppState::default();
    s.documents.total = total;
    s
}

#[test]
fn title_counts_armed_and_attention() {
    assert_eq!(scheduled_title(&Summary::default()), "Loops and schedules");
    let summary = Summary {
        looping: 2,
        attention: 1,
        ..Default::default()
    };
    assert_eq!(
        scheduled_title(&summary),
        "Loops and schedules — 2 looping · 0 scheduled · 1 need attention"
    );
}

#[test]
fn scheduled_says_the_first_that_applies() {
    let mut summary = Summary {
        looping: 2,
        scheduled: 1,
        running: 1,
        attention: 1,
        ..Default::default()
    };
    let said = |s: &Summary| scheduled_status(s).map(|s| (s.shown, s.words, s.tone));
    let need = "1 needs you".to_string();
    assert_eq!(said(&summary), Some((need.clone(), need, Tone::NeedsYou)));
    summary.attention = 0;
    let running = "Running".to_string();
    assert_eq!(
        said(&summary),
        Some((running.clone(), running, Tone::Running))
    );
    summary.running = 0;
    assert_eq!(
        said(&summary),
        Some(("3".into(), "3 armed".into(), Tone::Count))
    );
    assert_eq!(said(&Summary::default()), None);
}

#[test]
fn documents_count_is_quiet_at_zero_and_capped() {
    assert_eq!(documents_status(0), None);
    assert_eq!(documents_status(1).unwrap().words, "1 document");
    assert_eq!(documents_status(99).unwrap().shown, "99");
    let many = documents_status(100).unwrap();
    assert_eq!(
        (many.shown.as_str(), many.words.as_str()),
        ("99+", "100 documents")
    );
}

#[cfg(not(windows))]
#[test]
fn the_status_drops_out_whole_before_the_label_shrinks() {
    let ctx = egui::Context::default();
    let mut s = with_documents(120);
    let wide = frame(&ctx, &mut s, 240., vec![]);
    for name in ["Dashboard", "Documents", "Scheduled", "99+"] {
        let r = wide.text(name).unwrap_or_else(|| panic!("no {name}"));
        assert!(r.left() >= 0. && r.right() <= 240., "{name} at {r:?}");
    }
    assert!(wide.names.contains(&"Documents, 120 documents".into()));

    let narrow = frame(&ctx, &mut s, 118., vec![]);
    assert!(narrow.text("99+").is_none());
    assert!(narrow.text("Documents").is_some(), "{:?}", narrow.texts);
    assert!(narrow.names.contains(&"Documents, 120 documents".into()));
}

#[test]
fn the_dashboard_row_opens_the_global_dashboard() {
    let ctx = egui::Context::default();
    let mut s = AppState::default();
    let at = frame(&ctx, &mut s, 240., vec![])
        .text("Dashboard")
        .unwrap()
        .center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(&ctx, &mut s, 240., vec![Event::PointerMoved(at)]);
    frame(&ctx, &mut s, 240., vec![button(true)]);
    frame(&ctx, &mut s, 240., vec![button(false)]);
    assert!(matches!(s.actions.as_slice(), [Action::OpenDashboard]));
}
