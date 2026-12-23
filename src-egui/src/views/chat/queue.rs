//! QueuedMessagesPopover. Keep the count and Clear control above the
//! scrolling rows and give an edit its own draft, independent of chat input.
use super::composer_extras::strip;
use crate::doc_refs::MessageRef;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::chrome::ControlHint;
use crate::ui::primitives::{radius, truncated};
use egui::{
    Align, Color32, Frame, Id, Key, Layout, Margin, Modifiers, Rect, Sense, Stroke, TextEdit, Ui,
    UiBuilder, pos2, vec2,
};

/// `.queuedPopover`: the border, 8px and the header with its rule, 4px.
const HEAD: f32 = 1. + 8. + 26. + 4.;
const ROW: f32 = 36.;
const EDIT: f32 = 64.;
/// 8px and the border, then 8px down to the composer.
const FOOT: f32 = 8. + 1. + GAP;
const GAP: f32 = 8.;

#[derive(Clone, Copy)]
struct Look {
    ink: Color32,
    hover: Color32,
    fill: Color32,
    edge: Color32,
}

impl Look {
    fn quiet(t: &ThemeTokens) -> Self {
        Self {
            ink: t.c.text_faint,
            hover: t.c.text_primary,
            fill: t.c.hover_bg_subtle,
            edge: Color32::TRANSPARENT,
        }
    }

    fn accent(t: &ThemeTokens) -> Self {
        Self {
            ink: t.c.accent_primary,
            hover: t.c.accent_primary,
            fill: t.c.accent_bg,
            edge: t.c.accent_primary.gamma_multiply(0.24),
        }
    }

    fn danger(t: &ThemeTokens) -> Self {
        Self {
            ink: t.c.text_faint,
            hover: t.c.accent_error,
            fill: t.c.accent_error_bg,
            edge: t.c.accent_error_border,
        }
    }
}

/// A 26px row action: an icon, with a label for Steer and Send.
fn row_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    icon: &str,
    text: &str,
    hint: &str,
    look: Look,
    enabled: bool,
) -> bool {
    let font = sans(11., Weight::SemiBold);
    let g = ui
        .painter()
        .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER);
    let width = if text.is_empty() {
        26.
    } else {
        9. + 14. + 5. + g.size().x + 9.
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, r) = ui.allocate_exact_size(vec2(width, 26.), sense);
    let label = if text.is_empty() { hint } else { text };
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let on = enabled && (r.hovered() || r.has_focus());
    let ink = if on { look.hover } else { look.ink };
    let ink = if enabled {
        ink
    } else {
        ink.gamma_multiply(0.5)
    };
    let p = ui.painter();
    if on {
        let edge = Stroke::new(1., look.edge);
        let inside = egui::StrokeKind::Inside;
        p.rect(rect, radius(t.radii.md), look.fill, edge, inside);
    }
    let left = if text.is_empty() { 6. } else { 9. };
    let at = pos2(rect.left() + left, rect.center().y - 7.);
    crate::ui::icons::paint(p, Rect::from_min_size(at, vec2(14., 14.)), icon, ink);
    let at = pos2(at.x + 19., rect.center().y - g.size().y / 2.);
    p.galley_with_override_text_color(at, g, ink);
    let r = if enabled {
        r.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        r
    };
    r.control_hint(hint).clicked()
}

pub(super) fn height(s: &AppState, cs: &str, compact: bool) -> f32 {
    let Some(q) = s
        .composers
        .get(cs)
        .map(|c| &c.queue)
        .filter(|q| !q.is_empty())
    else {
        return 0.;
    };
    let n = q.items.len().min(if compact { 1 } else { 3 });
    HEAD + n as f32 * ROW + if q.editing.is_some() { EDIT - ROW } else { 0. } + FOOT
}

fn label(ui: &Ui, rect: Rect, text: &str, fg: Color32) {
    let g = truncated(
        ui,
        text,
        sans(12., Weight::Regular),
        fg,
        rect.width().max(1.),
    );
    ui.painter()
        .galley(pos2(rect.left(), rect.center().y - g.size().y * 0.5), g, fg);
}

