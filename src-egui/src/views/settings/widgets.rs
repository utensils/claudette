//! Settings building blocks,:
//! setting rows and groups,
//! select and number inputs, the neutral
//! switch, filter chip, and the page headings.
//!
//! Every helper takes CSS px (egui points before the UI zoom).

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Color32, CursorIcon, FontId, Galley, Id, Rect, Response, Sense, Stroke, StrokeKind, TextEdit,
    Ui, Vec2, pos2, vec2,
};

use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Level, paint_edge_highlight, paint_focus_ring, radius, surface};

/// `--lh-body` (1.55): the line height of text without an explicit one.
pub const BODY_LINE: f32 = 1.55;
/// Single-line control height for a 13px font with 4px vertical
/// padding and a 1px border (inputs and selects).
pub const INPUT_H: f32 = 26.0;
/// Minimum input width.
pub const INPUT_MIN_W: f32 = 200.0;
const SWITCH_W: f32 = 36.0;
const SWITCH_H: f32 = 20.0;
const SWITCH_BASELINE: f32 = 2.4;

pub fn galley(ui: &Ui, s: &str, font: FontId, color: Color32) -> Arc<Galley> {
    ui.painter().layout_no_wrap(s.to_string(), font, color)
}

pub fn galley_wrapped(
    ui: &Ui,
    s: &str,
    font: FontId,
    color: Color32,
    width: f32,
    line_height: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(
        s.to_string(),
        TextFormat {
            font_id: font,
            color,
            line_height: Some(line_height),
            ..Default::default()
        },
    );
    job.wrap.max_width = width.max(1.0);
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Paint `g` with its first line's box vertically centred in a line of
/// `line_h` starting at `top`.
fn paint_line(ui: &Ui, g: Arc<Galley>, left: f32, top: f32, line_h: f32, color: Color32) {
    let y = top + (line_h - g.size().y) / 2.0;
    ui.painter().galley(pos2(left, y), g, color);
}

// ------------------------------------------------------------ headings

/// The eyebrow: the group name above the title.
pub fn eyebrow(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    let g = galley(ui, s, Type::Caption.font(), t.c.text_muted);
    paint_line(ui, g, rect.left(), rect.top(), 16.0, t.c.text_muted);
    ui.add_space(4.0);
}

/// A section title: 22px / 500, `line-height: 1.25`,
/// `letter-spacing: -0.015em`, 12px below.
pub fn section_title(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let line_h = 22.0 * 1.25;
    let mut job = LayoutJob::single_section(
        s.to_string(),
        TextFormat {
            font_id: sans(22.0, Weight::Medium),
            color: t.c.text_primary,
            extra_letter_spacing: -0.015 * 22.0,
            ..Default::default()
        },
    );
    job.sections[0].format.line_height = Some(line_h);
    job.wrap.max_width = ui.available_width().max(1.0);
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, t.c.text_primary);
    ui.add_space(12.0);
}

/// A setting group's heading (title type, 8px above the card).
pub fn group_title(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let w = ui.available_width();
    let g = galley_wrapped(ui, s, Type::Title.font(), t.c.text_primary, w, 22.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, t.c.text_primary);
    ui.add_space(8.0);
}

/// A muted body paragraph (helper text).
pub fn paragraph(ui: &mut Ui, t: &ThemeTokens, s: &str, color: Color32) {
    let w = ui.available_width();
    let g = galley_wrapped(ui, s, Type::Body.font(), color, w, 13.0 * BODY_LINE);
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
    let _ = t;
}

/// Inline markup inside a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Plain,
    /// `<em>`.
    Italic,
    /// `<code>`: monospace on a `--hover-bg` chip.
    Code,
}

