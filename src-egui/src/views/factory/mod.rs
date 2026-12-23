//! Software Factory views: the repository Portfolio, the factory frame
//! (header, tabs, worker breadcrumb), Overview, Board, Tracks, the review
//! loop, proposals, recipe and report tabs, the task drawer and the setup
//! sheet. Shared widgets (Panel, pills, meters, links) live here.

pub mod backlog_drag;
mod board;
pub mod drawer;
pub mod frame;
mod harness;
mod lead_ask;
mod lead_decisions;
pub mod live_controls;
mod loop_issues;
pub mod model;
pub mod overview;
pub mod portfolio;
pub mod proposals;
pub mod recipe_view;
pub mod report;
pub mod review_level;
pub mod review_loop;
mod review_setup;
mod rounds;
mod run_history;
mod run_report;
pub mod setup_sheet;
pub mod sidebar;
mod tile_heights;
pub mod tracks;

use egui::{
    Align, Color32, Frame, Id, Layout, Margin, Response, Sense, Stroke, StrokeKind, TextEdit, Ui,
    pos2, vec2,
};

use crate::factory_state::FactoryAction;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::primitives::{label, paint_edge_highlight, radius, text, text_font, truncated};

/// Queue a factory action.
pub fn act(s: &mut AppState, a: FactoryAction) {
    s.act(Action::Factory(a));
}

/// Semantic tone for pills and notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Info,
    Muted,
}

/// `(bg, border, fg)` for a tone.
pub fn tone_colors(t: &ThemeTokens, tone: Tone) -> (Color32, Color32, Color32) {
    match tone {
        Tone::Success => (
            t.c.accent_success_bg,
            t.c.accent_success_border,
            t.c.accent_success,
        ),
        Tone::Warning => (
            t.c.accent_warning_bg,
            t.c.accent_warning_border,
            t.c.accent_warning,
        ),
        Tone::Info => (t.c.accent_info_bg, t.c.accent_info_border, t.c.accent_info),
        Tone::Muted => (Color32::TRANSPARENT, t.c.border_subtle, t.c.text_muted),
    }
}

pub fn status_tone(s: claudette::model::FactoryStatus) -> Tone {
    use claudette::model::FactoryStatus as F;
    match s {
        F::Active => Tone::Success,
        F::Paused => Tone::Warning,
        F::Completed => Tone::Info,
        F::Archived => Tone::Muted,
    }
}

/// A pill badge: radius pill, 1px border, 11px text, 1/8 padding.
pub fn pill(ui: &mut Ui, t: &ThemeTokens, s: &str, tone: Tone) -> Response {
    bounded_pill(ui, t, s, tone, f32::INFINITY)
}

fn bounded_pill(ui: &mut Ui, t: &ThemeTokens, s: &str, tone: Tone, width: f32) -> Response {
    let (bg, border, fg) = tone_colors(t, tone);
    let g = truncated(ui, s, sans(11., Weight::Medium), fg, (width - 16.).max(1.));
    let size = vec2(g.size().x + 16.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        radius(t.radii.pill),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0),
        g,
        fg,
    );
    resp
}

/// A small neutral chip (`.chip`): `--hover-bg`, radius sm, caption.
pub fn chip(ui: &mut Ui, t: &ThemeTokens, s: &str) -> Response {
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), sans(11.0, Weight::Medium), t.c.text_muted);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 12.0, 18.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
    ui.painter().galley(
        pos2(rect.left() + 6.0, rect.center().y - g.size().y / 2.0),
        g,
        t.c.text_muted,
    );
    resp
}

/// `Meter`: 4px track (`--hover-bg`) with a `--text-muted` fill.
pub fn meter(ui: &mut Ui, t: &ThemeTokens, frac: f32, width: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(width.max(24.0), 12.0), Sense::hover());
    let bar = egui::Rect::from_min_size(
        pos2(rect.left(), rect.center().y - 2.0),
        vec2(rect.width(), 4.0),
    );
    ui.painter().rect_filled(bar, radius(4.0), t.c.hover_bg);
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let fill = egui::Rect::from_min_size(bar.min, vec2(bar.width() * f, 4.0));
        ui.painter().rect_filled(fill, radius(4.0), t.c.text_muted);
    }
    resp
}

/// A text button that underlines on hover.
pub fn link(ui: &mut Ui, t: &ThemeTokens, s: &str, color: Color32, ty: Type) -> Response {
    let _ = t;
    let resp = ui
        .add(egui::Label::new(text(s, ty, color)).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        let r = resp.rect;
        ui.painter()
            .hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0, color));
    }
    resp
}

/// One-line truncated text at `width`.
pub fn line(ui: &mut Ui, s: &str, ty: Type, color: Color32, width: f32) -> Response {
    let g = truncated(ui, s, ty.font(), color, width);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x, ty.line_height()), Sense::hover());
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    resp
}

