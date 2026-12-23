//! The card every drawn block sits in: a level 2 surface with a glyph + caption header,
//! Copy and View-source actions, a body and an optional footer. Plus the
//! error frame and the streaming skeleton.

use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{
    Color32, FontId, Frame, Galley, Id, Margin, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use claudette::documents::blocks::BlockKind;

use crate::i18n::{interpolate, word};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::markdown;
use crate::ui::primitives::{paint_edge_highlight, radius, truncated};

pub const HEADER_H: f32 = 36.0;
const COPIED_FOR: f64 = 1.5;

/// The header glyph of each kind (`KIND_GLYPH`).
pub fn kind_glyph(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Metrics => "usage",
        BlockKind::Chart => "activity",
        BlockKind::Table => "file-sheet",
        BlockKind::Status => "lines",
        BlockKind::Callout => "flag",
        BlockKind::Choice => "fork",
        BlockKind::Decision => "check",
        BlockKind::Plan => "schedule",
        BlockKind::Compare => "compare",
        BlockKind::Annotate => "pin",
        BlockKind::Code => "code",
    }
}

/// `rich_block_failed_<kind>`.
pub fn failed_caption(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Metrics => word!("chat", "rich_block_failed_metrics"),
        BlockKind::Chart => word!("chat", "rich_block_failed_chart"),
        BlockKind::Table => word!("chat", "rich_block_failed_table"),
        BlockKind::Status => word!("chat", "rich_block_failed_status"),
        BlockKind::Callout => word!("chat", "rich_block_failed_callout"),
        BlockKind::Choice => word!("chat", "rich_block_failed_choice"),
        BlockKind::Decision => word!("chat", "rich_block_failed_decision"),
        BlockKind::Plan => word!("chat", "rich_block_failed_plan"),
        BlockKind::Compare => word!("chat", "rich_block_failed_compare"),
        BlockKind::Annotate => word!("chat", "rich_block_failed_annotate"),
        BlockKind::Code => word!("chat", "rich_block_failed_code"),
    }
}

/// `rich_block_drawing_<kind>`.
pub fn drawing_caption(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Metrics => word!("chat", "rich_block_drawing_metrics"),
        BlockKind::Chart => word!("chat", "rich_block_drawing_chart"),
        BlockKind::Table => word!("chat", "rich_block_drawing_table"),
        BlockKind::Status => word!("chat", "rich_block_drawing_status"),
        BlockKind::Callout => word!("chat", "rich_block_drawing_callout"),
        BlockKind::Choice => word!("chat", "rich_block_drawing_choice"),
        BlockKind::Decision => word!("chat", "rich_block_drawing_decision"),
        BlockKind::Plan => word!("chat", "rich_block_drawing_plan"),
        BlockKind::Compare => word!("chat", "rich_block_drawing_compare"),
        BlockKind::Annotate => word!("chat", "rich_block_drawing_annotate"),
        BlockKind::Code => word!("chat", "rich_block_drawing_code"),
    }
}

/// Wrapped text laid out at `width`.
pub fn wrap(ui: &Ui, s: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple(s.to_string(), font, color, width.max(1.0));
    job.wrap.break_anywhere = false;
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Allocate and paint wrapped text at the cursor; returns its rect.
pub fn paragraph(ui: &mut Ui, s: &str, font: FontId, color: Color32) -> Rect {
    let g = wrap(ui, s, font, color, ui.available_width());
    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(r.min, g, color);
    r
}

/// A 22×22 header action: `--text-muted`, `--hover-bg` wash when hovered
/// or pressed.
pub fn action(
    ui: &Ui,
    t: &ThemeTokens,
    rect: Rect,
    id: Id,
    glyph: &str,
    tip: &str,
    on: bool,
) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let lit = on || resp.hovered();
    let p = ui.painter();
    if lit {
        p.rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
    }
    icons::paint(
        p,
        Rect::from_center_size(rect.center(), vec2(14.0, 14.0)),
        glyph,
        if lit {
            t.c.text_primary
        } else {
            t.c.text_muted
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
}

/// What the header says.
pub struct Caption {
    pub text: String,
    /// Dim mono text after the caption (the code block's `@ sha · lines`).
    pub meta: Option<String>,
}

impl From<&str> for Caption {
    fn from(s: &str) -> Self {
        Self {
            text: s.to_string(),
            meta: None,
        }
    }
}

impl From<String> for Caption {
    fn from(text: String) -> Self {
        Self { text, meta: None }
    }
}

/// The view-source fallback: the fence body (or the document block's JSON).
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub lang: &'a str,
    pub text: &'a str,
}

fn surface<R>(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(12.0);
    let w = ui.available_width();
    let inner = Frame::NONE
        .fill(t.c.surface_raised)
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.lg))
        .show(ui, |ui| {
            ui.set_width(w - 2.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), add)
                .inner
        });
    paint_edge_highlight(
        ui.painter(),
        inner.response.rect,
        t.radii.lg,
        t.c.edge_highlight,
    );
    ui.add_space(12.0);
    inner.inner
}

