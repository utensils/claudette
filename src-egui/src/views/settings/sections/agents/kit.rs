//! Small building blocks the Agents sections share on top of
//! `settings::widgets`: descriptions,
//! field groups, backend fields,
//! errors, buttons, model chips,
//! flag headings, checkboxes and read-only blocks.

use egui::{Color32, CursorIcon, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::backend::Command;
use crate::backend::settings::SettingsCmd;
use crate::backend::settings::agents::Cmd;
use crate::i18n::t;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Button, ButtonVariant, radius};
use crate::views::settings::widgets::{self, galley, galley_wrapped};

pub fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

pub fn send(s: &mut AppState, cmd: Cmd) {
    s.send(Command::Settings(SettingsCmd::Agents(cmd)));
}

/// Wrapped text of `size`/`weight` in `color`, full width.
pub fn text(ui: &mut Ui, s: &str, size: f32, weight: Weight, color: Color32) {
    let w = ui.available_width();
    let g = galley_wrapped(
        ui,
        s,
        sans(size, weight),
        color,
        w,
        size * widgets::BODY_LINE,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// 13px `--text-dim`, 24px under, max 640px.
pub fn section_desc(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let w = ui.available_width().min(640.0);
    ui.scope(|ui| {
        ui.set_max_width(w);
        text(ui, s, 13.0, Weight::Regular, t.c.text_dim);
    });
    ui.add_space(24.0);
}

/// 12px `--text-dim`, 4px above.
pub fn hint(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(4.0);
    text(ui, s, 12.0, Weight::Regular, t.c.text_dim);
}

/// 12px `--accent-error`, 4px above.
pub fn error(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(4.0);
    text(ui, s, 12.0, Weight::Regular, t.c.accent_error);
    ui.add_space(8.0);
}

/// 20px above and below, bottom divider.
pub fn field_group<R>(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(20.0);
    let r = ui.vertical(|ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
    ui.add_space(20.0);
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y + 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    ui.add_space(1.0);
    r.inner
}

/// 14px / 500, 8px under.
pub fn field_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    text(ui, s, 14.0, Weight::Medium, t.c.text_primary);
    ui.add_space(8.0);
}

/// 11px `--text-dim`.
pub fn small_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    text(ui, s, 11.0, Weight::Medium, t.c.text_dim);
    ui.add_space(4.0);
}

/// A setting's label and description, for hand-laid rows.
pub fn label_desc(ui: &mut Ui, t: &ThemeTokens, label: &str, desc: &str) {
    text(ui, label, 13.0, Weight::Medium, t.c.text_primary);
    if !desc.is_empty() {
        text(ui, desc, 13.0, Weight::Regular, t.c.text_muted);
    }
}

/// An uppercase caption heading with an optional count pill.
pub fn caps_heading(ui: &mut Ui, t: &ThemeTokens, s: &str, count: Option<usize>) {
    ui.add_space(18.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let g = galley(
            ui,
            &s.to_uppercase(),
            sans(12.0, Weight::SemiBold),
            t.c.text_dim,
        );
        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
        ui.painter().galley(r.min, g, t.c.text_dim);
        if let Some(n) = count {
            let g = galley(ui, &n.to_string(), sans(11.0, Weight::Medium), t.c.text_dim);
            let (r, _) = ui.allocate_exact_size(g.size() + vec2(16.0, 2.0), Sense::hover());
            ui.painter().rect_filled(r, radius(999.0), t.c.selected_bg);
            ui.painter().galley(r.min + vec2(8.0, 1.0), g, t.c.text_dim);
        }
    });
    ui.add_space(6.0);
}

/// A secondary small button.
pub fn button(ui: &mut Ui, t: &ThemeTokens, label: &str, enabled: bool) -> Response {
    Button::new(label).small().enabled(enabled).show(ui, t)
}

/// `variant="destructive"` small button.
pub fn danger_button(ui: &mut Ui, t: &ThemeTokens, label: &str, enabled: bool) -> Response {
    Button::new(label)
        .small()
        .variant(ButtonVariant::Destructive)
        .enabled(enabled)
        .show(ui, t)
}