/// Mono metadata text (`--type-meta`).
pub fn meta(ui: &mut Ui, s: impl Into<String>, color: Color32) -> Response {
    label(
        ui,
        text_font(s, mono(Type::Meta.size(), Weight::Regular), color),
    )
}

/// A wrapping paragraph.
pub fn para(ui: &mut Ui, s: impl Into<String>, ty: Type, color: Color32) -> Response {
    ui.add(egui::Label::new(text(s, ty, color)).wrap())
}

/// The recipe dialog's `.hint`: wrapped 11px regular muted text.
pub fn hint(ui: &mut Ui, t: &ThemeTokens, s: impl Into<String>) -> Response {
    let font = sans(Type::Micro.size(), Weight::Regular);
    let text = crate::ui::primitives::text_font(s, font, t.c.text_muted);
    ui.add(egui::Label::new(text).wrap())
}

pub fn glyph(ui: &mut Ui, t: &ThemeTokens, state: AgentState, big: bool) -> Response {
    agent_status::agent_status(
        ui,
        t,
        state,
        if big { GlyphSize::X2 } else { GlyphSize::X1 },
    )
}

/// `Panel`: a Level 2 surface with a 12/16 header row (glyph, title,
/// count, right-aligned note) over a bottom border, then the body.
pub fn panel(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: &str,
    state: Option<AgentState>,
    count: Option<String>,
    note: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    panel_with_icon(ui, t, title, state, None, count, note, body);
}

/// [`panel`] with an icon before the title.
#[allow(clippy::too_many_arguments)]
pub fn panel_with_icon(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: &str,
    state: Option<AgentState>,
    icon: Option<&str>,
    count: Option<String>,
    note: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width();
    let inner = Frame::NONE
        .fill(t.c.surface_raised)
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.lg))
        .show(ui, |ui| {
            ui.set_width(width - 2.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            Frame::NONE
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.set_min_height(20.0);
                        if let Some(name) = icon {
                            let (at, _) = ui.allocate_exact_size(vec2(14., 14.), Sense::hover());
                            crate::ui::icons::paint(ui.painter(), at, name, t.c.text_muted);
                        }
                        if let Some(st) = state {
                            glyph(ui, t, st, false);
                        }
                        label(ui, text(title, Type::BodyStrong, t.c.text_primary));
                        if let Some(c) = count {
                            label(
                                ui,
                                text_font(c, mono(12.0, Weight::Regular), t.c.text_muted),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), note);
                    });
                });
            crate::ui::primitives::divider(ui, t.c.border_subtle);
            ui.vertical(body);
        });
    paint_edge_highlight(
        ui.painter(),
        inner.response.rect,
        t.radii.lg,
        t.c.edge_highlight,
    );
}

/// A Panel body row with 12/16 padding and a top border (except the first).
pub fn row<R>(ui: &mut Ui, t: &ThemeTokens, first: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    if !first {
        crate::ui::primitives::divider(ui, t.c.divider);
    }
    Frame::NONE
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The empty-state line inside a Panel body.
pub fn panel_empty(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    row(ui, t, true, |ui| {
        para(ui, s, Type::Body, t.c.text_dim);
    });
}

/// Multiline input in `--chat-input-bg`, radius sm, 1px border.
pub fn text_area(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut String,
    hint: &str,
    id: Id,
    rows: usize,
    width: f32,
) -> Response {
    let focused = ui.memory(|m| m.has_focus(id));
    Frame::NONE
        .fill(t.c.chat_input_bg)
        .stroke(Stroke::new(
            1.0,
            if focused { t.c.focus_ring } else { t.c.divider },
        ))
        .corner_radius(radius(t.radii.sm))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.add(
                TextEdit::multiline(value)
                    .id(id)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_rows(rows)
                    .desired_width(width - 18.0)
                    .font(sans(Type::Body.size(), Weight::Regular))
                    .text_color(t.c.text_primary)
                    .hint_text(text(hint, Type::Body, t.c.text_dim)),
            )
        })
        .inner
}

/// A labelled field: 11px muted label above `add`.
pub fn field<R>(ui: &mut Ui, t: &ThemeTokens, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    label(ui, text(name, Type::Micro, t.c.text_muted));
    ui.add_space(4.0);
    let r = add(ui);
    ui.add_space(10.0);
    r
}

/// A scroll pane with the given padding (`.pane`).
pub fn pane(ui: &mut Ui, id: &str, pad_x: f32, pad_y: f32, add: impl FnOnce(&mut Ui)) {
    // The viewport width, read before the scroll area: inside a horizontally
    // scrolling area `available_width` grows to the widest content seen, so
    // one wide child (the board) would widen everything after it.
    let width = (ui.available_width() - 2.0 * pad_x).max(0.0);
    egui::ScrollArea::both()
        .id_salt(("factory-pane", id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin {
                    left: pad_x as i8,
                    right: pad_x as i8,
                    top: pad_y as i8,
                    bottom: 32,
                })
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    add(ui);
                });
        });
}