/// A wrapped 13px paragraph of styled spans on `line_height`.
pub fn spans(
    ui: &mut Ui,
    t: &ThemeTokens,
    parts: &[(&str, Span)],
    color: Color32,
    line_height: f32,
) {
    let w = ui.available_width();
    let mut job = LayoutJob::default();
    let mut after_code = false;
    for (text, span) in parts {
        let code = *span == Span::Code;
        let format = TextFormat {
            font_id: if code {
                mono(12.5, Weight::Regular)
            } else {
                sans(13.0, Weight::Regular)
            },
            color: if code { t.c.text_primary } else { color },
            italics: *span == Span::Italic,
            background: if code {
                t.c.hover_bg
            } else {
                Color32::TRANSPARENT
            },
            expand_bg: if code { 2.0 } else { 0.0 },
            line_height: Some(line_height),
            valign: egui::Align::Center,
            ..Default::default()
        };
        let lead = if code || after_code { 6.0 } else { 0.0 };
        job.append(text, lead, format);
        after_code = code;
    }
    job.wrap.max_width = w.max(1.0);
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// Split `a <code>b</code> c` into spans.
pub fn code_spans(s: &str) -> Vec<(&str, Span)> {
    s.split("<code>")
        .enumerate()
        .flat_map(|(i, part)| match part.split_once("</code>") {
            Some((code, rest)) if i > 0 => vec![(code, Span::Code), (rest, Span::Plain)],
            _ => vec![(part, Span::Plain)],
        })
        .filter(|(text, _)| !text.is_empty())
        .collect()
}

/// A red inline error line.
pub fn error_line(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    paragraph(ui, t, s, t.c.status_stopped);
    ui.add_space(8.0);
}

// ---------------------------------------------------------- highlight

fn highlight_id() -> Id {
    Id::unique("settings-row-highlight")
}

#[derive(Debug, Clone)]
struct Flash {
    /// The row asked for, then the one that reveals it when it is hidden.
    targets: Vec<&'static str>,
    at: f64,
    scroll: bool,
    born: u64,
    /// The first target has been drawn, so the fallback stays quiet.
    own: bool,
}

/// Flash a row (`data-highlight`, 1.8 s) and scroll it into view once.
/// `targets` is `registry::highlight_targets`.
pub fn set_highlight(ctx: &egui::Context, targets: Vec<&'static str>) {
    let flash = Flash {
        targets,
        at: ctx.input(|i| i.time),
        scroll: true,
        born: ctx.cumulative_frame_nr(),
        own: false,
    };
    ctx.data_mut(|d| d.insert_temp(highlight_id(), flash));
}

#[cfg(test)]
pub(super) fn is_highlighted(ui: &Ui, setting_id: &str) -> bool {
    highlighted(ui, setting_id, Rect::ZERO)
}

/// Is `setting_id` highlighted now; scroll to `rect` the first time.
fn highlighted(ui: &Ui, setting_id: &str, rect: Rect) -> bool {
    let now = ui.input(|i| i.time);
    let Some(mut flash) = ui.ctx().data(|d| d.get_temp::<Flash>(highlight_id())) else {
        return false;
    };
    let Some(rank) = flash.targets.iter().position(|t| *t == setting_id) else {
        return false;
    };
    if now - flash.at > 1.8 {
        ui.ctx().data_mut(|d| d.remove::<Flash>(highlight_id()));
        return false;
    }
    if rank == 0 {
        flash.own = true;
    } else if flash.own || ui.ctx().cumulative_frame_nr() <= flash.born {
        // The revealing row is drawn first: wait a frame to see whether
        // the row itself is there.
        ui.ctx().request_repaint();
        return false;
    }
    if flash.scroll {
        ui.scroll_to_rect(rect, Some(egui::Align::Center));
        flash.scroll = false;
    }
    let left = (1.8 - (now - flash.at)).max(0.0);
    ui.ctx().data_mut(|d| d.insert_temp(highlight_id(), flash));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(left));
    true
}

// -------------------------------------------------------------- rows

/// Row placement: page rows (16px 0, bottom divider) or card rows
/// (12px 16px, top divider between rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStyle {
    Page,
    /// Original .settingRow grid used by repository and diagnostics settings.
    Setting {
        pad: u8,
    },
    Card {
        first: bool,
    },
}