/// `DocRefCountChip`, right after `summary` or at the far end. Returns the
/// room left of it.
fn count_chip(
    ui: &Ui,
    t: &ThemeTokens,
    area: Rect,
    summary: Option<&str>,
    refs: &[MessageRef],
) -> Rect {
    let mixed = refs.iter().any(|r| matches!(r, MessageRef::Choice(_)));
    let key = if mixed {
        "ask.refs_count_mixed"
    } else {
        "ask.refs_count"
    };
    let count = crate::i18n::tf("documents", key, &[("count", &refs.len())]);
    let width = |text: &str| {
        let g = ui.painter();
        g.layout_no_wrap(text.into(), sans(12., Weight::Regular), Color32::WHITE)
    };
    let count = width(&count);
    let chip = 14. + 4. + count.size().x;
    let summary = summary.map_or(f32::INFINITY, |s| width(s).size().x);
    let gap = if summary > 0. { 6. } else { 0. };
    let left = (area.left() + summary + gap).min(area.right() - chip);
    let icon = Rect::from_min_size(pos2(left, area.center().y - 7.), vec2(14., 14.));
    crate::ui::icons::paint(ui.painter(), icon, "docs", t.c.text_muted);
    let at = pos2(icon.right() + 4., area.center().y - count.size().y / 2.);
    ui.painter()
        .galley_with_override_text_color(at, count, t.c.text_muted);
    area.with_max_x((left - gap).max(area.left()))
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, rect: Rect, cs: &str) {
    let running = s.session_running(cs);
    let can_steer = s.can_steer(cs);
    let q = &mut s.composer(cs).queue;
    let width = (rect.width() - 48.).min(920.);
    let left = rect.center().x - width / 2.;
    let card = Rect::from_min_max(
        pos2(left, rect.top()),
        pos2(left + width, rect.bottom() - GAP),
    );
    let corner = radius(t.radii.lg);
    let p = ui.painter();
    p.add(t.shadow_md.to_egui().as_shape(card, corner));
    let edge = Stroke::new(1., t.c.sidebar_border);
    let inside = egui::StrokeKind::Inside;
    p.rect(card, corner, t.c.chat_input_bg, edge, inside);
    let inner = card.shrink(9.);
    let rule = inner.top() + 25.5;
    p.hline(inner.x_range(), rule, Stroke::new(1., t.c.divider));

    let enabled = q.steering.is_none();
    let clear = tr("chat", "clear_queue");
    let font = sans(11., Weight::Regular);
    let g = p.layout_no_wrap(clear.into(), font, Color32::PLACEHOLDER);
    let size = vec2(g.size().x + 12., 19.);
    let at = pos2(inner.right() - 4. - size.x, inner.top());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let btn = Rect::from_min_size(at, size);
    let r = ui.interact(btn, Id::unique(("queue-clear", cs)), sense);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, clear));
    let on = enabled && (r.hovered() || r.has_focus());
    if on {
        p.rect_filled(btn, radius(t.radii.sm), t.c.hover_bg_subtle);
    }
    let ink = if on { t.c.text_primary } else { t.c.text_faint };
    p.galley_with_override_text_color(btn.center() - g.size() / 2., g, ink);
    if enabled && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        q.clear();
        return;
    }
    let title = if q.paused {
        "Paused"
    } else if !enabled {
        tr("chat", "steer_pending_label")
    } else {
        tr("chat", "queued_label")
    };
    let title = format!("{title} · {}", q.items.len()).to_uppercase();
    let format = egui::TextFormat {
        extra_letter_spacing: 0.5,
        ..egui::TextFormat::simple(sans(10., Weight::SemiBold), t.c.text_dim)
    };
    let title = p.layout_job(egui::text::LayoutJob::single_section(title, format));
    let at = pos2(inner.left() + 4., btn.center().y - title.size().y / 2.);
    p.galley(at, title, t.c.text_dim);
    let natural = q.items.len() as f32 * ROW + if q.editing.is_some() { EDIT - ROW } else { 0. };
    let rows = Rect::from_min_max(pos2(inner.left(), card.top() + HEAD), inner.right_bottom());
    let mut action = None;
    let mut remove = None;
    let mut edit = None;
    let mut finish = None;
    strip(
        ui,
        Id::unique(("queue-strip", cs)),
        rows,
        natural,
        |ui, content| {
            let mut y = content.top();
            for item in &q.items {
                let id = item.id;
                let editing = q.editing.as_ref().is_some_and(|e| e.id == id);
                let h = if editing { EDIT } else { ROW };
                let rect = Rect::from_min_size(pos2(content.left(), y), vec2(content.width(), h));
                y += h;
                if !editing && !ui.is_rect_visible(rect) {
                    continue;
                }
                let mut row = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("queue", cs, id))
                        .max_rect(rect.shrink2(vec2(0., 5.)))
                        .layout(Layout::right_to_left(Align::Min)),
                );
                row.spacing_mut().item_spacing.x = 8.;
                if editing || ui.rect_contains_pointer(rect) {
                    let corner = radius(t.radii.md);
                    row.painter().rect_filled(rect, corner, t.c.hover_bg_subtle);
                }
                let at = pos2(rect.left() + 9., rect.top() + 11.);
                let arrow = Rect::from_min_size(at, vec2(14., 14.));
                crate::ui::icons::paint(row.painter(), arrow, "reply-into", t.c.text_faint);
                row.add_space(4.);
                if q.steering != Some(id)
                    && row_button(
                        &mut row,
                        t,
                        "delete",
                        "",
                        tr("chat", "cancel_queued"),
                        Look::danger(t),
                        true,
                    )
                {
                    remove = Some(id);
                }
                if editing {
                    let e = q.editing.as_mut().unwrap();
                    let can_save = !e.text.trim().is_empty()
                        || !e.refs.is_empty()
                        || !item.attachments.is_empty();
                    let id = editor_id(cs, id);
                    finish = editor(&mut row, t, id, &mut e.text, &e.refs, can_save);
                    continue;
                }
                if !running || (can_steer && !item.from_agent) {
                    let (title, help) = if running {
                        ("steer_queued_short", "steer_queued")
                    } else {
                        ("agent_question_send", "send_message")
                    };
                    if row_button(
                        &mut row,
                        t,
                        "send",
                        tr("chat", title),
                        tr("chat", help),
                        Look::accent(t),
                        enabled && q.editing.is_none(),
                    ) {
                        action = Some(Action::QueueSendNow {
                            chat_session_id: cs.into(),
                            id,
                        });
                    }
                }
                if q.editing.is_none()
                    && q.steering != Some(id)
                    && row_button(
                        &mut row,
                        t,
                        "edit",
                        "",
                        tr("chat", "edit_queued"),
                        Look::quiet(t),
                        true,
                    )
                {
                    edit = Some(id);
                }
                let (typed, refs) = crate::doc_refs::parse_message_refs(&item.text);
                let summary = if typed.is_empty() && q.steering == Some(id) {
                    tr("chat", "steer_pending_attachment").to_string()
                } else if typed.is_empty() {
                    item.attachments
                        .iter()
                        .map(|a| a.filename.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    crate::format::snippet(&typed, 200).replace('\n', " ")
                };
                let mut area = row
                    .available_rect_before_wrap()
                    .with_max_y(rect.bottom() - 5.);
                area.min.x = rect.left() + 8. + 16. + 8.;
                let text = if refs.is_empty() {
                    area
                } else {
                    count_chip(&row, t, area, Some(&summary), &refs)
                };
                label(
                    &row,
                    text,
                    &summary,
                    if q.steering == Some(id) {
                        t.c.accent_primary
                    } else {
                        t.c.text_muted
                    },
                );
                row.allocate_rect(area, Sense::hover()).control_hint(&typed);
            }
        },
    );
    if let Some(id) = remove {
        q.remove(id);
    }
    if let Some(id) = edit
        && q.edit(id)
    {
        ui.memory_mut(|m| m.request_focus(editor_id(cs, id)));
        ui.ctx().request_repaint();
    }
    if let Some(save) = finish {
        if save {
            q.save_edit();
        } else {
            q.editing = None;
        }
        if q.editing.is_none() {
            ui.memory_mut(|m| m.request_focus(super::composer::editor_id(cs)));
            action = Some(Action::QueueResume(cs.into()));
        }
    }
    if let Some(a) = action {
        s.act(a);
    }
}

