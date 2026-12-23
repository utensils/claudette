//! Turn rollback. Changing files requires a
//! separate, explicit checkbox for each confirmation.
use crate::{
    backend::Command,
    i18n::t,
    state::AppState,
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, sans},
    },
    ui::{
        modal::{button, frame},
        primitives::{label, radius, text},
    },
};
use egui::{Context, Frame, Id, Margin, RichText, ScrollArea, vec2};

// Keep the entire wrapped label clickable.
fn checkbox(ui: &mut egui::Ui, t: &ThemeTokens, on: bool, label: &str, enabled: bool) -> bool {
    use egui::{CursorIcon, Rect, Sense, Stroke, StrokeKind, pos2};
    let c = &t.c;
    let width = ui.available_width();
    let fg = if enabled { c.text_muted } else { c.text_faint };
    let g = ui.painter().layout(
        label.into(),
        sans(13., Weight::Regular),
        fg,
        (width - 20.).max(1.),
    );
    let size = vec2((20. + g.size().x).min(width), 20f32.max(g.size().y));
    let (row, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let r = Rect::from_center_size(pos2(row.left() + 6., row.center().y), vec2(12., 12.));
    let edge = if on || response.hovered() {
        c.text_primary
    } else {
        c.text_dim
    };
    ui.painter().rect(
        r,
        3.,
        if on { c.text_primary } else { c.app_bg },
        Stroke::new(1., edge),
        StrokeKind::Inside,
    );
    if on {
        crate::ui::icons::paint(ui.painter(), r.shrink(1.), "check", c.app_bg);
    }
    if response.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), r.expand(2.), 4., t);
    }
    ui.painter().galley(
        pos2(r.right() + 8., row.center().y - g.size().y / 2.),
        g,
        fg,
    );
    enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub fn show(ctx: &Context, theme: &ThemeTokens, s: &mut AppState) {
    if let Some(cs) = s.agents.restored_draft.take()
        && s.selected_workspace
            .as_deref()
            .and_then(|ws| s.active_session_id(ws))
            == Some(cs.as_str())
        && let Some(composer) = s.composers.get(&cs)
    {
        super::composer::focus_end(ctx, &cs, &composer.text);
    }
    let Some(d) = s.agents.rollback.as_mut() else {
        return;
    };
    let mut cancel = false;
    let mut submit = false;
    let c = &theme.c;
    let active = !d.saving;
    let replace = s
        .composers
        .get(&d.request.session_id)
        .is_some_and(|draft| !draft.text.trim().is_empty() || !draft.attachments.is_empty());
    let modal = crate::ui::modal::new(Id::unique("rollback-turn"))
        .backdrop_color(c.overlay_bg_heavy)
        .frame(frame(theme))
        .show(ctx, |ui| {
            ui.set_width(378f32.min((ctx.content_rect().width() - 64.).max(180.)));
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            label(
                ui,
                text(t("modals", "rollback_title"), Type::Title, c.text_primary),
            );
            ui.add_space(16.);
            // The floor is the ceiling: held to the room the last frame left,
            // the card would creep to its height over several frames.
            let room = (ctx.content_rect().height() - 160.).max(64.);
            ScrollArea::vertical()
                .min_scrolled_height(room)
                .max_height(room)
                .show(ui, |ui| {
                    Frame::NONE
                        .fill(c.chat_system_bg)
                        .corner_radius(radius(6.))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let warning = if d.request.checkpoint_id.is_none() {
                                "rollback_clear_all"
                            } else {
                                "rollback_to_before"
                            };
                            let caption = |s: &str| {
                                RichText::new(s)
                                    .font(sans(12., Weight::Regular))
                                    .extra_letter_spacing(-0.08)
                                    .line_height(Some(18.6))
                                    .color(c.text_muted)
                            };
                            ui.add(egui::Label::new(caption(t("modals", warning))).wrap());
                            if !d.preview.is_empty() {
                                ui.add_space(8.);
                                ui.add(
                                    egui::Label::new(
                                        caption(&format!("“{}”", d.preview))
                                            .color(c.text_dim)
                                            .italics(),
                                    )
                                    .wrap(),
                                );
                            }
                            if replace {
                                ui.add_space(8.);
                                ui.add(
                                    egui::Label::new(caption(
                                        "The original prompt will replace the current draft.",
                                    ))
                                    .wrap(),
                                );
                            }
                        });
                    if let Some(e) = d.error.as_ref() {
                        ui.add_space(4.);
                        ui.add(egui::Label::new(text(e, Type::Caption, c.accent_error)).wrap());
                    }
                });
            if d.has_files {
                ui.add_space(12.);
                if checkbox(
                    ui,
                    theme,
                    d.request.restore_files,
                    t("modals", "rollback_restore_files"),
                    active,
                ) {
                    d.request.restore_files = !d.request.restore_files;
                }
            }
            ui.add_space(16.);
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                let key = if active {
                    "rollback_confirm"
                } else {
                    "rollback_rolling_back"
                };
                cancel = button(ui, theme, t("common", "cancel"), false, active).clicked();
                submit = button(ui, theme, t("modals", key), true, active).clicked();
            });
        });
    if !active {
        return;
    }
    if cancel || modal.should_close() {
        s.agents.rollback = None;
    } else if submit {
        d.saving = true;
        d.error = None;
        let req = d.request.clone();
        s.send(Command::RollbackTurn(req));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::rollback::turn::Request;
    use crate::chat_state::history::Dialog;
    use egui::{Pos2, Rect};

    #[test]
    fn long_prompt_and_error_still_leave_room_for_confirmation_and_cancel() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        ctx.global_style_mut(|style| crate::theme::visuals::apply(style, &theme));
        let mut s = AppState::default();
        s.composer("cs").text = "unsent".into();
        s.agents.rollback = Some(Dialog {
            request: Request {
                workspace_id: "w".into(),
                session_id: "cs".into(),
                prompt_id: "u".into(),
                last_id: "a".into(),
                checkpoint_id: Some("cp".into()),
                restore_files: false,
            },
            has_files: true,
            preview: "line\n".repeat(20),
            saving: false,
            error: Some("Something happened while restoring this message. ".repeat(11)),
        });
        for size in [vec2(1290., 810.), vec2(468., 312.), vec2(620., 430.)] {
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            for _ in 0..4 {
                let mut frame = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| show(ui.ctx(), &theme, &mut s),
                );
                frame.textures_delta.clear();
            }
            let rect = ctx
                .memory(|m| m.area_rect(Id::unique("rollback-turn")))
                .unwrap();
            assert!(
                screen.expand(0.5).contains_rect(rect),
                "{screen:?} vs {rect:?}"
            );
            assert!(!s.agents.rollback.as_ref().unwrap().request.restore_files);
            assert!(s.outbox.is_empty());
        }
    }
}