/// 2px red left rule on `--accent-error-hover`.
pub fn error_box(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(8.0);
    let w = ui.available_width().min(760.0);
    let g = galley_wrapped(
        ui,
        s,
        sans(12.0, Weight::Regular),
        t.c.text_primary,
        w - 26.0,
        12.0 * 1.4,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y + 16.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, radius(t.radii.sm), t.c.accent_error_hover);
    p.rect_filled(
        Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
        0.0,
        t.c.accent_error,
    );
    p.galley(rect.min + vec2(14.0, 8.0), g, t.c.text_primary);
}

/// Model chips (wrapping).
pub fn chips(ui: &mut Ui, t: &ThemeTokens, items: &[String], empty: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        if items.is_empty() {
            let g = galley(ui, empty, sans(12.0, Weight::Regular), t.c.text_dim);
            let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
            ui.painter().galley(r.min, g, t.c.text_dim);
        }
        for s in items {
            chip(ui, t, s, None);
        }
    });
}

/// One chip; with `remove` it ends in a × that returns a click.
pub fn chip(ui: &mut Ui, t: &ThemeTokens, s: &str, remove: Option<&str>) -> bool {
    if let Some(label) = remove {
        return removable_chip(ui, t, s, label);
    }
    let g = crate::ui::primitives::truncated(
        ui,
        s,
        sans(12., Weight::Regular),
        t.c.text_primary,
        (ui.max_rect().width() - 16.).max(1.),
    );
    let size = vec2(g.size().x + 16.0, 24.0);
    let (rect, hover) = ui.allocate_exact_size(size, Sense::hover());
    if g.elided {
        hover.on_hover_text(s);
    }
    let p = ui.painter();
    p.rect(
        rect,
        radius(t.radii.sm),
        t.c.selected_bg,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let y = rect.center().y - g.size().y / 2.0;
    p.galley(pos2(rect.left() + 8.0, y), g, t.c.text_primary);
    false
}

/// A monospace chip with an 18px remove button.
fn removable_chip(ui: &mut Ui, t: &ThemeTokens, s: &str, label: &str) -> bool {
    // Border 1 + padding 8 + text + gap 4 + button 18 + padding 4 + border 1.
    const CHROME: f32 = 36.0;
    let g = crate::ui::primitives::truncated(
        ui,
        s,
        mono(12., Weight::Regular),
        t.c.text_muted,
        (ui.max_rect().width() - CHROME).max(1.),
    );
    let (rect, hover) = ui.allocate_exact_size(vec2(g.size().x + CHROME, 24.0), Sense::hover());
    if g.elided {
        hover.on_hover_text(s);
    }
    let p = ui.painter();
    p.rect_stroke(
        rect,
        radius(t.radii.xs),
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let y = rect.center().y - g.size().y / 2.0;
    p.galley(pos2(rect.left() + 9.0, y), g, t.c.text_muted);
    let x = Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(18.0, 18.0));
    let resp = ui
        .interact(x, Id::unique(("chip-x", s)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label);
    let c = if resp.hovered() {
        ui.painter()
            .rect_filled(x, radius(t.radii.xs), t.c.hover_bg);
        t.c.text_primary
    } else {
        t.c.text_dim
    };
    crate::ui::icons::paint(ui.painter(), x.shrink(3.0), "close", c);
    resp.clicked()
}

/// A checkbox with a label. Returns true when toggled.
pub fn checkbox(ui: &mut Ui, t: &ThemeTokens, on: bool, label: &str, enabled: bool) -> bool {
    let g = galley_wrapped(
        ui,
        label,
        sans(12.0, Weight::Regular),
        t.c.text_muted,
        (ui.max_rect().width() - 20.).max(1.),
        17.,
    );
    let size = vec2(12.0 + 8.0 + g.size().x, 18.0f32.max(g.size().y));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    // A 12px checkbox: an outline until checked.
    let bx = Rect::from_min_size(pos2(rect.left(), rect.center().y - 6.0), vec2(12.0, 12.0));
    let p = ui.painter();
    let (fill, edge) = if on {
        (t.c.text_primary, t.c.text_primary)
    } else {
        (egui::Color32::TRANSPARENT, t.c.text_dim)
    };
    p.rect(
        bx,
        radius(3.0),
        fill,
        Stroke::new(1.0, edge),
        StrokeKind::Inside,
    );
    if on {
        crate::ui::icons::paint(p, bx.shrink(1.5), "check", t.c.app_bg);
    }
    let color = if enabled {
        t.c.text_muted
    } else {
        t.c.text_faint
    };
    p.galley(
        pos2(bx.right() + 8.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.clicked()
}

/// The checked-in value, dim mono, wrapped.
pub fn read_only_pre(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let w = ui.available_width();
    let g = galley_wrapped(
        ui,
        s,
        mono(12.0, Weight::Regular),
        t.c.text_dim,
        w - 18.0,
        18.0,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y + 10.0), Sense::hover());
    ui.painter().rect(
        rect,
        radius(t.radii.sm),
        t.c.chat_input_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.min + vec2(9.0, 5.0), g, t.c.text_dim);
    ui.add_space(8.0);
}

/// A backend field: small label over a full-width text input. Returns
/// true when the edit should be committed (blur or Enter).
pub fn labeled_input(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    label: &str,
    buf: &mut String,
    hint_text: &str,
) -> bool {
    small_label(ui, t, label);
    let w = ui.available_width();
    let r = widgets::text_field(ui, t, id, buf, hint_text, w);
    r.lost_focus()
}

#[derive(Clone, Copy, Default)]
struct SaveDelay(Option<f64>);

impl SaveDelay {
    fn tick(&mut self, now: f64, delay: f64, changed: bool, blurred: bool) -> bool {
        if changed {
            self.0 = Some(now + delay);
        }
        if self.0.is_some_and(|due| blurred || now >= due) {
            self.0 = None;
            return true;
        }
        false
    }
}

/// Keep just the deadline in UI memory. A sleeping window needs a wakeup
/// at that time even when the field still has focus.
pub(super) fn save_due(ui: &Ui, response: &Response, delay: f64) -> bool {
    let id = response.id.with("save-delay");
    let now = ui.input(|i| i.time);
    let mut timer = ui
        .data_mut(|d| d.get_temp::<SaveDelay>(id))
        .unwrap_or_default();
    if !response.changed() && timer.0.is_none() {
        return false;
    }
    let save = timer.tick(now, delay, response.changed(), response.lost_focus());
    if let Some(due) = timer.0 {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(due - now));
        ui.data_mut(|d| d.insert_temp(id, timer));
    } else {
        ui.data_mut(|d| d.remove::<SaveDelay>(id));
    }
    save
}

pub(super) fn provider_input(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    label: &str,
    buf: &mut String,
    hint: &str,
) -> bool {
    small_label(ui, t, label);
    let response = widgets::text_field(ui, t, id, buf, hint, ui.available_width());
    save_due(ui, &response, 0.450)
}

/// Actions normally sit to the right of provider fields. At larger
/// zoom levels give the fields a full row and wrap actions below them.
pub(super) fn provider_row(
    ui: &mut Ui,
    reserve: f32,
    render: impl FnOnce(&mut Ui, f32, egui::Layout),
) {
    let width = ui.available_width();
    let (column, stack) = provider_column(width, reserve);
    let actions = egui::Layout::right_to_left(egui::Align::Min).with_main_wrap(true);
    if stack {
        ui.vertical(|ui| {
            render(ui, column, actions);
        });
    } else {
        ui.horizontal_top(|ui| render(ui, column, actions));
    }
}

pub(super) fn provider_column(width: f32, reserve: f32) -> (f32, bool) {
    if width < 300. + reserve {
        (width, true)
    } else {
        (width - reserve, false)
    }
}

pub(super) use super::super::system::kit::{icon_btn, icon_btn_width};

/// A backend field over a searchable model list. Returns the pick.
pub fn labeled_select(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    label: &str,
    current: &str,
    options: &[(String, String)],
) -> Option<String> {
    small_label(ui, t, label);
    let w = ui.available_width();
    crate::views::settings::searchable::select(ui, t, id, current, options, w)
}

/// [`widgets::select`] over owned `(value, label)` pairs.
pub fn select_owned(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    current: &str,
    options: &[(String, String)],
    width: f32,
) -> Option<String> {
    let opts: Vec<(&str, &str)> = options
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    widgets::select(ui, t, id, current, &opts, width).map(str::to_string)
}

/// A disabled select showing `label` (no options to pick).
pub fn select_static(ui: &mut Ui, t: &ThemeTokens, label: &str, width: f32, tip: Option<&str>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, widgets::INPUT_H), Sense::hover());
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        t.c.chat_input_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    let g = crate::ui::primitives::truncated(
        ui,
        label,
        sans(13.0, Weight::Regular),
        t.c.text_dim,
        width - 26.0,
    );
    let y = rect.center().y - g.size().y / 2.0;
    ui.painter()
        .galley(pos2(rect.left() + 13.0, y), g, t.c.text_dim);
    if let Some(tip) = tip {
        resp.on_hover_text(tip);
    }
}