/// One setting row.
pub struct Row<'a> {
    /// Registry id (search highlight); empty for unregistered rows.
    pub id: &'a str,
    pub label: &'a str,
    pub description: Option<&'a str>,
    /// Shows the "Modified" tag (and Reset when `resettable`).
    pub modified: bool,
    pub resettable: bool,
    /// The control's width (CSS px), so the row can wrap like flexbox.
    pub control_w: f32,
    pub control_h: f32,
    /// Stack the control under the text (wide controls).
    pub stacked: bool,
    pub style: RowStyle,
}

impl<'a> Row<'a> {
    pub fn new(id: &'a str, label: &'a str) -> Self {
        Self {
            id,
            label,
            description: None,
            modified: false,
            resettable: true,
            control_w: SWITCH_W,
            control_h: SWITCH_H,
            stacked: false,
            style: RowStyle::Page,
        }
    }
    pub fn desc(mut self, d: &'a str) -> Self {
        self.description = Some(d);
        self
    }
    pub fn desc_opt(mut self, d: Option<&'a str>) -> Self {
        self.description = d;
        self
    }
    pub fn modified(mut self, m: bool) -> Self {
        self.modified = m;
        self
    }
    pub fn resettable(mut self, r: bool) -> Self {
        self.resettable = r;
        self
    }
    pub fn control(mut self, w: f32, h: f32) -> Self {
        self.control_w = w;
        self.control_h = h;
        self
    }
    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }
    pub fn setting_row(mut self) -> Self {
        self.style = RowStyle::Setting { pad: 20 };
        self
    }
    /// Keyboard rows use the same grid with 16px vertical padding.
    pub fn hotkey_row(mut self) -> Self {
        self.style = RowStyle::Setting { pad: 16 };
        self
    }
    /// Per-event notification rows use the same grid with 10px vertical padding.
    pub fn compact_setting_row(mut self) -> Self {
        self.style = RowStyle::Setting { pad: 10 };
        self
    }
    pub fn card(mut self, first: bool) -> Self {
        self.style = RowStyle::Card { first };
        self
    }
}

/// What happened in a row this frame.
#[derive(Debug, Default, Clone, Copy)]
pub struct RowOut {
    pub reset: bool,
}

