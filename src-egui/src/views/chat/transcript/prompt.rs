//! The user's message is selectable plain text, even when it contains
//! Markdown. External file references require a separate confirmation.
use crate::i18n::t;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::{
    icons, markdown,
    primitives::{radius, text_font},
};
use egui::{Frame, Id, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

fn role(ui: &mut Ui, theme: &ThemeTokens, scheduled: bool) {
    let c = &theme.c;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 15.5), Sense::hover());
    ui.painter().circle_filled(
        pos2(row.left() + 3., row.center().y),
        3.,
        c.accent_primary.gamma_multiply(0.4),
    );
    let label = text_font(
        t("chat", "you_label").to_uppercase(),
        sans(10., Weight::SemiBold),
        c.text_faint,
    )
    .line_height(Some(15.5))
    .extra_letter_spacing(0.5);
    let left = row.left() + 11.;
    let role = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (row.right() - left).max(1.),
        egui::TextStyle::Body,
    );
    let right = left + role.size().x;
    ui.painter()
        .galley(pos2(left, row.top()), role, c.text_faint);
    if scheduled {
        let badge = text_font(
            t("chat", "scheduled_badge").to_uppercase(),
            sans(9., Weight::SemiBold),
            c.accent_primary,
        )
        .extra_letter_spacing(0.36);
        let badge = egui::WidgetText::from(badge).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (row.right() - right - 17.).max(1.),
            egui::TextStyle::Body,
        );
        let r = Rect::from_min_size(
            pos2(right + 5., row.top()),
            vec2(badge.size().x + 12., row.height()),
        );
        ui.painter().rect_filled(r, radius(8.), c.accent_bg);
        ui.painter()
            .galley(r.center() - badge.size() * 0.5, badge, c.accent_primary);
        ui.interact(r, ui.auto_id_with("scheduled"), Sense::hover())
            .on_hover_text(t("chat", "scheduled_badge_title"));
    }
    ui.add_space(4.);
}

pub(super) fn show(
    ui: &mut Ui,
    theme: &ThemeTokens,
    message_id: &str,
    content: &str,
    scheduled: bool,
    rc: &super::RowCx,
) {
    let c = &theme.c;
    let (typed, refs) = crate::doc_refs::parse_message_refs(content);
    let resp = Frame::NONE
        .fill(c.chat_user_bg)
        .corner_radius(radius(8.))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            role(ui, theme, scheduled);
            super::gallery::show(ui, rc, message_id);
            if !refs.is_empty() {
                crate::views::documents::refs::message_pills(
                    ui,
                    theme,
                    &refs,
                    message_id,
                    &rc.docs.cards,
                );
                if !typed.is_empty() {
                    ui.add_space(6.);
                }
            }
            if !typed.is_empty() {
                markdown::plain_text(ui, theme, &typed);
            }
        })
        .response;
    if !typed.is_empty() && ui.rect_contains_pointer(resp.rect) {
        let btn = Rect::from_min_size(
            pos2(resp.rect.right() - 30., resp.rect.top() + 6.),
            Vec2::splat(24.),
        );
        let id = Id::unique(("copy-user", message_id));
        let r = ui.interact(btn, id, Sense::click());
        let fg = if r.hovered() {
            ui.painter().rect(
                btn,
                radius(6.),
                c.hover_bg,
                Stroke::new(1., c.divider),
                StrokeKind::Inside,
            );
            c.text_primary
        } else {
            c.text_muted.gamma_multiply(0.7)
        };
        let copied = super::footer::copy(
            ui,
            r,
            "message_copy",
            ["message_copy", "message_copied"],
            || typed,
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(btn.center(), Vec2::splat(14.)),
            if copied { "check" } else { "copy" },
            fg,
        );
    }
}