/// Lay `n` fields out two per line (12px gaps).
pub fn pairs(ui: &mut Ui, n: usize, mut field: impl FnMut(&mut Ui, usize)) {
    let w = ui.available_width().min(760.0);
    if n == 1 || w < 452.0 {
        for i in 0..n {
            ui.vertical(|ui| {
                ui.set_width(w);
                field(ui, i);
            });
            ui.add_space(12.0);
        }
        return;
    }
    let col = ((w - 12.0) / 2.0).floor();
    let mut i = 0;
    while i < n {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for j in i..(i + 2).min(n) {
                ui.vertical(|ui| {
                    ui.set_width(col);
                    field(ui, j);
                });
            }
        });
        ui.add_space(12.0);
        i += 2;
    }
}

/// One line of caption text sized to itself (inline status, badges).
pub fn inline_status(ui: &mut Ui, t: &ThemeTokens, s: &str, color: Option<Color32>) {
    let c = color.unwrap_or(t.c.text_muted);
    let g = galley_wrapped(
        ui,
        s,
        sans(Type::Caption.size(), Weight::Regular),
        c,
        ui.max_rect().width().max(1.),
        17.,
    );
    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(r.min, g, c);
}

/// One line of body text sized to itself, `--text-muted`.
pub fn text_inline(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    text_inline_colored(ui, s, t.c.text_muted);
}