/// Paint the header row; returns the rect left for actions (right edge).
fn header(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    glyph_color: Color32,
    caption: &Caption,
    actions_w: f32,
) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    let p = ui.painter();
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.data_track),
    );
    let gx = rect.left() + 12.0;
    icons::paint(
        p,
        Rect::from_min_size(pos2(gx, rect.center().y - 7.0), vec2(14.0, 14.0)),
        glyph,
        glyph_color,
    );
    let font = sans(Type::Caption.size(), Weight::Medium);
    let x = gx + 14.0 + 8.0;
    let room = (rect.right() - 12.0 - actions_w - x).max(10.0);
    let g = truncated(ui, &caption.text, font.clone(), t.c.text_muted, room);
    let cw = g.size().x;
    p.galley(
        pos2(x, rect.center().y - g.size().y / 2.0),
        g,
        t.c.text_muted,
    );
    if let Some(meta) = &caption.meta {
        let left = room - cw - 6.0;
        if left > 20.0 {
            let g = truncated(
                ui,
                meta,
                mono(Type::Caption.size(), Weight::Regular),
                t.c.text_dim,
                left,
            );
            p.galley(
                pos2(x + cw + 6.0, rect.center().y - g.size().y / 2.0),
                g,
                t.c.text_dim,
            );
        }
    }
    rect
}

/// The footer row: a `--data-track` hairline, 8×16 padding, caption text.
pub fn footer(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui)) {
    let top = ui.cursor().top();
    let r = ui.max_rect();
    ui.painter()
        .hline(r.x_range(), top + 0.5, Stroke::new(1.0, t.c.data_track));
    Frame::NONE
        .inner_margin(Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(12.0, 4.0);
            ui.horizontal_wrapped(add);
        });
}

/// Caption-sized footer text.
pub fn foot_text(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    crate::ui::primitives::label(
        ui,
        crate::ui::primitives::text_font(
            s,
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_muted,
        ),
    );
}

/// `SourceLine`: "from X" (or "No source given") then mono "· as of Y".
pub fn source_line(ui: &mut Ui, t: &ThemeTokens, source: Option<&str>, as_of: Option<&str>) {
    match source {
        Some(s) => foot_text(
            ui,
            t,
            &interpolate(word!("chat", "rich_block_source_from"), &[("source", &s)]),
        ),
        None => foot_text(ui, t, word!("chat", "rich_block_no_source")),
    }
    if let Some(d) = as_of {
        crate::ui::primitives::label(
            ui,
            crate::ui::primitives::text_font(
                format!(
                    "· {}",
                    interpolate(word!("chat", "rich_block_as_of"), &[("date", &d)])
                ),
                mono(Type::Caption.size(), Weight::Regular),
                t.c.text_muted,
            ),
        );
    }
}

/// A footer link button (`.link`: `--accent-text`).
pub fn link(ui: &mut Ui, t: &ThemeTokens, s: &str) -> egui::Response {
    let font = sans(Type::Caption.size(), Weight::Medium);
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), font, t.c.accent_text);
    let (r, resp) = ui.allocate_exact_size(g.size(), Sense::click());
    let color = if resp.hovered() {
        t.c.text_primary
    } else {
        t.c.accent_text
    };
    ui.painter().galley(r.min, g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub struct BlockFrame<'a> {
    pub kind: BlockKind,
    pub caption: Caption,
    pub source: Source<'a>,
    /// Text the copy action puts on the clipboard (built on click).
    pub copy: Option<&'a dyn Fn() -> String>,
    pub id: Id,
}