/// Draw a row; `control` is laid out in a child `Ui` of exactly
/// `control_w × control_h`, vertically centred against the text block
/// (`align-items: center`), or under it when the row wraps.
pub fn row(ui: &mut Ui, t: &ThemeTokens, r: Row<'_>, control: impl FnOnce(&mut Ui)) -> RowOut {
    let mut out = RowOut::default();
    let full_w = ui.available_width();
    let setting_row = matches!(r.style, RowStyle::Setting { .. });
    let gap = if setting_row { 32. } else { 24. };
    let (pad_x, pad_y) = match r.style {
        RowStyle::Setting { pad } => (0., f32::from(pad)),
        RowStyle::Page => (0.0, 16.0),
        RowStyle::Card { .. } => (16.0, 12.0),
    };
    let inner_w = full_w - 2.0 * pad_x;
    // Wrap controls under the copy (280px basis) if they won't fit.
    let has_control = r.control_w > 0.0;
    // Grid (and keyboard) rows never wrap: the label narrows.
    // A very wide control still moves below rather than leave a sliver
    // (rather than overflow the page).
    let min_info = match r.style {
        RowStyle::Setting { pad: 16 } => 120.0,
        RowStyle::Setting { pad: 20 } => 170.0,
        _ => 280.0,
    };
    let wrap = r.stacked || (has_control && inner_w - r.control_w - gap < min_info);
    let info_w = if wrap || !has_control {
        inner_w
    } else {
        inner_w - r.control_w - gap
    };

    // Label line: label, then "Modified" + Reset (8px gaps).
    let label_g = galley_wrapped(
        ui,
        r.label,
        Type::BodyStrong.font(),
        t.c.text_primary,
        info_w,
        20.0,
    );
    let tag_g = r.modified.then(|| {
        galley(
            ui,
            tr("settings", "row_modified"),
            sans(11.0, Weight::Medium),
            t.c.text_muted,
        )
    });
    let reset_g = (r.modified && r.resettable).then(|| {
        galley(
            ui,
            tr("settings", "row_reset"),
            Type::Caption.font(),
            Color32::PLACEHOLDER,
        )
    });
    let desc_g = r
        .description
        .filter(|d| !d.is_empty())
        // A word ending within a pixel or two of the edge should fit; egui wraps a hair earlier.
        .map(|d| galley_wrapped(ui, d, Type::Body.font(), t.c.text_muted, info_w + 2.0, 20.0));
    let badge_w = tag_g.as_ref().map_or(0.0, |g| g.size().x + 20.0)
        + reset_g.as_ref().map_or(0.0, |g| g.size().x + 18.0);
    let wrap_badges = badge_w > 0.0 && label_g.size().x + badge_w > info_w;
    let title_h = label_g.size().y.max(20.);
    let desc_y = title_h
        + if wrap_badges { 20. } else { 0. }
        + if setting_row && desc_g.is_some() {
            2.
        } else {
            0.
        };
    let info_h = desc_y + desc_g.as_ref().map_or(0.0, |g| g.size().y);
    let content_h = if wrap {
        info_h + if has_control { 12.0 + r.control_h } else { 0.0 }
    } else {
        info_h.max(r.control_h)
    };
    let border = match r.style {
        RowStyle::Page | RowStyle::Setting { .. } => 1.0,
        RowStyle::Card { first } => {
            if first {
                0.0
            } else {
                1.0
            }
        }
    };
    let total_h = content_h + 2.0 * pad_y + border;
    let (rect, _) = ui.allocate_exact_size(vec2(full_w, total_h), Sense::hover());
    let body = match r.style {
        RowStyle::Page | RowStyle::Setting { .. } => {
            Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 1.0))
        }
        RowStyle::Card { .. } => {
            Rect::from_min_max(pos2(rect.left(), rect.top() + border), rect.max)
        }
    };
    if !r.id.is_empty() && highlighted(ui, r.id, rect) {
        let rr = match r.style {
            RowStyle::Page | RowStyle::Setting { .. } => radius(t.radii.md),
            RowStyle::Card { .. } => radius(0.0),
        };
        ui.painter().rect_filled(body, rr, t.c.selected_bg);
    }
    let painter = ui.painter().clone();
    match r.style {
        RowStyle::Page | RowStyle::Setting { .. } => {
            painter.hline(
                rect.x_range(),
                rect.bottom() - 0.5,
                Stroke::new(1.0, t.c.divider),
            );
        }
        RowStyle::Card { first: false } => {
            painter.hline(
                rect.x_range(),
                rect.top() + 0.5,
                Stroke::new(1.0, t.c.divider),
            );
        }
        RowStyle::Card { first: true } => {}
    }

    let left = body.left() + pad_x;
    let top = body.top() + pad_y;
    let info_top = if setting_row || wrap || info_h >= r.control_h {
        top
    } else {
        top + (content_h - info_h) / 2.0
    };
    // Label line.
    let mut x = left;
    let lw = label_g.size().x;
    painter.galley(pos2(x, info_top), label_g, t.c.text_primary);
    let badge_y = if wrap_badges {
        info_top + title_h
    } else {
        x += lw + 8.;
        info_top
    };
    if let Some(tag) = tag_g {
        let w = tag.size().x + 12.0;
        let tag_rect = Rect::from_min_size(pos2(x, badge_y + 2.0), vec2(w, 16.0));
        painter.rect_filled(tag_rect, radius(3.0), t.c.hover_bg);
        paint_line(ui, tag, x + 6.0, badge_y + 3.0, 14.0, t.c.text_muted);
        x += w + 8.0;
    }
    if let Some(reset) = reset_g {
        let w = reset.size().x + 10.0;
        let rr = Rect::from_min_size(pos2(x, badge_y + 2.0), vec2(w, 16.0));
        let resp = ui
            .interact(
                rr,
                Id::unique(("settings-reset", r.id, r.label)),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        let color = if resp.hovered() {
            painter.rect_filled(rr, radius(t.radii.md), t.c.hover_bg);
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        paint_line(ui, reset, x + 5.0, badge_y + 2.0, 16.0, color);
        super::a11y::button(
            &resp,
            &crate::i18n::tf("settings", "row_reset_aria", &[("label", &r.label)]),
        );
        out.reset = resp.clicked();
    }
    if let Some(d) = desc_g {
        painter.galley(pos2(left, info_top + desc_y), d, t.c.text_muted);
    }

    if has_control {
        let crect = if wrap {
            Rect::from_min_size(
                pos2(left, top + info_h + 12.0),
                vec2(r.control_w.min(inner_w), r.control_h),
            )
        } else {
            Rect::from_min_size(
                pos2(
                    body.right() - pad_x - r.control_w,
                    if setting_row {
                        top
                    } else {
                        top + (content_h - r.control_h) / 2.0
                    },
                ),
                vec2(r.control_w.min(inner_w), r.control_h),
            )
        };
        // A switch sits in a 24.8px line box in a setting row, at its bottom.
        let crect = if !setting_row && r.control_w == SWITCH_W && r.control_h == SWITCH_H {
            crect.translate(vec2(0.0, SWITCH_BASELINE))
        } else {
            crect
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(crect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        control(&mut child);
    }
    out
}

/// Optional title, then a Level-2 card whose rows use
/// [`RowStyle::Card`]. Leaves the `margin-bottom: 24px` under the group.
pub fn group<R>(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    if let Some(title) = title {
        group_title(ui, t, title);
    }
    let r = surface(ui, t, Level::Raised, 0.0, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(ui.available_width());
        add(ui)
    })
    .inner;
    ui.add_space(24.0);
    r
}

// ------------------------------------------------------------ controls

/// The neutral switch (36×20; on = `--text-primary` track).
pub fn switch(ui: &mut Ui, t: &ThemeTokens, on: bool) -> bool {
    let mut v = on;
    crate::ui::primitives::switch(ui, t, &mut v).changed()
}

pub(super) fn input_frame(ui: &Ui, t: &ThemeTokens, rect: Rect, focused: bool) {
    let painter = ui.painter();
    painter.rect(
        rect,
        radius(t.radii.md),
        t.c.chat_input_bg,
        Stroke::new(1.0, if focused { t.c.text_dim } else { t.c.divider }),
        StrokeKind::Inside,
    );
}

/// The width a [`select`] takes for these labels: that of
/// its widest option, floored at 200px.
pub fn select_width(ui: &Ui, labels: &[&str]) -> f32 {
    let widest = labels
        .iter()
        .map(|l| {
            galley(ui, l, sans(13.0, Weight::Regular), Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    (widest + 12.0 + 26.0 + 2.0).max(INPUT_MIN_W).ceil()
}

/// A select: closed it shows the current label and a filled
/// down triangle; open it is a Level-3 menu of the options. Returns the
/// picked value.
pub fn select<'v>(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    current: &str,
    options: &[(&'v str, &str)],
    width: f32,
) -> Option<&'v str> {
    select_sized(ui, t, id, current, options, vec2(width, INPUT_H))
}

pub fn select_sized<'v>(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    current: &str,
    options: &[(&'v str, &str)],
    size: Vec2,
) -> Option<&'v str> {
    let label = options
        .iter()
        .find(|(v, _)| *v == current)
        .map(|(_, l)| *l)
        .unwrap_or(current);
    let (resp, width) = select_closed(ui, t, id, label, size);
    let mut picked = None;
    egui::Popup::menu(&resp)
        .id(id)
        .width(width)
        .frame(
            egui::Frame::NONE
                .fill(t.c.surface_overlay)
                .stroke(Stroke::new(1.0, t.c.border_subtle))
                .corner_radius(radius(t.radii.md))
                .shadow(t.shadow_md.to_egui())
                .inner_margin(egui::Margin::same(4)),
        )
        .show(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (value, label) in options {
                        let selected = *value == current;
                        let (r, resp) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                        if resp.hovered() || selected {
                            ui.painter().rect_filled(
                                r,
                                radius(t.radii.sm),
                                if resp.hovered() {
                                    t.c.hover_bg
                                } else {
                                    t.c.selected_bg
                                },
                            );
                        }
                        let g = galley(ui, label, sans(13.0, Weight::Regular), t.c.text_primary);
                        paint_line(ui, g, r.left() + 8.0, r.top(), 26.0, t.c.text_primary);
                        if resp.clicked() {
                            picked = Some(*value);
                            ui.close();
                        }
                    }
                });
        });
    picked
}

/// The closed half of a [`select`] (its popup is `id`) and the width it took.
pub fn select_closed(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    label: &str,
    size: Vec2,
) -> (egui::Response, f32) {
    let width = size.x.min(ui.available_width()).max(1.0);
    let size = vec2(width, size.y);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    input_frame(ui, t, rect, open);
    let g = crate::ui::primitives::truncated(
        ui,
        label,
        sans(13.0, Weight::Regular),
        t.c.text_primary,
        width - 13.0 - 26.0,
    );
    paint_line(
        ui,
        g,
        rect.left() + 13.0,
        rect.top(),
        size.y,
        t.c.text_primary,
    );
    // The menu arrow: a filled triangle ~9×5, 10px from the edge.
    let c = pos2(rect.right() - 15.0, rect.center().y);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - 4.5, c.y - 2.5),
            pos2(c.x + 4.5, c.y - 2.5),
            pos2(c.x, c.y + 2.5),
        ],
        t.c.text_primary,
        Stroke::NONE,
    ));
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, t.radii.md, t);
    }
    (resp, width)
}

