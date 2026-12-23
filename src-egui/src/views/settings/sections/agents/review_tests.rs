use egui::{Pos2, RawInput, Rect, vec2};

use super::{own_prompt, show};
use crate::backend::review::ReviewSettingsInfo;
use crate::state::AppState;
use crate::state::tests_support::repository;
use crate::theme::{DEFAULT_LIGHT, ThemeRegistry};
use crate::views::Cx;

#[test]
fn blank_or_the_fallback_is_no_prompt_of_my_own() {
    assert_eq!(own_prompt("  ", "base"), None);
    assert_eq!(own_prompt(" base\n", "base"), None);
    assert_eq!(own_prompt("mine ", "base").as_deref(), Some("mine "));
}

fn texts(s: &mut AppState) -> Vec<String> {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    let themes = ThemeRegistry::load();
    let tokens = themes.get(DEFAULT_LIGHT);
    let appearance = Default::default();
    let cx = Cx {
        t: &tokens,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: false,
            left_sidebar_open: true,
            zoom: 1.0,
        },
        themes: &themes,
        appearance: &appearance,
        db_path: std::path::Path::new(""),
        version: "test",
    };
    let input = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 1400.0))),
        ..Default::default()
    };
    let mut out = Vec::new();
    for _ in 0..2 {
        let mut frame = ctx.run_ui(input(), |ui| show(ui, s, &cx, "r"));
        frame.textures_delta.clear();
        out = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect();
    }
    out
}

#[test]
fn the_section_shows_the_prompt_its_source_and_a_failed_load() {
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.reviews
        .settings
        .insert("r".into(), Err("no database".into()));
    let shown = texts(&mut s);
    assert!(shown.iter().any(|t| t == "no database"), "{shown:?}");

    let dir = tempfile::tempdir().expect("temp dir");
    let db = claudette::db::Database::open(&dir.path().join("db")).expect("database");
    db.insert_repository(&repository("r")).expect("repository");
    let settings = claudette::pr_review::settings::review_settings(&db, "r").expect("settings");
    s.reviews.settings.insert(
        "r".into(),
        Ok(Box::new(ReviewSettingsInfo {
            settings,
            model_issue: None,
        })),
    );
    let shown = texts(&mut s);
    for key in [
        "repo_review_title",
        "repo_review_prompt_source_default",
        "repo_review_permission_review",
    ] {
        let wanted = crate::i18n::t("settings", key);
        assert!(shown.iter().any(|t| t == wanted), "{key}: {shown:?}");
    }
}

/// The form over a stored prompt of my own, drawn frame after frame.
struct Form {
    ctx: egui::Context,
    s: AppState,
    db: claudette::db::Database,
    _dir: tempfile::TempDir,
}

impl Form {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = claudette::db::Database::open(&dir.path().join("db")).expect("database");
        db.insert_repository(&repository("r")).expect("repository");
        claudette::pr_review::settings::set_review_prompt(&db, "r", Some("mine")).expect("save");
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        ctx.enable_accesskit();
        let mut s = AppState::default();
        s.repos.push(repository("r"));
        let mut form = Self {
            ctx,
            s,
            db,
            _dir: dir,
        };
        form.stored();
        form
    }

    /// Put what the database holds in front of the form.
    fn stored(&mut self) {
        let settings =
            claudette::pr_review::settings::review_settings(&self.db, "r").expect("settings");
        self.s.reviews.settings.insert(
            "r".into(),
            Ok(Box::new(ReviewSettingsInfo {
                settings,
                model_issue: None,
            })),
        );
    }

    fn draw(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let themes = ThemeRegistry::load();
        let tokens = themes.get(DEFAULT_LIGHT);
        let appearance = Default::default();
        let cx = Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.0,
            },
            themes: &themes,
            appearance: &appearance,
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 1400.0))),
            events,
            ..Default::default()
        };
        let s = &mut self.s;
        let mut frame = self.ctx.run_ui(input, |ui| show(ui, s, &cx, "r"));
        frame.textures_delta.clear();
        frame
    }

    fn click(&mut self, name: &str) {
        self.draw(Vec::new());
        let update = self.draw(Vec::new()).platform_output.accesskit_update;
        let bounds = update
            .expect("a tree")
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(name))
            .and_then(|(_, n)| n.bounds())
            .expect("the control");
        let at = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.draw(vec![egui::Event::PointerMoved(at)]);
        self.draw(vec![button(true)]);
        self.draw(vec![button(false)]);
        self.draw(Vec::new());
    }
}

