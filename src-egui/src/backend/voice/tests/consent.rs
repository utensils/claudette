//! "Set up permissions" on the Plugins page, driven headless against the fake
//! engine: only its click may ask for permission.

use egui::{Event, PointerButton, Pos2, Rect, vec2};

use super::*;
use crate::state::Action;

/// Runs what the UI queued, as `dispatch` would, on the fake engine.
fn serve(fake: &Fake, s: &mut AppState) {
    for action in std::mem::take(&mut s.actions) {
        if let Action::Voice(action) = action {
            crate::backend::voice::apply(s, action);
        }
    }
    for command in std::mem::take(&mut s.outbox) {
        let update = match command {
            Command::Voice(VoiceCmd::Status) => VoiceUpdate::Status(fake.availability()),
            Command::Voice(VoiceCmd::Prepare) => VoiceUpdate::Prepared(engine::set_up(fake)),
            Command::Voice(other) => panic!("unexpected {other:?}"),
            _ => continue,
        };
        crate::backend::voice::apply_update(s, update);
    }
}

struct Page {
    ctx: egui::Context,
    themes: crate::theme::ThemeRegistry,
}

impl Page {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        Self {
            ctx,
            themes: crate::theme::ThemeRegistry::load(),
        }
    }

    /// One frame of Settings › Plugins; where `label` is, if drawn.
    fn frame(&self, s: &mut AppState, events: Vec<Event>, label: &str) -> Option<Rect> {
        let tokens = self.themes.get(crate::theme::DEFAULT_DARK);
        let cx = crate::views::Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &self.themes,
            appearance: &Default::default(),
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 900.))),
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| {
            crate::views::settings::sections::system::show(ui, s, &cx, "plugins");
        });
        out.textures_delta.clear();
        out.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(g) if g.galley.text() == label => {
                Some(g.galley.rect.translate(g.pos.to_vec2()))
            }
            _ => None,
        })
    }

    fn click(&self, s: &mut AppState, at: Pos2) {
        self.frame(s, vec![Event::PointerMoved(at)], "");
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(s, vec![event], "");
        }
    }
}

fn text(key: &'static str) -> &'static str {
    crate::i18n::t("settings", key)
}

/// The Plugins page with System dictation's details open.
fn state() -> AppState {
    let mut s = AppState::default();
    let plugins = &mut s.settings_ui.system.plugins;
    plugins.lua = Some(Ok(Vec::new()));
    plugins.expanded.insert(super::super::SYSTEM_ID.into());
    s
}

#[test]
fn set_up_permissions_asks_once_per_click_and_never_on_opening_the_page() {
    let fake = Fake::new(
        Availability::NeedsPermission("Needs Microphone permission".into()),
        Availability::Ready,
    );
    let (page, mut s) = (Page::new(), state());
    serve(&fake, &mut s);
    assert_eq!(fake.counts(), (0, 0, 0, 0), "launch called the engine");

    // Opening reads the authorization once and asks for nothing.
    let label = text("plugins_voice_setup_permissions");
    for _ in 0..5 {
        page.frame(&mut s, vec![], label);
        serve(&fake, &mut s);
    }
    let at = page.frame(&mut s, vec![], label).expect("the button");
    page.frame(&mut s, vec![Event::PointerMoved(at.center())], label);
    serve(&fake, &mut s);
    assert_eq!(fake.counts(), (1, 0, 0, 0), "opening the page asked");

    // The click is what asks. Until it is answered the button is off.
    page.click(&mut s, at.center());
    for action in std::mem::take(&mut s.actions) {
        if let Action::Voice(action) = action {
            crate::backend::voice::apply(&mut s, action);
        }
    }
    assert!(s.voice.preparing);
    let waiting = text("plugins_voice_preparing");
    let at = page.frame(&mut s, vec![], waiting).expect("preparing");
    page.click(&mut s, at.center());
    assert!(s.actions.is_empty(), "a second prompt was queued");
    serve(&fake, &mut s);
    assert_eq!(fake.counts(), (2, 1, 0, 0), "one prompt, no recording");

    // Granted: nothing left to set up.
    assert!(!s.voice.preparing);
    assert_eq!(s.voice.availability, Some(Availability::Ready));
    assert_eq!(page.frame(&mut s, vec![], label), None);
}

#[test]
fn set_up_permissions_is_offered_only_while_unasked_and_enabled() {
    let label = text("plugins_voice_setup_permissions");
    let page = Page::new();
    for status in [
        None,
        Some(Availability::Ready),
        Some(Availability::Unavailable(
            "Microphone access is off.".into(),
        )),
    ] {
        let mut s = state();
        s.voice.availability = status;
        assert_eq!(page.frame(&mut s, vec![], label), None);
    }
    let mut s = state();
    s.voice.availability = Some(Availability::NeedsPermission("ask".into()));
    s.settings
        .insert(PLATFORM_ENABLED_KEY.into(), "false".into());
    assert_eq!(page.frame(&mut s, vec![], label), None);
}

#[test]
fn set_up_never_asks_when_the_answer_is_known() {
    for known in [
        Availability::Ready,
        Availability::Unavailable("Microphone access is off.".into()),
    ] {
        let fake = Fake::new(known.clone(), Availability::Ready);
        assert_eq!(engine::set_up(&fake), known);
        assert_eq!(fake.counts(), (1, 0, 0, 0));
    }
}
