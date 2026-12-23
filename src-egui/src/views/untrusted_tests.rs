use egui::{Pos2, RawInput, Rect, vec2};

use super::banner;
use crate::backend::Command;
use crate::backend::code_trust::TrustCmd;
use crate::state::AppState;
use crate::state::tests_support::{repository, workspace};
use crate::theme::{DEFAULT_LIGHT, ThemeRegistry};

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    ctx
}

fn texts(ctx: &egui::Context, s: &mut AppState) -> Vec<String> {
    let tokens = ThemeRegistry::load().get(DEFAULT_LIGHT);
    let input = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
        ..Default::default()
    };
    let mut out = Vec::new();
    for _ in 0..2 {
        let mut frame = ctx.run_ui(input(), |ui| banner(ui, s, &tokens));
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
fn only_an_untrusted_workspace_gets_the_banner_and_it_names_the_commit() {
    let ctx = context();
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.workspaces.push(workspace("w"));
    s.selected_workspace = Some("w".into());
    assert!(texts(&ctx, &mut s).is_empty());

    s.workspaces[0].code_trust = claudette::model::CodeTrust::Untrusted;
    let allow = crate::i18n::t("chat", "untrusted_code_allow");
    assert!(texts(&ctx, &mut s).iter().any(|t| t == allow));
    let asked = s
        .outbox
        .iter()
        .filter(|c| matches!(c, Command::Trust(TrustCmd::LoadHead { .. })))
        .count();
    assert_eq!(asked, 1, "the commit is asked for once");

    s.reviews
        .heads
        .insert("w".into(), Ok("abcdef0123456".into()));
    let shown = texts(&ctx, &mut s);
    assert!(shown.iter().any(|t| t.contains("abcdef0")), "{shown:?}");
}

#[test]
fn a_failed_lookup_is_tried_again_on_coming_back() {
    let ctx = context();
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.workspaces.push(workspace("w"));
    s.workspaces[0].code_trust = claudette::model::CodeTrust::Untrusted;
    s.selected_workspace = Some("w".into());
    texts(&ctx, &mut s);
    s.reviews.head_asked = None;
    s.reviews.heads.insert("w".into(), Err("gone".into()));
    s.outbox.clear();
    texts(&ctx, &mut s);
    assert!(s.outbox.is_empty(), "not on every frame");
    // Away from the workspace and back.
    s.selected_workspace = None;
    texts(&ctx, &mut s);
    s.selected_workspace = Some("w".into());
    texts(&ctx, &mut s);
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::Trust(TrustCmd::LoadHead { .. })]
    ));
}
