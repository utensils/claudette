//! Command palette (⌘⇧P) and file finder (⌘P): every length
//! below is a logical pixel; the app-wide
//! zoom factor (`ui_font_size / 13`) scales them.

mod commands;
pub mod places;
pub mod symbols;
mod workspaces;

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align2, Color32, Context, FontId, Frame, Galley, Id, Key, Rect, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

#[cfg(test)]
pub use commands::{Command, filtered};
pub use commands::{Effect, Inputs, Mode, run};

use crate::fuzzy;
use crate::state::{Action, AppState, PaletteState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::radius;

/// `.card`: `width: 580px; max-height: 480px`, 1px border.
const CARD_W: f32 = 580.0;
const CARD_MAX_H: f32 = 480.0;
/// Lower where the view behind has to stay in sight.
const PEEK_MAX_H: f32 = 300.0;
/// `.backdrop { padding-top: 72px }`.
const TOP: f32 = 72.0;
/// `--lh-body`, which every palette line inherits.
const LH: f32 = 1.55;
/// `.input`: 15px Inter at `line-height: normal` (ascender + descender).
const INPUT_H: f32 = 19.0;
/// WebKit sets the input's text this far above the middle of its box.
const INPUT_RISE: f32 = 2.0;
/// `.inputRow { padding: 12px 16px }`.
const INPUT_PAD_Y: f32 = 12.0;
const PAD_X: f32 = 16.0;
/// `.results { padding: 4px }`.
const RESULTS_PAD: f32 = 4.0;
/// `.kbd`: 11px at line-height 1.4, `padding: 2px 6px`, 1px border.
const KBD_H: f32 = 11.0 * 1.4 + 4.0 + 2.0;
/// `.footer { padding: 8px 16px }` around one keycap.
const FOOTER_H: f32 = 16.0 + KBD_H;
/// `FILE_RESULT_ROW_HEIGHT`.
const FILE_ROW_H: f32 = 52.0;
/// `DEFAULT_FILE_SEARCH_LIMIT`.
const FILE_LIMIT: usize = 200;

/// One result row.
struct Row<P> {
    /// Stable identity (command id or file path) for hover / click state.
    key: String,
    icon: &'static str,
    swatch: Option<Color32>,
    name: String,
    name_hl: Vec<usize>,
    desc: Option<String>,
    desc_hl: Vec<usize>,
    shortcut: Option<String>,
    current: bool,
    checked: bool,
    /// A fixed height (file rows); otherwise padding + content.
    height: Option<f32>,
    payload: P,
}

/// The parts of the card that change with the page.
struct Spec {
    placeholder: &'static str,
    badge: Option<&'static str>,
    back: bool,
    empty: String,
    esc_hint: &'static str,
    headers: bool,
    /// The view behind stays in sight and follows the selection.
    peek: bool,
}

#[derive(Default)]
struct Keys {
    /// Presses this frame (key repeat can queue several).
    down: usize,
    up: usize,
    enter: bool,
    esc: bool,
    backspace_empty: bool,
}

struct Out<P> {
    chosen: Option<P>,
    /// The highlighted row.
    selected: Option<P>,
    back: bool,
    close: bool,
}

fn tr(key: &'static str) -> &'static str {
    crate::i18n::t("common", key)
}

/// Claim the palette's keys before any widget (the query field) sees them.
fn take_keys(ctx: &Context, query_empty: bool) -> Keys {
    let none = egui::Modifiers::NONE;
    ctx.input_mut(|i| Keys {
        down: i.count_and_consume_key(none, Key::ArrowDown),
        up: i.count_and_consume_key(none, Key::ArrowUp),
        enter: i.consume_key(none, Key::Enter),
        esc: i.consume_key(none, Key::Escape),
        backspace_empty: query_empty && i.consume_key(none, Key::Backspace),
    })
}

fn back_to_main(state: &mut PaletteState) {
    state.mode = Mode::Main;
    state.preview_theme = None;
    state.just_opened = true;
    state.query.clear();
    state.selected = 0;
}

/// The ⌘⇧P command palette. Returns the chosen effect and whether to close.
pub fn show_palette(
    ctx: &Context,
    t: &ThemeTokens,
    state: &mut PaletteState,
    s: &AppState,
    cx: &Inputs,
) -> (Option<Effect>, bool) {
    if state.workspace_search {
        return workspaces::show(ctx, t, state, s);
    }
    let keys = take_keys(ctx, state.query.is_empty());
    if keys.esc {
        // Esc closes from the page the palette opened on, else pops back.
        if state.mode == Mode::Main {
            return (None, true);
        }
        back_to_main(state);
    } else if keys.backspace_empty && state.mode != Mode::Main {
        back_to_main(state);
    }
    let mode = state.mode;
    let (placeholder, badge, empty) = match mode {
        Mode::Files => {
            let (action, close) = finder_contents(ctx, t, state, s, &keys);
            if matches!(action, Some(Action::OpenPalette)) {
                back_to_main(state);
                ctx.request_repaint();
                return (None, false);
            }
            return (action.map(Effect::Run), close);
        }
        Mode::Main => (
            tr("palette_placeholder_main"),
            None,
            tr("palette_empty_commands"),
        ),
        Mode::Theme => (
            tr("palette_placeholder_theme"),
            Some(tr("palette_badge_theme")),
            tr("palette_empty_themes"),
        ),
        Mode::Model => (
            tr("palette_placeholder_model"),
            Some(tr("palette_badge_model")),
            tr("palette_empty_models"),
        ),
        Mode::Effort => (
            tr("palette_placeholder_effort"),
            Some(tr("palette_badge_effort")),
            tr("palette_empty_levels"),
        ),
    };
    let spec = Spec {
        placeholder,
        badge,
        back: mode != Mode::Main,
        empty: empty.to_string(),
        esc_hint: tr(if mode == Mode::Main {
            "palette_hint_close"
        } else {
            "palette_hint_back"
        }),
        headers: mode == Mode::Main,
        peek: false,
    };
    let out = card(ctx, t, "palette", state, &spec, &keys, |st| {
        commands::grouped(
            commands::filtered(s, cx, st.mode, &st.query),
            st.mode,
            &st.query,
        )
        .into_iter()
        .map(|(label, cmds)| {
            let rows = cmds
                .into_iter()
                .map(|c| Row {
                    key: c.id,
                    icon: c.icon,
                    swatch: c.swatch,
                    name: c.name,
                    name_hl: Vec::new(),
                    desc: c.description,
                    desc_hl: Vec::new(),
                    shortcut: c.shortcut,
                    current: c.current && !matches!(st.mode, Mode::Model | Mode::Effort),
                    checked: c.current && matches!(st.mode, Mode::Model | Mode::Effort),
                    height: None,
                    payload: c.effect,
                })
                .collect();
            (label, rows)
        })
        .collect()
    });
    if out.close {
        return (None, true);
    }
    if out.back {
        back_to_main(state);
        ctx.request_repaint();
    }
    match out.chosen {
        Some(Effect::Mode(m)) => {
            state.mode = m;
            state.just_opened = true;
            state.query.clear();
            state.selected = 0;
            ctx.request_repaint();
            (None, false)
        }
        Some(e) => (Some(e), true),
        None => (None, false),
    }
}

/// Entering the file page re-lists the worktree, so new files show and a
/// failed listing is retried; the previous list stays up meanwhile.
pub fn refresh_files(s: &mut AppState, ws: &str) {
    s.ensure_workspace_loaded(ws);
    if let Some(root) = s.workspace(ws).and_then(|w| w.worktree_path.clone())
        && !s.is_archived(ws)
    {
        crate::workspace_refresh::request_files(s, ws, root);
    }
}

/// The ⌘P file finder (the palette's file mode).
pub fn show_finder(
    ctx: &Context,
    t: &ThemeTokens,
    state: &mut PaletteState,
    s: &AppState,
) -> (Option<Action>, bool) {
    let keys = take_keys(ctx, state.query.is_empty());
    if keys.esc {
        return (None, true);
    }
    if keys.backspace_empty {
        return (Some(Action::OpenPalette), true);
    }
    finder_contents(ctx, t, state, s, &keys)
}

fn finder_contents(
    ctx: &Context,
    t: &ThemeTokens,
    state: &mut PaletteState,
    s: &AppState,
    keys: &Keys,
) -> (Option<Action>, bool) {
    let ws = s.selected_workspace.clone();
    let files = ws
        .as_deref()
        .and_then(|w| s.file_lists.get(w))
        .map(|l| l.files.as_ref());
    let empty = match files {
        Some(None) => tr("palette_loading_files").to_string(),
        Some(Some(Err(e))) => {
            crate::i18n::tf("common", "palette_files_load_failed", &[("error", &e)])
        }
        _ => tr("palette_empty_files").to_string(),
    };
    let spec = Spec {
        placeholder: tr("palette_placeholder_file"),
        badge: Some(tr("palette_badge_files")),
        back: true,
        empty,
        esc_hint: tr("palette_hint_back"),
        headers: false,
        peek: false,
    };
    let files: &[String] = match (files, &ws) {
        (Some(Some(Ok(f))), Some(_)) => f,
        _ => &[],
    };
    let ws = ws.unwrap_or_default();
    let out = card(ctx, t, "finder", state, &spec, keys, |st| {
        let q = st.query.trim();
        let paths: Vec<&str> = if q.is_empty() {
            files.iter().take(FILE_LIMIT).map(String::as_str).collect()
        } else {
            fuzzy::rank(q, files.iter().map(String::as_str), |p| p, FILE_LIMIT)
        };
        let rows = paths
            .into_iter()
            .map(|p| file_row(&ws, p, q))
            .collect::<Vec<_>>();
        if rows.is_empty() {
            Vec::new()
        } else {
            vec![(String::new(), rows)]
        }
    });
    if out.back {
        return (Some(Action::OpenPalette), true);
    }
    match out.chosen {
        Some(Action::OpenFile { workspace_id, path }) => {
            let action = s
                .file_lists
                .get(&workspace_id)
                .map(|l| l.badges.activation(&workspace_id, &path));
            (action, true)
        }
        Some(a) => (Some(a), true),
        None => (None, out.close),
    }
}

fn file_row(ws: &str, path: &str, query: &str) -> Row<Action> {
    let (dir, base) = match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    };
    let dir_chars = dir.chars().count();
    let hits = fuzzy::match_positions(query, path);
    // The name is highlighted from its own match when it has one, so a
    // directory hit cannot take the highlight away from the file name.
    let mut name_hl = fuzzy::match_positions(query, base);
    if name_hl.is_empty() {
        let start = if dir.is_empty() { 0 } else { dir_chars + 1 };
        name_hl.extend(hits.iter().filter(|&&i| i >= start).map(|i| i - start));
    }
    Row {
        key: path.to_string(),
        icon: "file",
        swatch: None,
        name: base.to_string(),
        name_hl,
        desc: (!dir.is_empty()).then(|| dir.to_string()),
        desc_hl: hits.iter().copied().filter(|&i| i < dir_chars).collect(),
        shortcut: None,
        current: false,
        checked: false,
        height: Some(FILE_ROW_H),
        payload: Action::OpenFile {
            workspace_id: ws.to_string(),
            path: path.to_string(),
        },
    }
}

/// Draw the backdrop and card. `build` runs after the query field, so the
/// list always reflects this frame's query.
fn card<P: Clone>(
    ctx: &Context,
    t: &ThemeTokens,
    id: &str,
    state: &mut PaletteState,
    spec: &Spec,
    keys: &Keys,
    build: impl FnOnce(&PaletteState) -> Vec<(String, Vec<Row<P>>)>,
) -> Out<P> {
    let mut out = Out {
        chosen: None,
        selected: None,
        back: false,
        close: false,
    };
    let screen = ctx.content_rect();
    let card_h = if spec.peek { PEEK_MAX_H } else { CARD_MAX_H };
    let top = TOP.min((screen.height() - card_h - 8.).max(40.));
    let inner_w = (CARD_W.min(screen.width() - 16.0) - 2.0).max(200.0);
    let modal = crate::ui::modal::new(Id::unique((id, "modal")))
        .backdrop_color(if spec.peek {
            Color32::TRANSPARENT
        } else {
            t.c.overlay_bg
        })
        .frame(
            Frame::NONE
                .fill(t.c.app_bg)
                .stroke(Stroke::new(1.0, t.c.sidebar_border))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .area(
            crate::ui::modal::area(Id::unique((id, "area")))
                .anchor(Align2::CENTER_TOP, vec2(0.0, top)),
        )
        .show(ctx, |ui| {
            ui.set_width(inner_w);
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            let (row_h, changed) = input_row(ui, t, id, state, spec, &mut out);
            hline(ui, t.c.divider);

            let groups = build(state);
            let n: usize = groups.iter().map(|g| g.1.len()).sum();
            if n > 0 {
                state.selected = (state.selected + keys.down).min(n - 1);
            }
            state.selected = state.selected.saturating_sub(keys.up);
            state.selected = state.selected.min(n.saturating_sub(1));
            if keys.enter {
                out.chosen = groups
                    .iter()
                    .flat_map(|g| g.1.iter())
                    .nth(state.selected)
                    .map(|r| r.payload.clone());
            }

            let max_h = (card_h.min(screen.height() - top - 8.) - 4.0 - row_h - FOOTER_H).max(40.);
            let mut area = ScrollArea::vertical()
                .id_salt((id, spec.placeholder))
                .max_height(max_h)
                .min_scrolled_height(max_h)
                // The card keeps its full height however few rows match.
                .auto_shrink([false, false]);
            let opened = std::mem::take(&mut state.just_opened);
            if changed || opened && !spec.peek {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| {
                results(
                    ui,
                    t,
                    state,
                    spec,
                    &groups,
                    keys.down + keys.up > 0 || opened && spec.peek,
                    &mut out,
                )
            });
            let mut rows = groups.iter().flat_map(|g| &g.1);
            out.selected = rows.nth(state.selected).map(|r| r.payload.clone());

            if state.mode == Mode::Theme {
                let id = groups
                    .iter()
                    .flat_map(|g| &g.1)
                    .nth(state.selected)
                    .and_then(|row| row.key.strip_prefix("theme:"));
                if id != state.preview_theme.as_deref() {
                    state.preview_theme = id.map(str::to_owned);
                    ctx.request_repaint();
                }
            }
            hline(ui, t.c.divider);
            footer(ui, t, spec);
        });
    if modal.should_close() {
        out.close = true;
    }
    out
}

/// `.inputRow`: search icon (or the back button), query field, mode badge.
/// Returns the row height and whether the query changed.
fn input_row(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: &str,
    state: &mut PaletteState,
    spec: &Spec,
    out: &mut Out<impl Clone>,
) -> (f32, bool) {
    // `.backBtn`: 16px icon + 4px padding + 1px border.
    let back_size = 16.0 + 8.0 + 2.0;
    let lead_h: f32 = if spec.back { back_size } else { 16.0 };
    let row_h = INPUT_PAD_Y * 2.0 + lead_h.max(INPUT_H);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
    let cy = row.center().y;
    let mut x = row.left() + PAD_X;
    if spec.back {
        let r = Rect::from_min_size(pos2(x, cy - back_size / 2.0), Vec2::splat(back_size));
        let resp = ui
            .interact(r, Id::unique((id, "back")), Sense::click())
            .on_hover_text(tr("palette_back"));
        let (fg, border) = if resp.hovered() {
            (t.c.accent_primary, t.c.accent_primary.gamma_multiply(0.3))
        } else {
            (t.c.text_muted, t.c.divider)
        };
        ui.painter().rect_stroke(
            r,
            radius(t.radii.md),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        icons::paint(ui.painter(), r.shrink(5.0), "chevron-left", fg);
        if resp.clicked() {
            out.back = true;
        }
        x += back_size;
    } else {
        let r = Rect::from_min_size(pos2(x, cy - 8.0), Vec2::splat(16.0));
        let dim = t.c.text_dim;
        ui.put(r, |ui: &mut Ui| icons::icon(ui, "search", 16.0, dim));
        x += 16.0;
    }
    x += 10.0;
    let mut right = row.right() - PAD_X;
    if let Some(badge) = spec.badge {
        // `.modeBadge`: 11px semibold caps, 0.03em tracking, accent wash.
        let g = spaced(
            ui,
            &badge.to_uppercase(),
            sans(11.0, Weight::SemiBold),
            t.c.accent_primary,
            0.33,
        );
        let size = vec2(g.size().x + 16.0 + 2.0, 11.0 * LH + 4.0 + 2.0);
        let r = Rect::from_min_size(pos2(right - size.x, cy - size.y / 2.0), size);
        ui.painter()
            .rect_filled(r, radius(t.radii.sm), t.c.accent_bg);
        ui.painter().rect_stroke(
            r,
            radius(t.radii.sm),
            Stroke::new(1.0, t.c.accent_bg_strong),
            StrokeKind::Inside,
        );
        let gs = g.size();
        ui.painter()
            .galley(r.center() - gs / 2.0, g, t.c.accent_primary);
        right = r.left() - 10.0;
    }
    let field = Rect::from_min_max(
        pos2(x, cy - INPUT_H / 2.0 - INPUT_RISE),
        pos2(right.max(x + 40.0), cy + INPUT_H / 2.0 - INPUT_RISE),
    );
    let font = sans(15.0, Weight::Regular);
    let resp = ui.put(
        field,
        egui::TextEdit::singleline(&mut state.query)
            .id(Id::unique((id, "input")))
            .frame(Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(field.width())
            .font(font.clone())
            .text_color(t.c.text_primary)
            .hint_text(
                egui::RichText::new(spec.placeholder)
                    .font(font)
                    .color(t.c.text_faint),
            ),
    );
    // The query field keeps focus for the card's whole life (`autoFocus`
    // plus the card-level key bounce in the React version).
    if !resp.has_focus() {
        resp.request_focus();
    }
    let changed = resp.changed();
    if changed {
        state.selected = 0;
    }
    // `put` leaves the cursor under the last placed widget; resume below
    // the whole row.
    ui.advance_cursor_after_rect(row);
    (row_h, changed)
}

fn hline(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, color);
}

/// `.results`: section headers and rows inside 4px padding.
fn results<P: Clone>(
    ui: &mut Ui,
    t: &ThemeTokens,
    state: &mut PaletteState,
    spec: &Spec,
    groups: &[(String, Vec<Row<P>>)],
    scroll_to_selected: bool,
    out: &mut Out<P>,
) {
    let w = ui.available_width();
    ui.add_space(RESULTS_PAD);
    if groups.is_empty() {
        // `.empty`: 24px padding, centred dim body text.
        let h = 48.0 + 13.0 * LH;
        let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let g = truncated(
            ui,
            &spec.empty,
            sans(13.0, Weight::Regular),
            t.c.text_dim,
            w - 56.0,
            &[],
            t,
        );
        let gs = g.size();
        ui.painter().galley(r.center() - gs / 2.0, g, t.c.text_dim);
    }
    let pointer_moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
    let mut idx = 0;
    for (label, rows) in groups {
        if spec.headers && !label.is_empty() {
            // `.categoryHeader`: padding 10px 14px 4px, 11px semibold caps.
            let lh = 11.0 * LH;
            let (r, _) = ui.allocate_exact_size(vec2(w, 10.0 + lh + 4.0), Sense::hover());
            if ui.is_rect_visible(r) {
                let g = spaced(
                    ui,
                    &label.to_uppercase(),
                    sans(11.0, Weight::SemiBold),
                    t.c.text_faint,
                    0.55,
                );
                let y = r.top() + 10.0 + (lh - g.size().y) / 2.0;
                ui.painter()
                    .galley(pos2(r.left() + RESULTS_PAD + 14.0, y), g, t.c.text_faint);
            }
        }
        for row in rows {
            let selected = idx == state.selected;
            let resp = result_row(ui, t, row, selected, w);
            if resp.hovered() && pointer_moved {
                state.selected = idx;
            }
            if resp.clicked() {
                out.chosen = Some(row.payload.clone());
            }
            if selected && scroll_to_selected {
                ui.scroll_to_rect(resp.rect, None);
            }
            idx += 1;
        }
    }
    ui.add_space(RESULTS_PAD);
}

fn body_height(row: &Row<impl Clone>) -> f32 {
    14.0 * LH + row.desc.as_ref().map_or(0.0, |_| 1.0 + 12.0 * LH)
}

/// `.result`: icon, name / description, keycaps.
fn result_row<P: Clone>(
    ui: &mut Ui,
    t: &ThemeTokens,
    row: &Row<P>,
    selected: bool,
    w: f32,
) -> egui::Response {
    let body_h = body_height(row);
    let h = row.height.unwrap_or(16.0 + body_h);
    let (outer, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let rect = outer.shrink2(vec2(RESULTS_PAD, 0.0));
    let resp = ui.interact(rect, ui.scope_id().with(("row", &row.key)), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let p = ui.painter();
    // `.result:hover` outranks `.resultSelected` in the CSS cascade.
    if resp.hovered() {
        p.rect_filled(rect, radius(t.radii.lg), t.c.hover_bg);
    } else if selected {
        p.rect_filled(rect, radius(t.radii.lg), t.c.selected_bg);
    }
    let cy = rect.center().y;
    let mut x = rect.left() + PAD_X;
    if let Some(c) = row.swatch {
        // `.themeSwatch`: 14px pill with a divider ring.
        p.circle_filled(pos2(x + 7.0, cy), 7.0, c);
        p.circle_stroke(pos2(x + 7.0, cy), 6.5, Stroke::new(1.0, t.c.divider));
        x += 14.0;
    } else {
        let fg = if selected {
            t.c.accent_primary
        } else {
            t.c.text_dim
        };
        icons::paint(
            p,
            Rect::from_min_size(pos2(x, cy - 9.0), Vec2::splat(18.0)),
            row.icon,
            fg,
        );
        x += 18.0;
    }
    x += 12.0;

    let mut right = rect.right() - PAD_X;
    if let Some(binding) = row.shortcut.as_deref() {
        let caps = commands::keycaps(binding, cfg!(target_os = "macos"));
        for cap in caps.iter().rev() {
            let kw = kbd_width(ui, cap);
            kbd(ui, t, pos2(right - kw, cy), cap);
            right -= kw + 3.0;
        }
        right -= 12.0 - 3.0;
    }

    let top = cy - body_h / 2.0;
    let name_lh = 14.0 * LH;
    let mut name_max = right - x - if row.checked { 18.0 } else { 0.0 };
    let badge = row.current.then(|| {
        spaced(
            ui,
            &tr("palette_current").to_uppercase(),
            sans(10.0, Weight::SemiBold),
            t.c.accent_primary,
            0.3,
        )
    });
    if let Some(b) = &badge {
        name_max -= b.size().x + 10.0 + 8.0;
    }
    let name = truncated(
        ui,
        &row.name,
        sans(14.0, Weight::Medium),
        t.c.text_primary,
        name_max,
        &row.name_hl,
        t,
    );
    let name_w = name.size().x;
    let ny = top + (name_lh - name.size().y) / 2.0;
    ui.painter().galley(pos2(x, ny), name, t.c.text_primary);
    if row.checked {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                pos2(x + name_w + 10.0, top + name_lh / 2.0),
                Vec2::splat(14.0),
            ),
            "check",
            t.c.text_primary,
        );
    }
    if let Some(b) = badge {
        // `.activeBadge`: 10px caps, 1px 5px padding, accent wash.
        let size = vec2(b.size().x + 10.0, b.size().y + 2.0);
        let r = Rect::from_min_size(pos2(x + name_w + 8.0, top + (name_lh - size.y) / 2.0), size);
        ui.painter()
            .rect_filled(r, radius(t.radii.xs), t.c.accent_bg);
        let bs = b.size();
        ui.painter()
            .galley(r.center() - bs / 2.0, b, t.c.accent_primary);
    }
    if let Some(desc) = &row.desc {
        let lh = 12.0 * LH;
        let g = truncated(
            ui,
            desc,
            sans(12.0, Weight::Regular),
            t.c.text_dim,
            right - x,
            &row.desc_hl,
            t,
        );
        let y = top + name_lh + 1.0 + (lh - g.size().y) / 2.0;
        ui.painter().galley(pos2(x, y), g, t.c.text_dim);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn kbd_font() -> FontId {
    mono(11.0, Weight::Regular)
}

fn kbd_width(ui: &Ui, s: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(s.to_string(), kbd_font(), Color32::WHITE)
        .size()
        .x
        + 12.0
        + 2.0
}

/// `.kbd` with its left edge at `at.x`, centred on `at.y`. Returns its width.
fn kbd(ui: &Ui, t: &ThemeTokens, at: egui::Pos2, s: &str) -> f32 {
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), kbd_font(), t.c.text_muted);
    let size = vec2(g.size().x + 12.0 + 2.0, KBD_H);
    let r = Rect::from_min_size(pos2(at.x, at.y - size.y / 2.0), size);
    let p = ui.painter();
    p.rect_filled(r, radius(t.radii.sm), t.c.hover_bg_subtle);
    p.rect_stroke(
        r,
        radius(t.radii.sm),
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    let gs = g.size();
    p.galley(r.center() - gs / 2.0, g, t.c.text_muted);
    size.x
}

/// `.footer`: keycap hints for navigate / select / close.
fn footer(ui: &mut Ui, t: &ThemeTokens, spec: &Spec) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOTER_H), Sense::hover());
    let cy = r.center().y;
    let mut x = r.left() + PAD_X;
    for (cap, hint) in [
        ("↑↓", tr("palette_hint_navigate")),
        ("↵", tr("palette_hint_select")),
        ("esc", spec.esc_hint),
    ] {
        x += kbd(ui, t, pos2(x, cy), cap) + 4.0;
        let g = ui.painter().layout_no_wrap(
            hint.to_string(),
            sans(11.0, Weight::Regular),
            t.c.text_faint,
        );
        let gs = g.size();
        ui.painter()
            .galley(pos2(x, cy - gs.y / 2.0), g, t.c.text_faint);
        x += gs.x + 16.0;
    }
}

/// Single-line text with CSS `letter-spacing`.
fn spaced(ui: &Ui, s: &str, font: FontId, color: Color32, tracking: f32) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.append(
        s,
        0.0,
        TextFormat {
            font_id: font,
            color,
            extra_letter_spacing: tracking,
            ..Default::default()
        },
    );
    ui.fonts_mut(|f| f.layout_job(job))
}

