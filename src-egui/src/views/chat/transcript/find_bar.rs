//! The in-chat search bar. Reserve one row above the transcript so
//! the first result is never covered, even at the top of a short chat.
use crate::chat_state::find::Find;
use crate::i18n::t as tr;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::{icons, primitives::radius};
use egui::{
    Align, Align2, Frame, Id, Key, Layout, Margin, Modifiers, Rect, Sense, Stroke, StrokeKind,
    TextEdit, Ui, UiBuilder, Vec2, pos2, vec2,
};

const HEIGHT: f32 = 39.;

fn button(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    name: &'static str,
    title: &'static str,
    enabled: bool,
) -> bool {
    let r = ui.interact(
        rect,
        ui.auto_id_with(name),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fg = if !enabled {
        t.c.text_muted.gamma_multiply(0.4)
    } else if r.hovered() || r.has_focus() {
        ui.painter()
            .rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    icons::paint(ui.painter(), rect.shrink(4.), name, fg);
    enabled
        && r.on_hover_text(tr("chat", title))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

fn contents(ui: &mut Ui, t: &ThemeTokens, find: &mut Find, field: Id) -> bool {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let c = &t.c;
    let width = bar.width();
    let gap = if width < 300. { 4. } else { 8. };
    let pad = if width < 300. { 6. } else { 10. };
    let side = 22.;
    let y = bar.top() + 19.;
    let end = bar.right() - pad;
    let button_rect = |i: u32| {
        Rect::from_center_size(
            pos2(end - side * 0.5 - i as f32 * (gap + side), y),
            Vec2::splat(side),
        )
    };
    let focused = ui
        .memory(|m| m.has_focus(field) || (m.had_focus_last_frame(field) && m.focused().is_none()));
    let mut close = false;
    if focused {
        if ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Enter)) {
            find.step(false);
        } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            find.step(true);
        }
        close = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    }
    let counter = if find.query.is_empty() {
        String::new()
    } else if find.pending {
        format!("{}…", find.total)
    } else if find.total == 0 {
        tr("chat", "chat_search_no_matches").to_owned()
    } else {
        format!("{} / {}", find.index + 1, find.total)
    };
    let font = sans(12., Weight::Regular);
    let g = ui
        .painter()
        .layout_no_wrap(counter.clone(), font.clone(), c.text_muted);
    let counter_right = button_rect(2).left() - gap;
    let counter_width = g
        .size()
        .x
        .max(56.)
        .min((counter_right - bar.left() - pad - 64.).max(0.));
    let input = Rect::from_min_max(
        pos2(bar.left() + pad, y - 13.),
        pos2(counter_right - counter_width - gap, y + 13.),
    );
    let p = ui.painter();
    p.rect_filled(bar, 0., c.chat_header_bg);
    p.hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1., c.divider),
    );
    if focused || find.focus {
        p.rect_stroke(
            input.expand(1.),
            radius(t.radii.sm + 1.),
            Stroke::new(1., c.accent_bg_strong),
            StrokeKind::Inside,
        );
    }
    p.rect(
        input,
        radius(t.radii.sm),
        c.chat_input_bg,
        Stroke::new(
            1.,
            if focused || find.focus {
                c.accent_primary
            } else {
                c.divider
            },
        ),
        StrokeKind::Inside,
    );
    if counter_width > 1. {
        let g = crate::ui::primitives::truncated(ui, &counter, font, c.text_muted, counter_width);
        p.galley(
            Align2::RIGHT_CENTER
                .anchor_size(pos2(counter_right, y), g.size())
                .min,
            g,
            c.text_muted,
        );
    }
    let text_rect = input.shrink2(vec2(8., 0.));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(input.shrink(1.));
    if find.focus {
        child.memory_mut(|m| m.request_focus(field));
    }
    let mut edit = TextEdit::singleline(&mut find.query)
        .id(field)
        .font(sans(13., Weight::Regular))
        .hint_text(tr("chat", "chat_search_placeholder"))
        .text_color(c.text_primary)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .desired_width(text_rect.width())
        .show(&mut child);
    if edit.response.changed() {
        find.changed();
    }
    if std::mem::take(&mut find.focus) {
        edit.state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(find.query.chars().count()),
            )));
        edit.state.store(ui.ctx(), field);
    }
    for (index, glyph, tip) in [
        (2, "chevron-up", "chat_search_prev_title"),
        (1, "chevron-down", "chat_search_next_title"),
    ] {
        if button(
            ui,
            t,
            button_rect(index),
            glyph,
            tip,
            !find.pending && find.total > 0,
        ) {
            find.step(index == 1);
            edit.response.request_focus();
        }
    }
    close
        || button(
            ui,
            t,
            button_rect(0),
            "close",
            "chat_search_close_title",
            true,
        )
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, find: &mut Find, ws: &str, cs: &str) {
    let field = Id::unique(("chat-search", ws));
    if contents(ui, t, find, field) {
        find.open = false;
        ui.memory_mut(|m| m.request_focus(crate::views::chat::editor_id(cs)));
        ui.ctx().request_repaint();
    }
}
