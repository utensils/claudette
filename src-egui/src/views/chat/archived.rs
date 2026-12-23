//! An archived checkout may no longer exist. Keep the conversation and
//! search available, with a single way back to an editable workspace.

use super::{Cx, tabs, transcript};
use crate::i18n::t;
use crate::state::{Action, AppState};
use crate::theme::fonts::Type;
use crate::ui::primitives::{Button, text};
use egui::{Align, Layout, Stroke, Ui, vec2};

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, ws: &str) {
    let theme = cx.t;
    if s.active_session_id(ws).is_some() {
        tabs::show(ui, s, cx, ws);
    }
    let width = ui.available_width();
    let row = ui.allocate_ui_with_layout(
        vec2(width, 42.),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add_space(12.);
            if Button::new(t("sidebar", "restore_workspace"))
                .small()
                .icon("undo")
                .enabled(!s.ws_ops.in_flight(ws))
                .max_width((width - 24.).max(40.))
                .show(ui, theme)
                .clicked()
            {
                s.act(Action::RestoreWorkspace(ws.into()));
            }
            if ui.available_width() > 50. {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add_space(12.);
                    ui.add(
                        egui::Label::new(text(
                            t("sidebar", "status_archived"),
                            Type::BodyStrong,
                            theme.c.text_muted,
                        ))
                        .truncate(),
                    );
                });
            }
        },
    );
    let rect = row.response.rect;
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1., theme.c.divider),
    );
    if let Some(cs) = s.active_session_id(ws).map(str::to_string) {
        transcript::show(ui, s, cx, ws, &cs);
        transcript::gallery::overlays(ui.ctx(), s, cx, &cs);
    } else if s.recent_sessions.contains_key(ws) {
        super::empty_state(ui, theme, t("common", "dashboard_no_messages"));
    } else {
        ui.vertical_centered(|ui| {
            ui.add_space(24.);
            ui.spinner();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{session, workspace};

    #[test]
    fn archived_chat_has_a_visible_restore_action_without_the_saved_draft() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let tokens = themes.get(crate::theme::DEFAULT_DARK);
        ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
        let cx = Cx {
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
        let mut w = workspace("w");
        w.status = claudette::model::WorkspaceStatus::Archived;
        w.worktree_path = None;
        s.workspaces.push(w);
        s.sessions.insert("w".into(), vec![session("chat", "w")]);
        s.active_session.insert("w".into(), "chat".into());
        s.transcripts.entry("chat".into()).or_default().loaded = true;
        s.composer("chat").text = "Unsent draft".into();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(250., 240.));
        let mut frame = |events| {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    show(ui, &mut s, &cx, "w");
                },
            );
            frame.textures_delta.clear();
            frame
        };
        frame(vec![]);
        let out = frame(vec![]);
        let mut restore = None;
        for shape in out.shapes {
            if let egui::Shape::Text(label) = &shape.shape {
                assert!(!label.galley.text().contains("Unsent draft"));
                if label.galley.text() == t("sidebar", "restore_workspace") {
                    let rect = label.galley.rect.translate(label.pos.to_vec2());
                    assert!(
                        screen.contains_rect(rect)
                            && shape.clip_rect.expand(1.).contains_rect(rect)
                    );
                    restore = Some(rect.center());
                }
            }
        }
        let pos = restore.expect("missing restore button");
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(vec![click(false)]);
        assert!(
            s.actions
                .iter()
                .any(|a| matches!(a,Action::RestoreWorkspace(id) if id=="w"))
        );
    }
}
