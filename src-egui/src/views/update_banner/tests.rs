use super::*;
use crate::backend::updater::{self, manifest::Offer};
use crate::theme::{DEFAULT_DARK, ThemeRegistry};
use egui::{Event, Pos2, Rect, vec2};

fn offer(stageable: bool) -> Box<Offer> {
    Box::new(Offer {
        version: "0.31.0-dev.0123456789".into(),
        stageable,
        notes: None,
        pub_date: None,
        platform_key: String::new(),
        url: String::new(),
        signature: String::new(),
        sha256: None,
    })
}

fn label(out: &egui::FullOutput, name: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(g) if g.galley.text() == name => {
                let r = g.galley.rect.translate(g.pos.to_vec2());
                assert!(
                    shape.clip_rect.expand(1.).contains_rect(r),
                    "clipped {name} {r:?}, clip {:?}",
                    shape.clip_rect
                );
                Some(r)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("sidebar is missing {name}"))
}

#[test]
fn update_actions_stay_in_the_sidebar_above_the_footer_and_dismiss() {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    let themes = ThemeRegistry::load();
    let tokens = themes.get(DEFAULT_DARK);
    ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
    let cx = crate::views::Cx {
        t: &tokens,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: true,
            left_sidebar_open: true,
            zoom: 1.,
        },
        themes: &themes,
        appearance: &Default::default(),
        db_path: std::path::Path::new(""),
        version: "test",
    };
    let mut s = AppState::default();
    let frame = |s: &mut AppState, w: f32, h: f32, events: Vec<Event>| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))),
                events,
                ..Default::default()
            },
            |ui| crate::views::sidebar::show(ui, s, &cx),
        );
        out.textures_delta.clear();
        out
    };
    s.updater.phase = Phase::Failed {
        error: "Could not retrieve the requested release. ".repeat(30),
        download: true,
    };
    let out = frame(&mut s, 150., 359., vec![]);
    for key in ["update_try_again", "update_view_release", "update_dismiss"] {
        label(&out, t("common", key));
    }
    s.updater.phase = Phase::Downloading {
        offer: offer(true),
        done: 64,
        total: Some(100),
    };
    label(&frame(&mut s, 150., 359., vec![]), "64%");
    let mut last = Pos2::ZERO;
    for (w, h, stageable) in [(293., 850., true), (150., 359., false), (293., 850., false)] {
        s.updater.phase = Phase::Available(offer(stageable));
        frame(&mut s, w, h, vec![]);
        let out = frame(&mut s, w, h, vec![]);
        let view = label(&out, t("common", "update_view_release"));
        let dismiss = label(&out, t("common", "update_dismiss"));
        assert!(!view.intersects(dismiss));
        let footer = if w == 150. { 72. } else { 40. };
        for r in [view, dismiss] {
            assert!(r.bottom() < h - footer && r.top() > h - footer - 148.);
            assert!(r.left() >= 12. && r.right() <= w - 12.);
        }
        if stageable && cfg!(target_os = "macos") {
            label(&out, t("common", "update_install_now"));
            label(&out, t("common", "update_when_idle"));
        } else if stageable {
            label(&out, "Download & verify");
        }
        last = dismiss.center();
    }
    let pointer = |pressed| Event::PointerButton {
        pos: last,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(
        &mut s,
        293.,
        850.,
        vec![Event::PointerMoved(last), pointer(true)],
    );
    frame(&mut s, 293., 850., vec![pointer(false)]);
    assert!(matches!(
        s.actions.last(),
        Some(Action::Updater(UpdaterAction::Dismiss))
    ));
    updater::apply(&mut s, UpdaterAction::Dismiss);
    let out = frame(&mut s, 293., 850., vec![]);
    assert!(!out.shapes.iter().any(
        |s| matches!(&s.shape,egui::Shape::Text(g) if g.galley.text()==t("common","update_dismiss"))
    ));
}