impl BlockFrame<'_> {
    pub fn show(
        self,
        ui: &mut Ui,
        t: &ThemeTokens,
        body: impl FnOnce(&mut Ui),
        foot: Option<&mut dyn FnMut(&mut Ui)>,
    ) {
        let src_id = self.id.with("view-source");
        let copied_id = self.id.with("copied-at");
        let mut show_source = ui.data(|d| d.get_temp::<bool>(src_id)).unwrap_or(false);
        // Scroll areas inside the body take their ids from this scope, so
        // two tables in one message never clash.
        let scope = self.id;
        ui.push_id(scope, |ui| {
            surface(ui, t, |ui| {
                let n = if self.copy.is_some() { 2.0 } else { 1.0 };
                let actions_w = n * 22.0 + (n - 1.0) * 4.0;
                let rect = header(
                    ui,
                    t,
                    kind_glyph(self.kind),
                    t.c.text_muted,
                    &self.caption,
                    actions_w,
                );
                let mut x = rect.right() - 12.0 - 22.0;
                let y = rect.center().y - 11.0;
                let src = action(
                    ui,
                    t,
                    Rect::from_min_size(pos2(x, y), vec2(22.0, 22.0)),
                    src_id.with("btn"),
                    "code",
                    if show_source {
                        word!("chat", "rich_block_hide_source")
                    } else {
                        word!("chat", "rich_block_view_source")
                    },
                    show_source,
                );
                if src.clicked() {
                    show_source = !show_source;
                    ui.data_mut(|d| d.insert_temp(src_id, show_source));
                }
                if let Some(copy) = self.copy {
                    x -= 26.0;
                    let now = ui.input(|i| i.time);
                    let at = ui.data(|d| d.get_temp::<f64>(copied_id));
                    let fresh = at.is_some_and(|a| now - a < COPIED_FOR);
                    let r = action(
                        ui,
                        t,
                        Rect::from_min_size(pos2(x, y), vec2(22.0, 22.0)),
                        copied_id.with("btn"),
                        if fresh { "check" } else { "copy" },
                        if fresh {
                            word!("chat", "rich_block_copied")
                        } else {
                            word!("chat", "rich_block_copy")
                        },
                        false,
                    );
                    if r.clicked() {
                        ui.ctx().copy_text(copy());
                        ui.data_mut(|d| d.insert_temp(copied_id, now));
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs_f64(COPIED_FOR));
                    } else if fresh {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs_f64(
                                COPIED_FOR - (now - at.unwrap_or(now)),
                            ));
                    }
                }
                if show_source {
                    source_view(ui, t, self.source, self.id);
                    return;
                }
                Frame::NONE
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 14,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        body(ui);
                    });
                if let Some(f) = foot {
                    footer(ui, t, f);
                }
            })
        });
    }
}

fn source_view(ui: &mut Ui, t: &ThemeTokens, source: Source, id: Id) {
    Frame::NONE
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            markdown::code_block(ui, t, source.lang, source.text, id.with("source"));
        });
}

/// Shown in place of a block that didn't validate (or whose file didn't
/// load): the error naming the field, then the source as a code block.
pub fn error_frame(
    ui: &mut Ui,
    t: &ThemeTokens,
    kind: BlockKind,
    error: &str,
    source: Source,
    id: Id,
) {
    surface(ui, t, |ui| {
        header(
            ui,
            t,
            "warning",
            t.c.text_muted,
            &failed_caption(kind).into(),
            0.0,
        );
        let top = ui.cursor().top();
        Frame::NONE
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                paragraph(
                    ui,
                    error,
                    mono(Type::Caption.size(), Weight::Regular),
                    t.c.diff_removed_text,
                );
            });
        let bottom = ui.cursor().top();
        let r = ui.max_rect();
        if bottom > top {
            ui.painter()
                .hline(r.x_range(), bottom - 0.5, Stroke::new(1.0, t.c.data_track));
        }
        source_view(ui, t, source, id);
    });
}

const SKELETON_BARS: [f32; 6] = [38.0, 52.0, 46.0, 64.0, 58.0, 72.0];

/// Placeholder while the fence is still streaming in.
pub fn skeleton(ui: &mut Ui, t: &ThemeTokens, kind: BlockKind) {
    surface(ui, t, |ui| {
        header(
            ui,
            t,
            kind_glyph(kind),
            t.c.text_muted,
            &drawing_caption(kind).into(),
            0.0,
        );
        Frame::NONE
            .inner_margin(Margin {
                left: 16,
                right: 16,
                top: 14,
                bottom: 14,
            })
            .show(ui, |ui| {
                let w = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(vec2(w, 120.0), Sense::hover());
                let inner = rect.shrink2(vec2(8.0, 0.0));
                let n = SKELETON_BARS.len() as f32;
                let bw = (inner.width() - 10.0 * (n - 1.0)) / n;
                for (i, h) in SKELETON_BARS.iter().enumerate() {
                    let x = inner.left() + i as f32 * (bw + 10.0);
                    let bh = inner.height() * h / 100.0;
                    ui.painter().rect_filled(
                        Rect::from_min_max(
                            pos2(x, inner.bottom() - bh),
                            pos2(x + bw, inner.bottom()),
                        ),
                        radius(2.0),
                        t.c.data_track,
                    );
                }
            });
    });
}

/// A message inside a body (loading, empty table, unavailable file).
pub fn body_note(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    paragraph(
        ui,
        s,
        sans(Type::Body.size(), Weight::Regular),
        t.c.text_muted,
    );
}

/// A pill badge (`Recommended`): 1px `--text-separator`, muted micro text.
pub fn badge(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let font = sans(Type::Micro.size(), Weight::Medium);
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), font, t.c.text_muted);
    let (r, _) = ui.allocate_exact_size(g.size() + vec2(12.0, 2.0), Sense::hover());
    ui.painter().rect(
        r,
        radius(999.0),
        Color32::TRANSPARENT,
        Stroke::new(1.0, t.c.text_separator),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(r.min + vec2(6.0, 1.0), g, t.c.text_muted);
}
