//! Shared disclosure and independent Copy button for both transcript banners.

use crate::i18n::t as tr;
use crate::setup_state::{Banner, Status};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::{
    icons,
    primitives::{paint_focus_ring, radius},
};
use egui::{Frame, Id, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::time::{Duration, Instant};

pub(super) enum Source<'a> {
    Setup(&'a Banner),
    Invocation(&'a str),
}

// Expansion in a short, bottom-pinned chat can move its header above
// the viewport. The command is the first row, so place it once at the top.
pub(super) fn take_reveal(ui: &Ui, cs: &str) -> bool {
    ui.data_mut(|d| d.remove_temp::<bool>(Id::unique(("reveal-invocation", cs))))
        .unwrap_or(false)
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    cs: &str,
    summary: &str,
    source: Source,
    body: impl FnOnce(&mut Ui),
) {
    let (toggle, text_to_copy, failed, running, icon, font) = match source {
        Source::Setup(b) => (
            Id::unique(("expand-setup", cs)),
            b.output.as_str(),
            matches!(b.status, Status::Failed | Status::TimedOut),
            matches!(b.status, Status::Running(_)),
            "tools",
            sans(12., Weight::Regular),
        ),
        Source::Invocation(raw) => (
            Id::unique(("expand-invocation", cs)),
            raw,
            false,
            false,
            "terminal",
            mono(12., Weight::Regular),
        ),
    };
    let copy = toggle.with("copy");
    let clickable = !text_to_copy.is_empty();
    let expanded = clickable && ui.data(|d| d.get_temp::<bool>(toggle)).unwrap_or(failed);
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    ui.add_space(6.0);
    let c = &t.c;
    let fg = if failed {
        c.status_stopped
    } else {
        c.text_primary
    };
    let right = if clickable { 34.0 } else { 6.0 };
    let text = ui.painter().layout(
        summary.to_owned(),
        font,
        fg,
        (ui.available_width() - 60.0 - right).max(12.0),
    );
    let height = (text.size().y + 16.0).max(32.0);
    let header = Rect::from_min_size(
        ui.next_widget_position(),
        vec2(ui.available_width(), height + 2.0),
    );
    let hover = ui.rect_contains_pointer(header);
    let border = if failed {
        c.accent_error_border
    } else if hover || expanded || running {
        c.accent_primary.gamma_multiply(0.35)
    } else {
        c.divider
    };
    let fill = match (failed, expanded) {
        (true, true) => c.accent_error_hover,
        (true, false) if hover => c.accent_error_hover,
        (true, false) => c.accent_error_bg,
        (false, true) => c.chat_input_bg,
        _ => c.sidebar_bg,
    };
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(radius(t.radii.lg))
        .show(ui, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            let y = rect.center().y;
            let glyph =
                |x: f32| Rect::from_center_size(pos2(rect.left() + x, y), Vec2::splat(14.0));
            if clickable {
                let toggle_rect = Rect::from_min_max(
                    rect.min,
                    pos2((rect.right() - right).max(rect.left()), rect.bottom()),
                );
                let resp = ui
                    .interact(toggle_rect, ui.scope_id().with("toggle"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tr(
                        "chat",
                        match (&source, expanded) {
                            (Source::Setup(_), true) => "setup_script_collapse",
                            (Source::Setup(_), false) => "setup_script_expand",
                            (Source::Invocation(_), true) => "cli_invocation_collapse",
                            (Source::Invocation(_), false) => "cli_invocation_expand",
                        },
                    ));
                if resp.has_focus() {
                    paint_focus_ring(ui.painter(), toggle_rect.shrink(4.), t.radii.md, t);
                }
                if resp.clicked() {
                    ui.data_mut(|d| d.insert_temp(toggle, !expanded));
                    if !expanded && matches!(source, Source::Invocation(_)) {
                        ui.data_mut(|d| d.insert_temp(Id::unique(("reveal-invocation", cs)), true));
                    }
                    ui.ctx().request_repaint();
                }
                icons::paint(
                    ui.painter(),
                    glyph(17.0),
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    if expanded { c.text_primary } else { c.text_dim },
                );
                let button =
                    Rect::from_center_size(pos2(rect.right() - 18.0, y), Vec2::splat(24.0));
                let copied = ui
                    .data(|d| d.get_temp::<Instant>(copy))
                    .is_some_and(|at| at.elapsed() < Duration::from_millis(1500));
                let resp = ui
                    .interact(button, ui.scope_id().with("copy"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tr(
                        "chat",
                        match (&source, copied) {
                            (Source::Setup(_), true) => "setup_script_copied",
                            (Source::Setup(_), false) => "setup_script_copy",
                            (Source::Invocation(_), true) => "cli_invocation_copied",
                            (Source::Invocation(_), false) => "cli_invocation_copy",
                        },
                    ));
                if resp.has_focus() {
                    paint_focus_ring(ui.painter(), button.shrink(3.), t.radii.sm, t);
                }
                if resp.clicked() {
                    ui.ctx().copy_text(text_to_copy.to_owned());
                    ui.data_mut(|d| d.insert_temp(copy, Instant::now()));
                    ui.ctx().request_repaint();
                    ui.ctx().request_repaint_after(Duration::from_millis(1510));
                }
                if resp.hovered() {
                    ui.painter()
                        .rect_filled(button, radius(t.radii.sm), c.hover_bg);
                }
                icons::paint(
                    ui.painter(),
                    button.shrink(5.0),
                    if copied { "check" } else { "copy" },
                    if resp.hovered() {
                        c.text_primary
                    } else {
                        c.text_dim
                    },
                );
            }
            icons::paint(
                ui.painter(),
                glyph(if clickable { 39.0 } else { 37.0 }),
                if failed { "warning" } else { icon },
                if failed { fg } else { c.text_muted },
            );
            ui.painter().galley(
                pos2(
                    rect.left() + if clickable { 54.0 } else { 52.0 },
                    y - text.size().y / 2.0,
                ),
                text,
                fg,
            );
            if expanded {
                ui.painter().extend(egui::Shape::dashed_line(
                    &[rect.left_bottom(), rect.right_bottom()],
                    Stroke::new(
                        1.0,
                        if failed {
                            c.accent_error_border
                        } else {
                            c.divider
                        },
                    ),
                    4.0,
                    3.0,
                ));
                body(ui);
            }
        });
    ui.add_space(14.);
}