/// An 80px number input with a spin button. Edits are kept
/// in `buf` and committed on Enter / blur, or on a spin click, through the
/// returned value (already clamped to `min..=max`).
pub fn number_input(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    min: i64,
    max: i64,
) -> Option<i64> {
    let (rect, _) = ui.allocate_exact_size(vec2(80.0, INPUT_H), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    input_frame(ui, t, rect, focused);
    let text_rect = Rect::from_min_max(
        pos2(rect.left() + 13.0, rect.top() + 1.0),
        pos2(rect.right() - 22.0, rect.bottom() - 1.0),
    );
    // In a child, so the next widget follows the whole box, not the text.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(text_rect));
    let resp = child.put(
        text_rect,
        TextEdit::singleline(buf)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .font(sans(13.0, Weight::Regular))
            .text_color(t.c.text_primary),
    );
    // Spin button: ⌃ over ⌄, 1px strokes, 8px tall chevrons.
    let spin = Rect::from_min_max(
        pos2(rect.right() - 20.0, rect.top() + 3.0),
        pos2(rect.right() - 6.0, rect.bottom() - 3.0),
    );
    let up = Rect::from_min_max(spin.min, pos2(spin.right(), spin.center().y));
    let down = Rect::from_min_max(pos2(spin.left(), spin.center().y), spin.max);
    let stroke = Stroke::new(1.2, t.c.text_primary);
    let cx = spin.center().x;
    let p = ui.painter();
    p.line_segment(
        [
            pos2(cx - 3.5, up.center().y + 1.5),
            pos2(cx, up.center().y - 1.5),
        ],
        stroke,
    );
    p.line_segment(
        [
            pos2(cx, up.center().y - 1.5),
            pos2(cx + 3.5, up.center().y + 1.5),
        ],
        stroke,
    );
    p.line_segment(
        [
            pos2(cx - 3.5, down.center().y - 1.5),
            pos2(cx, down.center().y + 1.5),
        ],
        stroke,
    );
    p.line_segment(
        [
            pos2(cx, down.center().y + 1.5),
            pos2(cx + 3.5, down.center().y - 1.5),
        ],
        stroke,
    );
    let current = buf.trim().parse::<i64>().ok();
    // As in a number input: the arrows are for the pointer, not Tab stops, and
    // the keyboard steps with the arrow keys in the field.
    let up_r = ui.interact(up, id.with("up"), Sense::CLICK);
    let down_r = ui.interact(down, id.with("down"), Sense::CLICK);
    let (mut more, mut less) = (up_r.clicked(), down_r.clicked());
    if resp.has_focus() {
        ui.input_mut(|i| {
            more |= i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
            less |= i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
        });
    }
    if more || less {
        let base = current.unwrap_or(min);
        let next = if more { base + 1 } else { base - 1 }.clamp(min, max);
        *buf = next.to_string();
        return Some(next);
    }
    let commit = resp.lost_focus();
    if commit {
        return match current {
            Some(v) if (min..=max).contains(&v) => Some(v),
            _ => None,
        };
    }
    None
}

/// A text field; returns the response (commit on `lost_focus`).
pub fn text_field(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    text_field_sized(ui, t, id, buf, hint, vec2(width, INPUT_H))
}

pub fn text_field_sized(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    hint: &str,
    size: Vec2,
) -> Response {
    field(ui, t, id, buf, hint, size, sans(13.0, Weight::Regular))
}

/// A text field in the monospace family.
pub fn mono_field(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let size = vec2(width, INPUT_H);
    field(ui, t, id, buf, hint, size, mono(13.0, Weight::Regular))
}

fn field(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    hint: &str,
    size: Vec2,
    font: FontId,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    input_frame(ui, t, rect, focused);
    let inner = Rect::from_min_max(
        pos2(rect.left() + 13.0, rect.top() + 1.0),
        pos2(rect.right() - 13.0, rect.bottom() - 1.0),
    );
    ui.place(
        inner,
        TextEdit::singleline(buf)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .font(font.clone())
            .text_color(t.c.text_primary)
            .hint_text(egui::RichText::new(hint).font(font).color(t.c.text_dim)),
    )
}

/// A multi-line text area (`stacked` rows).
pub fn text_area(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    rows: usize,
    mono_font: bool,
    placeholder: &str,
) -> Response {
    let w = ui.available_width();
    // A three-row monospace text area is 80px tall.
    let h = if mono_font && rows == 3 {
        80.0
    } else {
        rows as f32 * 20.0 + 10.0
    };
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    input_frame(ui, t, rect, focused);
    let font = if mono_font {
        mono(12.5, Weight::Regular)
    } else {
        sans(13.0, Weight::Regular)
    };
    let inner = rect.shrink2(vec2(12.0, 5.0));
    let mut field = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    field.shrink_clip_rect(inner);
    let out = egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .max_height(inner.height())
        .min_scrolled_height(0.)
        .auto_shrink([false, false])
        .show(&mut field, |ui| {
            ui.add_sized(
                inner.size(),
                TextEdit::multiline(buf)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_rows(rows)
                    .hint_text(
                        egui::RichText::new(placeholder)
                            .font(font.clone())
                            .color(t.c.text_dim),
                    )
                    .font(font)
                    .text_color(t.c.text_primary),
            )
        })
        .inner;
    if mono_font && rows == 3 {
        // The inline `<textarea>` leaves its baseline gap below.
        ui.add_space(4.0);
    }
    out
}

/// A filter chip in toggle mode (tag radius, optional mono count).
pub fn filter_chip(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    count: Option<usize>,
    selected: bool,
) -> Response {
    let lg = galley(ui, label, Type::Caption.font(), Color32::PLACEHOLDER);
    let cg = count.map(|c| {
        galley(
            ui,
            &c.to_string(),
            mono(11.5, Weight::Regular),
            Color32::PLACEHOLDER,
        )
    });
    let w = 8.0 + lg.size().x + cg.as_ref().map_or(0.0, |g| 4.0 + g.size().x) + 8.0 + 2.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w.ceil(), 24.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let hovered = resp.hovered();
    let (bg, border, fg, count_c) = if selected {
        let wash = crate::ui::chrome::text_wash(t, 0.10);
        (
            wash,
            Color32::TRANSPARENT,
            t.c.text_primary,
            t.c.text_primary,
        )
    } else if hovered {
        (
            t.c.hover_bg,
            t.c.border_subtle,
            t.c.text_primary,
            t.c.text_dim,
        )
    } else {
        (
            Color32::TRANSPARENT,
            t.c.border_subtle,
            t.c.text_muted,
            t.c.text_dim,
        )
    };
    let p = ui.painter();
    p.rect(
        rect,
        radius(t.radii.xs),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 9.0;
    let lw = lg.size().x;
    paint_line(ui, lg, x, rect.top() + 4.0, 16.0, fg);
    x += lw + 4.0;
    if let Some(cg) = cg {
        paint_line(ui, cg, x, rect.top() + 4.0, 16.0, count_c);
    }
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, t.radii.xs, t);
    }
    resp
}