#[test]
fn the_prompt_and_the_model_have_names() {
    let mut form = Form::new();
    form.draw(Vec::new());
    let out = form.draw(Vec::new());
    let update = out.platform_output.accesskit_update.expect("a tree");
    for key in ["repo_review_prompt", "repo_review_model"] {
        let name = crate::i18n::t("settings", key);
        let named = update
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some(name) && n.role() != egui::accesskit::Role::Label);
        assert!(named, "{key}");
    }
}

#[test]
fn typing_while_a_reset_is_on_its_way_is_kept_and_saved() {
    let mut form = Form::new();
    form.click(crate::i18n::t("settings", "repo_review_reset_default"));
    assert_eq!(form.s.outbox.len(), 1, "the reset");
    form.draw(vec![egui::Event::Text("new words".into())]);
    // The reset lands.
    claudette::pr_review::settings::set_review_prompt(&form.db, "r", None).expect("reset");
    form.stored();
    let info = form.s.reviews.settings["r"].clone().expect("stored");
    crate::review_state::apply_review(
        &mut form.s,
        crate::backend::review::ReviewUpdate::Settings {
            repo_id: "r".into(),
            write: true,
            generation: 0,
            result: Ok(info),
        },
    );
    form.draw(Vec::new());
    let draft = form.s.settings_ui.agents.repo.review.draft.clone();
    assert!(
        draft.as_ref().is_some_and(|d| d.contains("new words")),
        "{draft:?} {:?}",
        form.ctx.memory(|m| m.focused())
    );
    // Leaving the box saves it.
    super::save(&mut form.s, "r");
    let saved = form.s.outbox.last();
    assert!(
        matches!(
            saved,
            Some(crate::backend::Command::Review(
                crate::backend::review::ReviewCmd::SetPrompt { prompt: Some(p), .. }
            )) if p.contains("new words")
        ),
        "{saved:?}"
    );
}

#[test]
fn a_reset_that_lands_shows_the_fallback() {
    let mut form = Form::new();
    form.click(crate::i18n::t("settings", "repo_review_reset_default"));
    claudette::pr_review::settings::set_review_prompt(&form.db, "r", None).expect("reset");
    form.stored();
    form.s.reviews.settings_writes.clear();
    form.draw(Vec::new());
    let review = &form.s.settings_ui.agents.repo.review;
    assert!(review.draft.is_none() && review.resetting.is_none());
}

#[test]
fn a_reset_that_fails_keeps_what_was_typed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = claudette::db::Database::open(&dir.path().join("db")).expect("database");
    db.insert_repository(&repository("r")).expect("repository");
    claudette::pr_review::settings::set_review_prompt(&db, "r", Some("mine")).expect("save");
    let info = ReviewSettingsInfo {
        settings: claudette::pr_review::settings::review_settings(&db, "r").expect("settings"),
        model_issue: None,
    };
    let mut s = AppState::default();
    let form = &mut s.settings_ui.agents.repo.review;
    form.draft = Some("typed since".into());
    form.resetting = Some(form.draft.clone());
    // The write failed: what is stored is still my own prompt.
    assert!(super::acknowledge(&mut s, "r", &info));
    let form = &s.settings_ui.agents.repo.review;
    assert_eq!(form.draft.as_deref(), Some("typed since"));
    assert!(form.resetting.is_none());
}