/// One line of body text sized to itself.
pub fn text_inline_colored(ui: &mut Ui, s: &str, c: Color32) {
    let g = galley(ui, s, sans(13.0, Weight::Regular), c);
    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(r.min, g, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_delay_resets_with_each_edit_and_never_double_saves_on_blur() {
        for delay in [0.450, 0.650] {
            let mut timer = SaveDelay::default();
            assert!(!timer.tick(0., delay, true, false));
            assert!(!timer.tick(0.4, delay, true, false));
            assert!(!timer.tick(delay, delay, false, false));
            assert!(timer.tick(0.4 + delay, delay, false, false));
            assert!(!timer.tick(1.1, delay, false, true));
            assert!(!timer.tick(2., delay, true, false));
            assert!(timer.tick(2.1, delay, false, true));
            assert!(!timer.tick(3., delay, false, false));
        }
    }

    #[test]
    fn provider_columns_reserve_action_space_or_stack_at_large_zoom() {
        for reserve in [140., 220., 320., 440.] {
            for width in [284., 360., 495., 550., 680., 760.] {
                let (body, stack) = provider_column(width, reserve);
                assert!(body <= width);
                if stack {
                    assert_eq!(body, width);
                } else {
                    assert!(body >= 300. && body + reserve <= width);
                }
            }
        }
    }
}