/// The settings toolbar's search field: 36px, search glyph at 12px, text at
/// 34px, `--chat-input-bg`, 1px `--divider`, focus ring when focused.
pub fn search_field(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    buf: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
    let p = ui.painter().clone();
    p.rect(
        rect,
        radius(t.radii.md),
        t.c.chat_input_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    crate::ui::icons::paint(
        &p,
        Rect::from_min_size(
            pos2(rect.left() + 12.0, rect.top() + 11.0),
            vec2(14.0, 14.0),
        ),
        "search",
        t.c.text_muted,
    );
    let inner = Rect::from_min_max(
        pos2(rect.left() + 35.0, rect.top() + 1.0),
        pos2(
            rect.right() - if width < 280. { 12. } else { 57. },
            rect.bottom() - 1.0,
        ),
    );
    let resp = ui.put(
        inner,
        TextEdit::singleline(buf)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .font(sans(13.0, Weight::Regular))
            .text_color(t.c.text_primary)
            .hint_text(crate::ui::primitives::text(hint, Type::Body, t.c.text_dim)),
    );
    if resp.has_focus() {
        // Focus ring: a 2px outline offset by 2, over a
        // 2px shadow of accent at 50% that fills the
        // offset gap.
        let a = t.c.accent_primary;
        p.rect_stroke(
            rect.expand(1.0),
            radius(t.radii.md + 1.0),
            Stroke::new(
                2.0,
                Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), 128),
            ),
            StrokeKind::Middle,
        );
        paint_focus_ring(&p, rect, t.radii.md, t);
    }
    resp
}

