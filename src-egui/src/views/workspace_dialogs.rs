//! Shared layout for the two creation prompts.
//! The narrow card is 420px and the wide one 640px.

use egui::text::{LayoutJob, TextFormat};
use egui::{Context, Frame, Id, Margin, ScrollArea, Stroke, Ui, vec2};

use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, text_font};

pub(super) fn modal(
    ctx: &Context,
    t: &ThemeTokens,
    id: Id,
    title: &str,
    width: f32,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let screen = ctx.content_rect().size();
    crate::ui::modal::new(id)
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(
            Frame::NONE
                .fill(t.c.app_bg)
                .stroke(Stroke::new(1.0, t.c.sidebar_border))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui())
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 16,
                    bottom: 20,
                }),
        )
        .show(ctx, |ui| {
            ui.set_width((width.min(screen.x * 0.92) - 42.0).max(100.0));
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            // Let the card grow when validation inserts rows. The default
            // Area height is the previous frame's, which would clip actions.
            let max_height = (screen.y * 0.8 - 38.0).max(100.0);
            ScrollArea::vertical()
                .min_scrolled_height(max_height)
                .max_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            text_font(title, sans(16.0, Weight::SemiBold), t.c.text_primary)
                                .line_height(Some(23.0)),
                        )
                        .wrap(),
                    );
                    ui.add_space(16.0);
                    add(ui);
                });
        })
        .should_close()
}

/// The "always run these for this repo" checkbox under a script review.
pub(super) fn remember(ui: &mut Ui, t: &ThemeTokens, on: &mut bool, label: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().icon_width = 12.0;
        ui.spacing_mut().icon_width_inner = 8.0;
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.bg_stroke = Stroke::new(1.5, t.c.text_dim);
        widgets.hovered.bg_stroke = Stroke::new(1.5, t.c.text_muted);
        if *on {
            for state in [&mut widgets.inactive, &mut widgets.hovered] {
                state.bg_fill = t.c.accent_primary;
                state.fg_stroke = Stroke::new(1.5, t.c.on_accent);
                state.bg_stroke = Stroke::NONE;
            }
        }
        ui.spacing_mut().icon_spacing = 8.0;
        ui.spacing_mut().interact_size.y = 20.0;
        ui.checkbox(
            on,
            text_font(label, sans(13.0, Weight::Regular), t.c.text_muted),
        );
    });
}

/// The label and the boxed, selectable script.
pub(super) fn script_preview(ui: &mut Ui, t: &ThemeTokens, label: &str, script: &str) {
    ui.label(text_font(label, sans(12.0, Weight::Regular), t.c.text_muted).line_height(Some(18.6)));
    ui.add_space(4.0);
    Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .max_height(182.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            text_font(script, mono(12.0, Weight::Regular), t.c.text_primary)
                                .line_height(Some(18.0)),
                        )
                        .wrap()
                        .selectable(true),
                    );
                });
        });
    ui.add_space(12.0);
}

pub(super) fn warning(ui: &mut Ui, t: &ThemeTokens, warning: &str) {
    Frame::NONE
        .fill(t.c.chat_system_bg)
        .corner_radius(radius(6.0))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut job = LayoutJob::default();
            for span in warning.split("<strong>") {
                let (bold, rest) = span.split_once("</strong>").unwrap_or(("", span));
                for (value, weight) in [(bold, Weight::Bold), (rest, Weight::Regular)] {
                    job.append(
                        value,
                        0.0,
                        TextFormat {
                            font_id: sans(12.0, weight),
                            color: t.c.text_muted,
                            line_height: Some(18.6),
                            ..Default::default()
                        },
                    );
                }
            }
            ui.add(egui::Label::new(job).wrap());
        });
    ui.add_space(12.0);
}

/// 34pt high; focus adds the app-wide ring of
/// plus the focus ring.
pub(super) fn input(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut String,
    hint: &str,
    id: Id,
    width: f32,
) -> egui::Response {
    let font = || sans(13.0, Weight::Regular);
    let focused = ui.memory(|m| m.has_focus(id));
    let border = if focused { t.c.text_dim } else { t.c.divider };
    let field = Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(radius(6.0))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.add(
                egui::TextEdit::singleline(value)
                    .id(id)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(width - 26.0)
                    .font(font())
                    .text_color(t.c.text_primary)
                    .hint_text(text_font(hint, font(), t.c.text_dim)),
            )
        });
    if focused {
        focus_ring(ui, t, field.response.rect);
    }
    field.inner
}

/// `box-shadow: 0 0 0 2px` around a focused field.
pub(super) fn focus_ring(ui: &Ui, t: &ThemeTokens, field: egui::Rect) {
    let ring = Stroke::new(2.0, t.c.accent_primary.gamma_multiply(0.5));
    let side = egui::StrokeKind::Outside;
    ui.painter().rect_stroke(field, radius(6.0), ring, side);
}

pub(super) fn action(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    primary: bool,
    enabled: bool,
) -> bool {
    let fill = if primary {
        t.c.accent_bg
    } else {
        t.c.selected_bg
    };
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(17.0, 6.0);
        ui.visuals_mut().widgets.hovered.weak_bg_fill = t.c.hover_bg;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = fill;
        let resp = ui.add_enabled(
            enabled,
            egui::Button::new(text_font(
                label,
                sans(13.0, Weight::Regular),
                t.c.text_primary,
            ))
            .min_size(vec2(0.0, 30.0))
            .stroke(Stroke::new(1.0, t.c.divider))
            .corner_radius(radius(6.0)),
        );
        if resp.has_focus() {
            crate::ui::primitives::paint_focus_ring(ui.painter(), resp.rect, 6.0, t);
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    })
    .inner
}

pub fn review(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(review) = s.setup.reviews.front() else {
        return;
    };
    let mut choice = None;
    let dismissed = modal(
        ctx,
        t,
        Id::unique(("review-setup", &review.session_id)),
        tr("modals", "setup_script_title"),
        420.0,
        |ui| {
            let source = if review.setup.source() == "repo" {
                ".claudette.json"
            } else {
                tr("modals", "setup_script_source_repo_settings")
            };
            warning(
                ui,
                t,
                &tf("modals", "setup_script_warning", &[("source", &source)]),
            );
            let label = tr("modals", "setup_script_label");
            script_preview(ui, t, label, review.setup.script());
            remember(
                ui,
                t,
                &mut s.setup.remember,
                tr("modals", "setup_script_always_run"),
            );
            ui.add_space(16.0);
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if action(ui, t, tr("common", "skip"), false, true) {
                    choice = Some(false);
                }
                if action(ui, t, tr("modals", "setup_script_confirm"), true, true) {
                    choice = Some(true);
                }
            });
        },
    );
    // A background click or Escape never consents to execution.
    if dismissed || choice.is_some() {
        crate::setup_state::respond(s, !dismissed && choice == Some(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focused_action_button_draws_the_focus_ring() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let ringed = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                action(ui, &t, "Skip", false, true);
            });
            out.textures_delta.clear();
            out.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == t.c.focus_ring),
            )
        };
        assert!(!ringed(vec![]));
        ringed(vec![egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(ringed(vec![]));
    }
}