/// The inline refusal line under a header or form.
pub fn refused(ui: &mut Ui, t: &ThemeTokens, s: &AppState, factory_id: &str) {
    if let Some(e) = s.factory.refused.get(factory_id) {
        ui.add_space(4.0);
        para(ui, e.clone(), Type::Caption, t.c.status_stopped);
    }
}

/// Loading / error / empty placeholder for a view whose snapshot is absent.
/// An accessible name for a painted or unlabelled control.
pub(super) fn named(resp: Response, name: String) -> Response {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name.clone()));
    resp
}

/// Names a control without changing its role.
pub(super) fn relabel(resp: &Response, name: String) {
    resp.ctx
        .accesskit_node_builder(resp.id, |node| node.set_label(name));
}

/// A failed refresh over data already on screen, with its retry.
pub fn stale_error(ui: &mut Ui, t: &ThemeTokens, s: &mut AppState, fid: &str, key: &'static str) {
    let Some(e) = s.factory.snapshots.get(fid).and_then(|l| l.error.clone()) else {
        return;
    };
    let message = crate::i18n::tf("factory", key, &[("message", &e)]);
    para(ui, message, Type::Body, t.c.status_stopped);
    let retry = crate::i18n::t("factory", "board.retry");
    if crate::ui::primitives::Button::new(retry)
        .small()
        .show(ui, t)
        .clicked()
    {
        act(s, FactoryAction::Refresh(fid.to_string()));
    }
    ui.add_space(12.0);
}

pub fn loading_or_error(ui: &mut Ui, t: &ThemeTokens, s: &mut AppState, factory_id: &str) {
    let l = s.factory.snapshots.get(factory_id);
    let err = l.and_then(|l| l.error.clone());
    ui.add_space(24.0);
    ui.vertical_centered(|ui| match err {
        Some(e) => {
            para(
                ui,
                crate::i18n::tf("factory", "board.load_error", &[("message", &e)]),
                Type::Body,
                t.c.status_stopped,
            );
            ui.add_space(8.0);
            if crate::ui::primitives::Button::new(crate::i18n::t("factory", "board.retry"))
                .small()
                .show(ui, t)
                .clicked()
            {
                act(s, FactoryAction::Refresh(factory_id.to_string()));
            }
        }
        None => {
            para(
                ui,
                crate::i18n::t("factory", "loading"),
                Type::Body,
                t.c.text_muted,
            );
        }
    });
}

/// Two side-by-side columns (`grid-template-columns: Afr Bfr`, gap 20),
/// stacked below `stack_below` px of width.
pub fn two_cols<T>(
    ui: &mut Ui,
    state: &mut T,
    left_frac: f32,
    stack_below: f32,
    left: impl FnOnce(&mut Ui, &mut T),
    right: impl FnOnce(&mut Ui, &mut T),
) {
    let w = ui.available_width();
    if w < stack_below {
        left(ui, state);
        ui.add_space(20.0);
        right(ui, state);
        return;
    }
    let gap = 20.0;
    let lw = ((w - gap) * left_frac).floor();
    let rw = w - gap - lw;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.allocate_ui_with_layout(vec2(lw, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(lw);
            left(ui, state)
        });
        ui.add_space(gap);
        ui.allocate_ui_with_layout(vec2(rw, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(rw);
            right(ui, state)
        });
    });
}

/// `StatTile`: caption, mono 28px metric, optional context line, as a
/// Level 2 surface `width` wide.
pub fn tile(
    ui: &mut Ui,
    t: &ThemeTokens,
    width: f32,
    caption: &str,
    metric: &str,
    context: Option<(String, Color32)>,
    extra: impl FnOnce(&mut Ui),
) {
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        crate::ui::primitives::surface(ui, t, crate::ui::primitives::Level::Raised, 16.0, |ui| {
            ui.set_width(width - 34.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            label(ui, text(caption, Type::Caption, t.c.text_muted));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                label(ui, text(metric, Type::Metric, t.c.text_primary));
                extra(ui);
            });
            if let Some((c, color)) = context {
                para(ui, c, Type::Caption, color);
            }
        });
    });
}

/// Equal tiles with a 12px gap. At high zoom even a two-column row can clip.
pub fn tile_row(ui: &mut Ui, n: usize, add: impl FnOnce(&mut Ui, f32, usize)) {
    let w = ui.available_width();
    let per_row = if w < 350. {
        1
    } else if w < 700.0 {
        2
    } else {
        n
    };
    let tw = ((w - 12.0 * (per_row as f32 - 1.0)) / per_row as f32).floor();
    // Top-aligned: `horizontal_wrapped` centers each tile on a text-height
    // row, which staggers tiles of different heights.
    ui.with_layout(
        Layout::left_to_right(Align::Min).with_main_wrap(true),
        |ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
            add(ui, tw, per_row);
        },
    );
}