fn editor_id(cs: &str, id: u64) -> Id {
    Id::unique(("queued-edit", cs, id))
}

fn editor(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    text: &mut String,
    refs: &[MessageRef],
    can_save: bool,
) -> Option<bool> {
    let mut button = |icon, key, look, enabled| {
        let hint = tr("chat", key);
        row_button(ui, t, icon, "", hint, look, enabled)
    };
    let cancel = button("close", "cancel_queued_edit", Look::quiet(t), true);
    let save = button("check", "save_queued_edit", Look::accent(t), can_save);
    let focused = ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id));
    let esc = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let enter = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x += 8. + 16. + 8.;
    if !refs.is_empty() {
        let line = Rect::from_min_size(rect.min, vec2(rect.width(), 18.));
        let left = count_chip(ui, t, line, None, refs).right();
        rect.max.x = left - 8.;
    }
    let mut edit = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(Stroke::new(1., t.c.accent_primary.gamma_multiply(0.28)))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(9, 7))
        .show(&mut edit, |ui| {
            ui.set_min_height(38.);
            egui::ScrollArea::vertical()
                .max_height(38.)
                .min_scrolled_height(1.)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(text)
                            .id(id)
                            .font(sans(12., Weight::Regular))
                            .text_color(t.c.text_primary)
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .desired_rows(2)
                            .desired_width(ui.available_width()),
                    );
                });
        });
    if esc || cancel {
        Some(false)
    } else if (save || enter) && can_save {
        Some(true)
    } else {
        None
    }
}
