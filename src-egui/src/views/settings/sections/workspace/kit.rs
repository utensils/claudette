//! Small controls these sections need beyond `widgets`:
//! radios, subsection titles, buttons, hints, keycaps,
//! the storage pills and the volume range.

use egui::{Color32, CursorIcon, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{paint_focus_ring, radius};
use crate::views::settings::widgets::{BODY_LINE, galley, galley_wrapped};

/// 16px / 500, 32px above, 8px below.
pub fn subsection_title(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(32.0);
    let h = 16.0 * BODY_LINE;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let g = galley(ui, s, sans(16.0, Weight::Medium), t.c.text_primary);
    let y = rect.top() + (h - g.size().y) / 2.0;
    ui.painter()
        .galley(pos2(rect.left(), y), g, t.c.text_primary);
    ui.add_space(8.0);
}

/// Muted wrapped text at `size` px (field hints are 12px `--text-dim`).
pub fn hint(ui: &mut Ui, s: &str, size: f32, color: Color32) {
    let w = ui.available_width();
    let g = galley_wrapped(
        ui,
        s,
        sans(size, Weight::Regular),
        color,
        w,
        size * BODY_LINE,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// Monospace wrapped text (`<pre>`, `<code>` lists).
pub fn mono_text(ui: &mut Ui, s: &str, size: f32, color: Color32) {
    let w = ui.available_width();
    let g = galley_wrapped(ui, s, mono(size, Weight::Regular), color, w, size * 1.5);
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// Height of a [`radio`] (`padding: 6px 0`, 13px text, optional hint line).
pub const RADIO_HEIGHT: f32 = 32.;

fn radio_hint(ui: &Ui, t: &ThemeTokens, hint: &str) -> std::sync::Arc<egui::Galley> {
    galley_wrapped(
        ui,
        hint,
        sans(12., Weight::Regular),
        t.c.text_dim,
        ui.available_width() - 22.,
        12. * BODY_LINE,
    )
}

pub fn radio_height_with_hint(ui: &Ui, t: &ThemeTokens, hint: &str) -> f32 {
    RADIO_HEIGHT + 4. + radio_hint(ui, t, hint).size().y
}

/// A 14px radio (accent fill when checked), 8px gap, label,
/// and an optional hint under the label. Returns the click.
pub fn radio(
    ui: &mut Ui,
    t: &ThemeTokens,
    checked: bool,
    label: &str,
    hint_text: Option<&str>,
    enabled: bool,
) -> Response {
    let lg = galley(ui, label, sans(13.0, Weight::Regular), t.c.text_primary);
    let hg = hint_text.map(|h| radio_hint(ui, t, h));
    let text_w = lg.size().x.max(hg.as_ref().map_or(0.0, |g| g.size().x));
    let w = (14.0 + 8.0 + text_w).min(ui.available_width());
    let h = RADIO_HEIGHT + hg.as_ref().map_or(0., |g| 4. + g.size().y);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    let resp = if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    let alpha = if enabled { 1.0 } else { 0.5 };
    let p = ui.painter();
    let c = pos2(rect.left() + 7.0, rect.top() + 6.0 + 10.0);
    if checked {
        p.circle_filled(c, 7.0, t.c.accent_primary.gamma_multiply(alpha));
        p.circle_filled(c, 2.5, t.c.on_accent.gamma_multiply(alpha));
    } else {
        p.circle(
            c,
            6.5,
            t.c.chat_input_bg,
            Stroke::new(1.0, t.c.text_dim.gamma_multiply(alpha)),
        );
    }
    let x = rect.left() + 22.0;
    let ly = rect.top() + 6.0 + (20.0 - lg.size().y) / 2.0;
    p.galley(pos2(x, ly), lg, t.c.text_primary.gamma_multiply(alpha));
    if let Some(hg) = hg {
        p.galley(pos2(x, rect.top() + 6.0 + 20.0 + 4.0), hg, t.c.text_dim);
    }
    if resp.has_focus() {
        paint_focus_ring(p, Rect::from_center_size(c, vec2(14.0, 14.0)), 7.0, t);
    }
    resp
}

/// The filled play character in Notifications takes 10px plus padding and border.
pub const PLAY_W: f32 = 36.0;

/// Width of an [`icon_btn`].
pub fn icon_btn_width(ui: &Ui, label: &str, icon: bool) -> f32 {
    let g = galley(ui, label, sans(13.0, Weight::Regular), Color32::WHITE);
    let icon_w = if icon {
        14.0 + if label.is_empty() { 0.0 } else { 6.0 }
    } else {
        0.0
    };
    (24.0 + icon_w + g.size().x + 2.0).ceil()
}

/// Transparent, 1px `--border-subtle`, radius 6, 6px 12px,
/// 13px text, min-height 34px, optional 14px glyph; 40% opacity disabled.
/// `color` overrides the text / glyph colour (the red delete buttons).
pub fn icon_btn(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    icon: Option<&str>,
    enabled: bool,
    color: Option<Color32>,
) -> Response {
    let play = icon == Some("play") && label.is_empty();
    let w = if play {
        PLAY_W
    } else {
        icon_btn_width(ui, label, icon.is_some())
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), sense);
    let alpha = if enabled { 1.0 } else { 0.4 };
    let fg = color.unwrap_or(t.c.text_primary).gamma_multiply(alpha);
    let p = ui.painter();
    let bg = if enabled && resp.hovered() {
        t.c.hover_bg
    } else {
        Color32::TRANSPARENT
    };
    p.rect(
        rect,
        radius(6.0),
        bg,
        Stroke::new(1.0, t.c.border_subtle.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    let g = galley(ui, label, sans(13.0, Weight::Regular), fg);
    let icon_w = if icon.is_some() {
        14.0 + if label.is_empty() { 0.0 } else { 6.0 }
    } else {
        0.0
    };
    let content = icon_w + g.size().x;
    let mut x = rect.center().x - content / 2.0;
    if play {
        let c = rect.center();
        p.add(egui::Shape::convex_polygon(
            vec![c + vec2(-4., -5.), c + vec2(5., 0.), c + vec2(-4., 5.)],
            fg,
            Stroke::NONE,
        ));
    } else if let Some(name) = icon {
        let r = Rect::from_min_size(pos2(x, rect.center().y - 7.0), vec2(14.0, 14.0));
        crate::ui::icons::paint(p, r, name, fg);
        x += icon_w;
    }
    p.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    if resp.has_focus() {
        paint_focus_ring(p, rect, 6.0, t);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// 11px, 2px 8px, radius 3, 1px `--sidebar-border`.
pub fn small_btn(ui: &mut Ui, t: &ThemeTokens, label: &str) -> Response {
    let g = galley(ui, label, sans(11.0, Weight::Regular), t.c.text_primary);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 20.0), Sense::click());
    let p = ui.painter();
    let bg = if resp.hovered() {
        t.c.hover_bg
    } else {
        Color32::TRANSPARENT
    };
    p.rect(
        rect,
        radius(3.0),
        bg,
        Stroke::new(1.0, t.c.sidebar_border),
        StrokeKind::Inside,
    );
    p.galley(
        pos2(rect.left() + 9.0, rect.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A borderless text button.
pub fn link_btn(ui: &mut Ui, label: &str, size: f32, color: Color32, hover: Color32) -> Response {
    let g = galley(ui, label, sans(size, Weight::Regular), color);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x, size * BODY_LINE), Sense::click());
    let c = if resp.hovered() { hover } else { color };
    ui.painter()
        .galley(pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, c);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A rounded outline pill (storage meta / status pills, MCP badges).
pub fn pill(
    ui: &mut Ui,
    t: &ThemeTokens,
    s: &str,
    size: f32,
    color: Color32,
    border: Option<Color32>,
    fill: Option<Color32>,
) -> Response {
    let g = galley(ui, s, sans(size, Weight::Regular), color);
    let h = (size * 1.5).round() + 2.0;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(g.size().x + 2.0 * (size * 0.6).round() + 2.0, h),
        Sense::hover(),
    );
    let p = ui.painter();
    p.rect(
        rect,
        radius(h / 2.0),
        fill.unwrap_or(Color32::TRANSPARENT),
        border.map_or(Stroke::NONE, |b| Stroke::new(1.0, b)),
        StrokeKind::Inside,
    );
    p.galley(
        pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        color,
    );
    let _ = t;
    resp
}

/// Width of one [`keycap`].
pub fn keycap_width(ui: &Ui, s: &str) -> f32 {
    let g = galley(ui, s, mono(12.0, Weight::Regular), Color32::WHITE);
    (g.size().x + 14.0 + 2.0).max(24.0).ceil()
}

/// 26px, min 24px wide, 1px `--divider`, radius 5,
/// `--selected-bg`, 12px mono.
pub fn keycap(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let w = keycap_width(ui, s);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    let p = ui.painter();
    p.rect(
        rect,
        radius(5.0),
        t.c.selected_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    p.hline(
        rect.x_range().expand(-4.0),
        rect.bottom() - 1.5,
        Stroke::new(1.0, t.c.hover_bg),
    );
    let g = galley(ui, s, mono(12.0, Weight::Regular), t.c.text_primary);
    p.galley(
        pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        t.c.text_primary,
    );
}

/// The volume slider (140×6 track, round thumb). `value` is 0..=100.
/// Returns (changed, committed): committed on release or a key change.
pub fn slider(ui: &mut Ui, t: &ThemeTokens, id: Id, value: &mut u32, width: f32) -> (bool, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    // A native `range`: the thumb's centre stays half a thumb inside the track.
    const THUMB_R: f32 = 8.0;
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 6.0));
    let travel = (track.width() - 2.0 * THUMB_R).max(1.0);
    let mut changed = false;
    if let Some(pos) = resp.interact_pointer_pos()
        && (resp.dragged() || resp.clicked() || resp.drag_started())
    {
        let f = ((pos.x - track.left() - THUMB_R) / travel).clamp(0.0, 1.0);
        let v = (f * 100.0).round() as u32;
        if v != *value {
            *value = v;
            changed = true;
        }
    }
    let mut committed = resp.drag_stopped() || resp.clicked();
    if resp.has_focus() {
        let (left, right) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp),
            )
        });
        if left && *value > 0 {
            *value -= 1;
            changed = true;
            committed = true;
        }
        if right && *value < 100 {
            *value += 1;
            changed = true;
            committed = true;
        }
    }
    let p = ui.painter();
    p.rect_filled(track, radius(3.0), t.c.divider);
    let x = track.left() + THUMB_R + travel * (*value as f32 / 100.0);
    let filled = Rect::from_min_max(track.min, pos2(x, track.bottom()));
    p.rect_filled(filled, radius(3.0), t.c.accent_primary);
    p.circle_filled(pos2(x, track.center().y), THUMB_R, t.c.accent_primary);
    if resp.has_focus() {
        paint_focus_ring(p, rect, 4.0, t);
    }
    let _ = id;
    (changed, committed)
}

/// A hover tooltip in the shell's style.
pub fn tooltip(resp: Response, text: &str) -> Response {
    if text.is_empty() {
        resp
    } else {
        resp.on_hover_text(text)
    }
}