/// A small ghost button (Button `ghost` `sm`): 26px, 8px padding,
/// caption text.
pub fn ghost_button(ui: &mut Ui, t: &ThemeTokens, label: &str) -> Response {
    crate::ui::primitives::Button::ghost(label)
        .small()
        .show(ui, t)
}

/// Paint a Level-2 card background (raised + border + edge highlight)
/// under `rect`; for sections that lay cards out by hand.
pub fn paint_card(ui: &Ui, t: &ThemeTokens, rect: Rect) {
    let p = ui.painter();
    p.rect(
        rect,
        radius(t.radii.lg),
        t.c.surface_raised,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    paint_edge_highlight(p, rect, t.radii.lg, t.c.edge_highlight);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_spans_split_the_tagged_runs() {
        assert_eq!(
            code_spans("a (<code>.env</code>, <code>x</code>) b"),
            [
                ("a (", Span::Plain),
                (".env", Span::Code),
                (", ", Span::Plain),
                ("x", Span::Code),
                (") b", Span::Plain),
            ]
        );
        assert_eq!(code_spans("plain"), [("plain", Span::Plain)]);
    }

    #[test]
    fn repository_row_matches_the_top_aligned_select_and_stacks_on_narrow_windows() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let theme = themes.get(crate::theme::DEFAULT_LIGHT);
        for width in [760., 246., 165.] {
            let mut control = Rect::NOTHING;
            let mut height = 0.;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 540.))),
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let top = ui.cursor().top();
                    row(
                        ui,
                        &theme,
                        Row::new("", "Remote origin")
                            .setting_row()
                            .desc("Where should we push, pull, and create PRs?")
                            .control(200., INPUT_H),
                        |ui| {
                            control = ui.max_rect();
                        },
                    );
                    height = ui.cursor().top() - top;
                },
            );
            out.textures_delta.clear();
            if width == 760. {
                assert_eq!(control.top(), 20.);
                assert_eq!(control.right(), width);
                assert_eq!(height, 83.);
            } else {
                assert!(control.top() >= 20. + 42. + 12.);
                assert_eq!(control.left(), 0.);
                assert_eq!(control.width(), width.min(200.));
                assert_eq!(height, control.bottom() + 21.);
            }
        }
    }
}