/// One line, ellipsized at `max_width`; chars at `hl` get `.matchHighlight`
/// (accent, semibold).
fn truncated(
    ui: &Ui,
    s: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
    hl: &[usize],
    t: &ThemeTokens,
) -> Arc<Galley> {
    let plain = TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    let strong = TextFormat {
        font_id: sans(font.size, Weight::SemiBold),
        color: t.c.accent_primary,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    if hl.is_empty() {
        job.append(s, 0.0, plain);
    } else {
        let mut run = String::new();
        let mut run_hl = false;
        for (i, ch) in s.chars().enumerate() {
            let is_hl = hl.contains(&i);
            if is_hl != run_hl && !run.is_empty() {
                let fmt = if run_hl {
                    strong.clone()
                } else {
                    plain.clone()
                };
                job.append(&std::mem::take(&mut run), 0.0, fmt);
            }
            run_hl = is_hl;
            run.push(ch);
        }
        if !run.is_empty() {
            job.append(&run, 0.0, if run_hl { strong } else { plain });
        }
    }
    job.wrap = TextWrapping {
        max_width: max_width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_rows_split_highlights_between_name_and_dir() {
        let r = file_row("ws", "src/main.rs", "smr");
        assert_eq!(r.name, "main.rs");
        assert_eq!(r.desc.as_deref(), Some("src"));
        assert_eq!(r.desc_hl, vec![0]);
        assert_eq!(r.name_hl, vec![0, 5]);
        let top = file_row("ws", "Cargo.toml", "");
        assert!(top.desc.is_none() && top.name_hl.is_empty());
    }

    /// Drive `show_palette` headlessly for one frame with `events`.
    fn frame(
        ctx: &Context,
        state: &mut PaletteState,
        s: &AppState,
        events: Vec<egui::Event>,
    ) -> (Option<Effect>, bool) {
        let reg = crate::theme::ThemeRegistry::load();
        let t = reg.get("brink");
        let inputs = Inputs {
            themes: &reg,
            ui_font_size: 13.0,
            current_theme: "brink",
            dark_slot: true,
        };
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut result = (None, false);
        ctx.run_pass(raw, |ctx| {
            result = show_palette(ctx, &t, state, s, &inputs);
        })
        .drop_without_applying_deltas();
        result
    }

    fn key(k: Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn ctx() -> Context {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        ctx
    }

    #[test]
    fn workspace_picker_selects_filtered_result_and_escapes_without_an_action() {
        let ctx = ctx();
        let s = AppState {
            workspaces: (0..30)
                .map(|id| crate::state::tests_support::workspace(&format!("lab-{id}")))
                .collect(),
            ..Default::default()
        };
        let mut st = PaletteState {
            just_opened: true,
            workspace_search: true,
            ..Default::default()
        };
        frame(&ctx, &mut st, &s, vec![]);
        frame(&ctx, &mut st, &s, vec![egui::Event::Text("LAB-2".into())]);
        let (e, close) = frame(
            &ctx,
            &mut st,
            &s,
            vec![key(Key::ArrowDown), key(Key::Enter)],
        );
        assert!(close);
        assert!(matches!(e,Some(Effect::Run(Action::SelectWorkspace(id))) if id=="lab-20"));
        st.query = "no such branch".into();
        let (e, close) = frame(&ctx, &mut st, &s, vec![key(Key::Enter)]);
        assert!(e.is_none() && !close);
        let (e, close) = frame(&ctx, &mut st, &s, vec![key(Key::Escape)]);
        assert!(e.is_none() && close);
    }

    #[test]
    fn keyboard_runs_the_highlighted_command() {
        let ctx = ctx();
        let s = AppState::default();
        let mut st = PaletteState {
            just_opened: true,
            ..Default::default()
        };
        assert!(frame(&ctx, &mut st, &s, vec![]).0.is_none());
        // Down past the end clamps (no wrap), like the React palette.
        let (e, close) = frame(
            &ctx,
            &mut st,
            &s,
            vec![key(Key::ArrowDown), key(Key::ArrowDown), key(Key::Enter)],
        );
        assert!(close);
        assert!(matches!(e, Some(Effect::Run(Action::ToggleRight))));
        let mut st = PaletteState::default();
        frame(&ctx, &mut st, &s, vec![key(Key::ArrowUp)]);
        assert_eq!(st.selected, 0);
    }

    #[test]
    fn typing_filters_and_sub_menus_pop_back_on_escape() {
        let ctx = ctx();
        let s = AppState::default();
        let mut st = PaletteState::default();
        frame(&ctx, &mut st, &s, vec![]);
        frame(
            &ctx,
            &mut st,
            &s,
            vec![egui::Event::Text("change th".into())],
        );
        assert_eq!(st.query, "change th");
        let (e, close) = frame(&ctx, &mut st, &s, vec![key(Key::Enter)]);
        assert!(e.is_none() && !close);
        assert_eq!(st.mode, Mode::Theme);
        assert!(st.query.is_empty());
        frame(&ctx, &mut st, &s, vec![]);
        assert_eq!(st.preview_theme.as_deref(), Some("default-dark"));
        frame(&ctx, &mut st, &s, vec![key(Key::ArrowDown)]);
        assert_eq!(st.preview_theme.as_deref(), Some("default-light"));
        let (_, close) = frame(&ctx, &mut st, &s, vec![key(Key::Escape)]);
        assert!(!close);
        assert_eq!(st.mode, Mode::Main);
        assert!(st.preview_theme.is_none());
        let (_, close) = frame(&ctx, &mut st, &s, vec![key(Key::Escape)]);
        assert!(close);
    }

    #[test]
    fn file_search_entered_from_commands_returns_to_commands() {
        let ctx = ctx();
        let s = AppState {
            selected_workspace: Some("scratch".into()),
            ..Default::default()
        };
        let mut st = PaletteState {
            query: "open file".into(),
            ..Default::default()
        };
        frame(&ctx, &mut st, &s, vec![]);
        let (e, close) = frame(&ctx, &mut st, &s, vec![key(Key::Enter)]);
        assert!(e.is_none() && !close);
        assert_ne!(st.mode, Mode::Main);
        frame(&ctx, &mut st, &s, vec![]);
        let (e, close) = frame(&ctx, &mut st, &s, vec![key(Key::Escape)]);
        assert!(e.is_none() && !close);
        assert_eq!(st.mode, Mode::Main);
        assert!(st.query.is_empty());
        assert!(frame(&ctx, &mut st, &s, vec![key(Key::Escape)]).1);
    }

    #[test]
    fn finder_backspace_on_empty_returns_to_commands() {
        let ctx = ctx();
        let s = AppState::default();
        let reg = crate::theme::ThemeRegistry::load();
        let t = reg.get("brink");
        let mut st = PaletteState::default();
        let run = |events: Vec<egui::Event>, st: &mut PaletteState| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut result = (None, false);
            ctx.run_pass(raw, |ctx| result = show_finder(ctx, &t, st, &s))
                .drop_without_applying_deltas();
            result
        };
        assert!(!run(vec![], &mut st).1);
        let (a, close) = run(vec![key(Key::Backspace)], &mut st);
        assert!(close && matches!(a, Some(Action::OpenPalette)));
        let (a, close) = run(vec![key(Key::Escape)], &mut st);
        assert!(close && a.is_none());
    }

    #[test]
    fn entering_file_mode_retries_a_failed_listing() {
        let mut s = AppState {
            workspaces: vec![crate::state::tests_support::workspace("w")],
            ..Default::default()
        };
        s.workspaces[0].worktree_path = Some("/tmp/w".into());
        s.file_lists.entry("w".into()).or_default().files = Some(Err("offline".into()));
        refresh_files(&mut s, "w");
        assert!(s.file_lists["w"].pending.is_some());
    }

    #[test]
    fn row_heights_follow_the_css() {
        let mut r = file_row("ws", "a.rs", "");
        r.height = None;
        r.desc = None;
        assert!((16.0 + body_height(&r) - 37.7).abs() < 0.01);
        r.desc = Some("x".into());
        assert!((16.0 + body_height(&r) - 57.3).abs() < 0.01);
    }
}
