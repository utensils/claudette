//! One terminal pane drawn straight onto an `egui::Painter`, plus its
//! keyboard and mouse handling.
//!
//! Text is JetBrains Mono at `terminal_font_size`. Runs of plain ASCII
//! cells with the same style become one galley (egui caches galleys, so
//! unchanged rows cost a hash lookup); any other grapheme is placed at its
//! own column so fallback-font glyphs can never push the grid out of
//! alignment. Backgrounds, selection, search hits and decorations are
//! rects/lines merged per run.

use std::time::{Duration, Instant};

use egui::{
    Color32, CornerRadius, EventFilter, Id, Key, Modifiers, PointerButton, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::engine::{
    ANSI_PALETTE, CursorShape, EngineTheme, GridSize, KeyAction, KeyInput, MouseAction,
    MouseButton, MouseInput, Rgb, ScreenPos, attr,
};
use super::graphics::{self, Layer};
use super::pane_tree::SplitDirection;
use super::{DragSelect, TermAction, TerminalPane};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};

const MULTI_CLICK: Duration = Duration::from_millis(400);

/// What the pane asks of its container after a frame.
#[derive(Debug, Default)]
pub struct PaneOutput {
    pub focused: bool,
    pub clicked: bool,
    pub actions: Vec<TermAction>,
    pub open_search: bool,
    /// Cmd+Alt+arrow: move focus to the neighbouring pane `(dx, dy)`.
    pub focus_dir: Option<(f32, f32)>,
}

/// Width reserved for the vertical scrollbar, though the overlay bar drawn
/// is narrower.
const SCROLLBAR_RESERVE_PX: f32 = 14.0;
/// Smallest grid a pane reports.
const MIN_COLS: u16 = 2;
const MIN_ROWS: u16 = 1;
/// The smallest overlay-scrollbar slider.
const MIN_SLIDER_PX: f32 = 20.0;

/// Cell metrics for a font size, in egui points.
///
/// Cells are sized from the font itself: width = the advance of `W`
/// (unrounded), height = ascent + descent rounded *up* to whole device
/// pixels. Text sits in the vertical middle of the cell.
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub font: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    /// Offset from a cell's top to its galley's top.
    pub text_dy: f32,
    pub ppp: f32,
    /// The UI zoom: the terminal's pixel constants are zoom-free, so they
    /// are divided by it here.
    pub zoom: f32,
}

pub fn metrics(ui: &Ui, font_size: f32) -> Metrics {
    let font = mono(font_size, Weight::Regular);
    let ppp = ui.ctx().pixels_per_point();
    let zoom = ui.ctx().zoom_factor().max(0.01);
    let (w, h) = ui.fonts_mut(|f| (f.glyph_width(&font, 'W'), f.row_height(&font)));
    cell_metrics(font_size, w, h, ppp, zoom)
}

/// [`Metrics`] from the font's advance and row height (both in points).
pub fn cell_metrics(font: f32, advance: f32, row_height: f32, ppp: f32, zoom: f32) -> Metrics {
    let cell_h = ((row_height * ppp - 1e-3).ceil() / ppp).max(1.0 / ppp);
    Metrics {
        font,
        cell_w: advance.max(1.0 / ppp),
        cell_h,
        text_dy: ((cell_h - row_height) / 2.0).max(0.0),
        ppp,
        zoom,
    }
}

/// Columns and rows that fit a `width` × `height` point pane, in zoom-free
/// pixels: the truncated size, minus the scrollbar reserve, floored by the
/// cell size.
pub fn fit_grid(width: f32, height: f32, m: &Metrics) -> (u16, u16) {
    const EPS: f32 = 1e-3;
    let w = (width * m.zoom + EPS).floor() - SCROLLBAR_RESERVE_PX;
    let h = (height * m.zoom + EPS).floor();
    let cols = (w / (m.cell_w * m.zoom) + EPS).floor().clamp(0.0, 1000.0) as u16;
    let rows = (h / (m.cell_h * m.zoom) + EPS).floor().clamp(0.0, 500.0) as u16;
    (cols.max(MIN_COLS), rows.max(MIN_ROWS))
}

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

fn to_rgb(c: Color32) -> Rgb {
    Rgb(c.r(), c.g(), c.b())
}

/// The engine theme for the active Claudette theme.
pub fn engine_theme(t: &ThemeTokens) -> EngineTheme {
    EngineTheme {
        fg: to_rgb(t.c.terminal_fg),
        bg: to_rgb(t.c.terminal_bg),
        cursor: to_rgb(t.c.terminal_cursor),
        ansi: ANSI_PALETTE,
        dark: t.dark,
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

struct Run {
    col: u16,
    text: String,
    color: Color32,
    bold: bool,
    italic: bool,
}

/// Draw `pane` in `rect` and handle its input.
/// Per-frame inputs for [`show`].
pub struct PaneFrame<'a> {
    pub keymap: &'a crate::keymap::Keymap,
    pub font_size: f32,
    /// Move keyboard focus here (a click, a split, a tab switch).
    pub focus_now: bool,
    /// Search hits `(screen row, start col, end col)` and the active one.
    pub hits: &'a [(u32, u16, u16)],
    pub active_hit: Option<usize>,
}

pub fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    pane: &mut TerminalPane,
    rect: Rect,
    f: &PaneFrame<'_>,
) -> PaneOutput {
    let mut out = PaneOutput::default();
    super::fonts::ensure_fallbacks(ui.ctx());
    let m = metrics(ui, f.font_size);
    let id = Id::unique(("terminal-pane", pane.id));
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    if f.focus_now || resp.clicked() || resp.drag_started() {
        resp.request_focus();
    }
    if resp.clicked() || resp.drag_started() {
        out.clicked = true;
    }
    let has_focus = resp.has_focus();
    out.focused = has_focus;
    // Switching to another app blurs the terminal, so the cursor turns hollow
    // and a focus-out report goes to the program, exactly as for clicking
    // elsewhere in the window.
    let focused = has_focus && ui.input(|i| i.focused);
    if has_focus {
        ui.memory_mut(|mem| {
            mem.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }
    if focused != pane.had_focus {
        let report = pane.engine.encode_focus(focused);
        pane.write(&report);
        pane.had_focus = focused;
    }

    // Theme and geometry.
    let theme = engine_theme(t);
    if pane.theme_applied.as_ref() != Some(&theme) {
        pane.engine.set_theme(&theme);
        pane.theme_applied = Some(theme);
    }
    let origin = pos2(
        (rect.left() * m.ppp).round() / m.ppp,
        (rect.top() * m.ppp).round() / m.ppp,
    );
    let (cols, rows) = fit_grid(rect.width(), rect.height(), &m);
    let size = GridSize {
        cols,
        rows,
        cell_w_px: (m.cell_w * m.ppp).round() as u32,
        cell_h_px: (m.cell_h * m.ppp).round() as u32,
    };
    let cur = pane.engine.size();
    if (cur.cols, cur.rows, cur.cell_w_px, cur.cell_h_px)
        != (size.cols, size.rows, size.cell_w_px, size.cell_h_px)
    {
        pane.engine.resize(size);
        pane.resize_pty(
            cols,
            rows,
            (cols as u32 * size.cell_w_px).min(u16::MAX as u32) as u16,
            (rows as u32 * size.cell_h_px).min(u16::MAX as u32) as u16,
        );
    }

    // A menu action or Escape must never reach the child program too.
    let menu_active = super::clipboard::menu(ui, t, &resp, pane, f.keymap);
    if has_focus && !menu_active {
        handle_keys(ui, pane, &mut out, f.keymap);
    }
    if !scrollbar_input(ui, pane, &resp, origin, m, t) {
        handle_mouse(ui, pane, &resp, origin, m, &mut out);
    }

    pane.engine.refresh(&mut pane.grid);
    paint(ui, t, pane, rect, origin, m, focused, f.hits, f.active_hit);
    link_input(ui, t, pane, &resp, origin, m);
    out
}

fn handle_keys(
    ui: &mut Ui,
    pane: &mut TerminalPane,
    out: &mut PaneOutput,
    keymap: &crate::keymap::Keymap,
) {
    let events = ui.input(|i| i.events.clone());
    let mac = cfg!(target_os = "macos");
    // A platform edit action can accompany the key event in the same frame.
    let has_paste = events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
    let has_copy = events.iter().any(|e| matches!(e, egui::Event::Copy));
    let mut sent_input = false;
    let started = std::time::Instant::now();
    for ev in events {
        match ev {
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
                ..
            } => {
                if let Some(id) = keymap.terminal_action(key, physical_key, modifiers, mac) {
                    if pressed && !repeat {
                        match id {
                            "terminal.open-search" => out.open_search = true,
                            "terminal.close-pane" => out.actions.push(TermAction::ClosePane),
                            "terminal.split-pane-horizontal" => out
                                .actions
                                .push(TermAction::Split(SplitDirection::Horizontal)),
                            "terminal.split-pane-vertical" => out
                                .actions
                                .push(TermAction::Split(SplitDirection::Vertical)),
                            "terminal.focus-pane-left" => out.focus_dir = Some((-1.0, 0.0)),
                            "terminal.focus-pane-right" => out.focus_dir = Some((1.0, 0.0)),
                            "terminal.focus-pane-up" => out.focus_dir = Some((0.0, -1.0)),
                            "terminal.focus-pane-down" => out.focus_dir = Some((0.0, 1.0)),
                            "terminal.clear" => pane.engine.clear_scrollback(),
                            "terminal.copy-selection" if !has_copy => {
                                super::clipboard::copy(ui, pane);
                            }
                            "terminal.paste" if !has_paste && !pane.read_only() => {
                                super::clipboard::paste(pane);
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                if mac && (modifiers.mac_cmd || modifiers.command) {
                    if pressed {
                        if !modifiers.alt && !modifiers.shift && !modifiers.ctrl {
                            match key {
                                Key::ArrowUp | Key::Home => pane.engine.scroll_to_row(0),
                                Key::ArrowDown | Key::End => pane.engine.scroll_to_bottom(),
                                Key::A => pane.engine.select_all(),
                                Key::ArrowLeft => pane.write(&[1]),
                                Key::ArrowRight => pane.write(&[5]),
                                Key::Backspace => pane.write(&[21]),
                                _ => {}
                            }
                        } else if modifiers.alt {
                            out.focus_dir = arrow_dir(key);
                        }
                    }
                    continue;
                }
                if modifiers == Modifiers::SHIFT
                    && matches!(key, Key::PageUp | Key::PageDown)
                    && !pane.engine.alt_screen()
                {
                    if pressed {
                        let page = isize::try_from(pane.engine.size().rows.saturating_sub(1))
                            .unwrap_or(isize::MAX);
                        pane.engine
                            .scroll(if key == Key::PageUp { -page } else { page });
                    }
                    continue;
                }
                if !mac
                    && modifiers.ctrl
                    && modifiers.alt
                    && let Some(dir) = arrow_dir(key)
                {
                    if pressed {
                        out.focus_dir = Some(dir);
                    }
                    continue;
                }
                if !mac && modifiers.ctrl && modifiers.shift && key == Key::F {
                    if pressed {
                        out.open_search = true;
                    }
                    continue;
                }
                if pane.read_only() {
                    continue;
                }
                let action = match (pressed, repeat) {
                    (false, _) => KeyAction::Release,
                    (true, true) => KeyAction::Repeat,
                    (true, false) => KeyAction::Press,
                };
                let input = KeyInput {
                    key,
                    mods: modifiers,
                    action,
                    text: None,
                };
                let wants_text = super::keys::produces_text(key)
                    && !modifiers.ctrl
                    && !modifiers.mac_cmd
                    && action != KeyAction::Release;
                if wants_text {
                    // Wait for the `Text` event that follows (it carries the
                    // layout- and Shift-aware character).
                    pane.pending_key = Some(input);
                } else {
                    let bytes = pane.engine.encode_key(&input);
                    if !bytes.is_empty() {
                        pane.write(&bytes);
                        sent_input = true;
                    }
                }
            }
            egui::Event::Text(text) if !pane.read_only() => {
                let bytes = match pane.pending_key.take() {
                    Some(mut k) => {
                        k.text = Some(text.clone());
                        pane.engine.encode_key(&k)
                    }
                    None => text.into_bytes(),
                };
                pane.write(&bytes);
                sent_input = true;
            }
            egui::Event::Ime(egui::ImeEvent::Commit(text)) if !pane.read_only() => {
                pane.pending_key = None;
                if !text.is_empty() {
                    pane.write(text.as_bytes());
                    sent_input = true;
                }
            }
            egui::Event::Paste(text) if !pane.read_only() => {
                let bytes = pane.engine.encode_paste(&text);
                pane.write(&bytes);
                sent_input = true;
            }
            egui::Event::Copy => {
                let copied = super::clipboard::copy(ui, pane);
                if !copied && !mac && !pane.read_only() {
                    // Ctrl+C with nothing selected is SIGINT.
                    pane.write(&[0x03]);
                    sent_input = true;
                }
            }
            egui::Event::Cut if !mac && !pane.read_only() => {
                pane.write(&[0x18]);
                sent_input = true;
            }
            _ => {}
        }
    }
    if let Some(k) = pane.pending_key.take() {
        // No text arrived (dead key, or a key egui does not report text
        // for): encode the bare key.
        let bytes = pane.engine.encode_key(&k);
        pane.write(&bytes);
        sent_input |= !bytes.is_empty();
    }
    if sent_input {
        // Typing snaps back to the prompt and drops the selection.
        if !pane.engine.scroll_state().at_bottom() {
            pane.engine.scroll_to_bottom();
        }
        if pane.drag.is_none() {
            pane.engine.clear_selection();
        }
        pane.await_echo(started);
    }
}

fn arrow_dir(key: Key) -> Option<(f32, f32)> {
    Some(match key {
        Key::ArrowLeft => (-1.0, 0.0),
        Key::ArrowRight => (1.0, 0.0),
        Key::ArrowUp => (0.0, -1.0),
        Key::ArrowDown => (0.0, 1.0),
        _ => return None,
    })
}

fn cell_at(pane: &TerminalPane, origin: Pos2, m: Metrics, p: Pos2) -> (ScreenPos, i32) {
    let size = pane.engine.size();
    let col = ((p.x - origin.x) / m.cell_w)
        .floor()
        .clamp(0.0, size.cols.saturating_sub(1) as f32) as u16;
    let vrow = ((p.y - origin.y) / m.cell_h).floor() as i32;
    let clamped = vrow.clamp(0, size.rows as i32 - 1);
    let s = pane.engine.scroll_state();
    (
        ScreenPos {
            row: (s.offset as i64 + clamped as i64).max(0) as u32,
            col,
        },
        vrow,
    )
}

fn handle_mouse(
    ui: &mut Ui,
    pane: &mut TerminalPane,
    resp: &egui::Response,
    origin: Pos2,
    m: Metrics,
    out: &mut PaneOutput,
) {
    let hovered = resp.hovered() || resp.dragged();
    let (scroll, mods, pointer) = ui.input(|i| {
        (
            i.smooth_scroll_delta.y,
            i.modifiers,
            i.pointer.interact_pos(),
        )
    });
    let reports_mouse = !pane.read_only() && pane.engine.mouse_tracking();
    if !reports_mouse || !ui.input(|i| i.focused) {
        pane.mouse_buttons.clear();
    }
    let tracking =
        reports_mouse && (!mods.shift || !pane.mouse_buttons.is_empty()) && pane.drag.is_none();
    let to_px = |p: Pos2| ((p.x - origin.x) * m.ppp, (p.y - origin.y) * m.ppp);

    // Wheel / trackpad.
    if hovered && scroll != 0.0 {
        ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
        if !tracking && pane.engine.alt_screen() && !pane.engine.alt_scroll() {
            pane.scroll_accum = 0.0;
        } else {
            pane.scroll_accum += scroll / m.cell_h;
        }
        let rows = pane.scroll_accum.trunc() as isize;
        if rows != 0 {
            if tracking {
                let sent = rows.clamp(-10, 10);
                pane.scroll_accum -= rows as f32;
                if let Some(p) = pointer {
                    let (x, y) = to_px(p);
                    let button = if sent > 0 {
                        MouseButton::WheelUp
                    } else {
                        MouseButton::WheelDown
                    };
                    for _ in 0..sent.unsigned_abs() {
                        let bytes = pane.engine.encode_mouse(&MouseInput {
                            action: MouseAction::Press,
                            button: Some(button),
                            x_px: x,
                            y_px: y,
                            mods,
                            any_button_down: false,
                        });
                        pane.write(&bytes);
                    }
                }
            } else if pane.engine.alt_screen() {
                // Alternate-scroll (mode 1007): wheel becomes arrow keys.
                let sent = rows.clamp(-10, 10);
                pane.scroll_accum -= rows as f32;
                let key = if sent > 0 {
                    Key::ArrowUp
                } else {
                    Key::ArrowDown
                };
                for _ in 0..sent.unsigned_abs() {
                    let bytes = pane.engine.encode_key(&KeyInput {
                        key,
                        mods: Modifiers::NONE,
                        action: KeyAction::Press,
                        text: None,
                    });
                    pane.write(&bytes);
                }
            } else {
                pane.scroll_accum -= rows as f32;
                pane.engine.scroll(-rows);
            }
        }
    }

    // Buttons.
    if tracking {
        let events = ui.input(|i| i.events.clone());
        for ev in events {
            match ev {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    let b = match button {
                        PointerButton::Primary => MouseButton::Left,
                        PointerButton::Middle => MouseButton::Middle,
                        PointerButton::Secondary => MouseButton::Right,
                        _ => continue,
                    };
                    let inside = accepts_press(ui, resp, pos);
                    if !route_button(
                        &mut pane.mouse_buttons,
                        b,
                        pressed,
                        inside && !modifiers.shift,
                    ) {
                        continue;
                    }
                    let (x, y) = to_px(resp.rect.clamp(pos));
                    let bytes = pane.engine.encode_mouse(&MouseInput {
                        action: if pressed {
                            MouseAction::Press
                        } else {
                            MouseAction::Release
                        },
                        button: Some(b),
                        x_px: x,
                        y_px: y,
                        mods: modifiers,
                        any_button_down: !pane.mouse_buttons.is_empty(),
                    });
                    pane.write(&bytes);
                }
                egui::Event::PointerMoved(pos)
                    if !pane.mouse_buttons.is_empty()
                        || (resp.hovered() && resp.rect.contains(pos)) =>
                {
                    let button = pane.mouse_buttons.last().copied();
                    let (x, y) = to_px(resp.rect.clamp(pos));
                    let bytes = pane.engine.encode_mouse(&MouseInput {
                        action: MouseAction::Motion,
                        button,
                        x_px: x,
                        y_px: y,
                        mods,
                        any_button_down: button.is_some(),
                    });
                    pane.write(&bytes);
                }
                _ => {}
            }
        }
        return;
    }

    // Selection: click / double-click word / triple-click line, then drag.
    // A short drag can start and finish in a single frame. The frame's
    // pointer position alone loses its anchor and sometimes its final cell.
    let buttons = ui.input(|i| primary_transitions(&i.events));
    for (p, pressed) in buttons {
        if !pressed {
            if let Some(drag) = pane.drag.take() {
                extend_selection(pane, drag, cell_at(pane, origin, m, p).0);
            }
            continue;
        }
        if !accepts_press(ui, resp, p) {
            continue;
        }
        let now = Instant::now();
        let clicks = match pane.last_click {
            Some((at, pos, n)) if now - at < MULTI_CLICK && (pos - p).length() < 6.0 => (n % 3) + 1,
            _ => 1,
        };
        pane.last_click = Some((now, p, clicks));
        let (anchor, _) = cell_at(pane, origin, m, p);
        let drag = DragSelect { anchor, clicks };
        extend_selection(pane, drag, anchor);
        pane.drag = Some(drag);
        out.clicked = true;
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        pane.drag = None;
    } else if let Some(drag) = pane.drag
        && let Some(p) = pointer
        && resp.dragged()
    {
        let (_, vrow) = cell_at(pane, origin, m, p);
        let rows = pane.engine.size().rows as i32;
        if vrow < 0 || vrow >= rows {
            pane.engine.scroll(if vrow < 0 { -1 } else { 1 });
            ui.ctx().request_repaint_after(Duration::from_millis(30));
        }
        extend_selection(pane, drag, cell_at(pane, origin, m, p).0);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
}

/// Underline the URL under the pointer and open it on a click.
fn link_input(
    ui: &mut Ui,
    t: &ThemeTokens,
    pane: &mut TerminalPane,
    resp: &egui::Response,
    origin: Pos2,
    m: Metrics,
) {
    let Some(p) = resp
        .hover_pos()
        .filter(|p| p.x >= origin.x && p.y >= origin.y)
    else {
        return;
    };
    let col = ((p.x - origin.x) / m.cell_w) as u16;
    let row = ((p.y - origin.y) / m.cell_h) as usize;
    let Some(link) = super::links::at(pane.engine.as_ref(), &pane.grid, row, col) else {
        return;
    };
    let painter = ui.painter_at(resp.rect);
    for &(row, start, end) in &link.cells {
        let y = origin.y + (row + 1) as f32 * m.cell_h - 1.0;
        painter.hline(
            origin.x + start as f32 * m.cell_w..=origin.x + end as f32 * m.cell_w,
            y,
            Stroke::new(1.0, t.c.terminal_fg),
        );
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    if link.explicit {
        resp.clone().on_hover_text_at_pointer(&link.url);
    }
    // A drag is a selection; a double-click already opened on its first.
    if resp.clicked() && !resp.double_clicked() && !resp.triple_clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(link.url));
    }
}

fn accepts_press(ui: &Ui, resp: &egui::Response, pos: Pos2) -> bool {
    resp.interact_rect.contains(pos)
        && ui.ctx().layer_id_at(pos) == Some(resp.layer_id)
        && (resp.contains_pointer()
            || resp.dragged()
            || resp.drag_stopped()
            || !resp
                .rect
                .contains(ui.input(|i| i.pointer.latest_pos().unwrap_or(pos))))
}

pub(super) fn primary_transitions(events: &[egui::Event]) -> Vec<(Pos2, bool)> {
    events
        .iter()
        .filter_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                ..
            } => Some((*pos, *pressed)),
            _ => None,
        })
        .collect()
}

fn extend_selection(pane: &mut TerminalPane, drag: DragSelect, head: ScreenPos) {
    match drag.clicks {
        1 if head != drag.anchor => pane.engine.select_range(drag.anchor, head),
        1 => pane.engine.clear_selection(),
        2 => pane.engine.select_word(drag.anchor, head),
        _ => pane.engine.select_line(drag.anchor, head),
    }
}

/// egui shares the event queue across panes. Pair button transitions
/// locally, even when the user drags across a divider before releasing.
fn route_button(
    held: &mut Vec<MouseButton>,
    button: MouseButton,
    pressed: bool,
    inside: bool,
) -> bool {
    if pressed {
        if inside && !held.contains(&button) {
            held.push(button);
            return true;
        }
    } else if let Some(index) = held.iter().position(|b| *b == button) {
        held.remove(index);
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &mut Ui,
    t: &ThemeTokens,
    pane: &mut TerminalPane,
    rect: Rect,
    origin: Pos2,
    m: Metrics,
    focused: bool,
    hits: &[(u32, u16, u16)],
    active_hit: Option<usize>,
) {
    let painter = ui.painter_at(rect);
    graphics::prepare(ui, pane);
    let g = &pane.grid;
    let default_fg = rgb(g.fg);
    let default_bg = rgb(g.bg);
    painter.rect_filled(rect, 0.0, default_bg);
    graphics::paint(&painter, pane, origin, m, Layer::BelowBackground);
    let cw = m.cell_w;
    let ch = m.cell_h;
    let cell_rect = |col: u16, row: usize, span: u16| {
        Rect::from_min_size(
            pos2(origin.x + col as f32 * cw, origin.y + row as f32 * ch),
            vec2(span as f32 * cw, ch),
        )
    };
    let font = mono(m.font, Weight::Regular);
    let bold = mono(m.font, Weight::SemiBold);
    let cursor = g
        .cursor
        .filter(|_| !pane.read_only() && pane.engine.scroll_state().at_bottom());
    let cursor_color = g.cursor_color.map(rgb).unwrap_or(t.c.terminal_cursor);
    let block_cursor_at = cursor
        .filter(|c| focused && c.shape == CursorShape::Block)
        .map(|c| (c.x, c.y as usize));
    let scroll = pane.engine.scroll_state();

    // Backgrounds, merged per run of equal colour.
    for (y, row) in g.rows.iter().enumerate() {
        let mut run: Option<(u16, u16, Color32)> = None;
        for (x, c) in row.cells.iter().enumerate() {
            let x = x as u16;
            let bg = if c.flags & attr::INVERSE != 0 {
                Some(c.fg.map(rgb).unwrap_or(default_fg))
            } else {
                c.bg.map(rgb)
            };
            match (run, bg) {
                (Some((s, e, col)), Some(b)) if b == col && e == x => run = Some((s, x + 1, col)),
                (r, b) => {
                    if let Some((s, e, col)) = r {
                        painter.rect_filled(cell_rect(s, y, e - s), 0.0, col);
                    }
                    run = b.map(|b| (x, x + 1, b));
                }
            }
        }
        if let Some((s, e, col)) = run {
            painter.rect_filled(cell_rect(s, y, e - s), 0.0, col);
        }
    }

    // Search hits, then the selection, under the text.
    for (i, &(srow, start, end)) in hits.iter().enumerate() {
        let color = if Some(i) == active_hit {
            t.c.terminal_search_active_match_bg
        } else {
            t.c.terminal_search_match_bg
        };
        for (srow, start, end) in hit_rows(srow, start, end, g.cols) {
            let Some(vrow) = (srow as u64).checked_sub(scroll.offset) else {
                continue;
            };
            if vrow >= g.rows.len() as u64 {
                continue;
            }
            painter.rect_filled(cell_rect(start, vrow as usize, end - start), 0.0, color);
        }
    }
    for (y, row) in g.rows.iter().enumerate() {
        if let Some((s, e)) = row.selection {
            painter.rect_filled(
                cell_rect(s, y, e.saturating_sub(s) + 1),
                0.0,
                t.c.terminal_selection,
            );
        }
    }

    graphics::paint(&painter, pane, origin, m, Layer::BelowText);

    // Text and decorations.
    let mut shapes: Vec<Shape> = Vec::new();
    // Most text is the same as in the last frame, so it is laid out by what it
    // depends on: this runs for every run of every row in every frame.
    let lay_out = |text: &str, bold_face: bool, italics: bool, color: Color32| {
        let key = (
            "terminal",
            text,
            bold_face,
            italics,
            color,
            m.font.to_bits(),
        );
        ui.fonts_mut(|fx| {
            fx.layout_keyed(key, || {
                let font = if bold_face { &bold } else { &font };
                if !italics {
                    return egui::text::LayoutJob::simple(
                        text.to_owned(),
                        font.clone(),
                        color,
                        f32::INFINITY,
                    );
                }
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    text,
                    0.0,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color,
                        italics,
                        ..Default::default()
                    },
                );
                job
            })
        })
    };
    let spare = std::cell::Cell::new(String::with_capacity(g.cols as usize));
    for (y, row) in g.rows.iter().enumerate() {
        let mut run: Option<Run> = None;
        let flush = |run: &mut Option<Run>, shapes: &mut Vec<Shape>| {
            if let Some(r) = run.take() {
                let trimmed = r.text.trim_end();
                if !trimmed.is_empty() {
                    shapes.push(Shape::galley(
                        pos2(
                            origin.x + r.col as f32 * cw,
                            origin.y + y as f32 * ch + m.text_dy,
                        ),
                        lay_out(trimmed, r.bold, r.italic, r.color),
                        r.color,
                    ));
                }
                spare.set(r.text);
            }
        };
        for (x, c) in row.cells.iter().enumerate() {
            let x = x as u16;
            if c.flags & attr::SPACER != 0 {
                continue;
            }
            let text = row.cell_text(c);
            let mut fg = c.fg.map(rgb).unwrap_or(default_fg);
            if c.flags & attr::INVERSE != 0 {
                fg = c.bg.map(rgb).unwrap_or(default_bg);
            }
            if c.flags & attr::FAINT != 0 {
                fg = mix(fg, default_bg, 0.5);
            }
            if block_cursor_at == Some((x, y)) {
                fg = default_bg;
            }
            let invisible = c.flags & attr::INVISIBLE != 0;
            let is_bold = c.flags & attr::BOLD != 0;
            let is_italic = c.flags & attr::ITALIC != 0;
            // Decorations span the cell (two for wide cells).
            let span = if c.flags & attr::WIDE != 0 { 2 } else { 1 };
            if c.flags & (attr::ANY_UNDERLINE | attr::STRIKETHROUGH | attr::OVERLINE) != 0 {
                decorate(
                    &mut shapes,
                    cell_rect(x, y, span),
                    c.flags,
                    c.underline_color.map(rgb).unwrap_or(fg),
                    m,
                );
            }
            let simple = text.len() <= 1 && text.bytes().all(|b| b.is_ascii());
            let glyph = if invisible || text.is_empty() {
                " "
            } else {
                text
            };
            if simple {
                let same = run.as_ref().is_some_and(|r| {
                    r.color == fg
                        && r.bold == is_bold
                        && r.italic == is_italic
                        && r.col as usize + r.text.len() == x as usize
                });
                if !same {
                    flush(&mut run, &mut shapes);
                    let mut text = spare.take();
                    text.clear();
                    run = Some(Run {
                        col: x,
                        text,
                        color: fg,
                        bold: is_bold,
                        italic: is_italic,
                    });
                }
                if let Some(r) = run.as_mut() {
                    r.text.push_str(glyph);
                }
            } else {
                flush(&mut run, &mut shapes);
                if !invisible {
                    let galley = lay_out(text, is_bold, false, fg);
                    // Centre fallback glyphs in their cell(s).
                    let cell = cell_rect(x, y, span);
                    let dx = ((cell.width() - galley.size().x) / 2.0).max(0.0);
                    shapes.push(Shape::galley(
                        pos2(cell.left() + dx, cell.top() + m.text_dy),
                        galley,
                        fg,
                    ));
                }
            }
        }
        flush(&mut run, &mut shapes);
    }
    painter.extend(shapes);

    graphics::paint(&painter, pane, origin, m, Layer::AboveText);

    // Cursor: block, or the DECSCUSR shape, while focused; an outline
    // otherwise. No blink, so the cursor never schedules frames.
    if let Some(c) = cursor {
        let span = if c.wide { 2 } else { 1 };
        let r = cell_rect(c.x, c.y as usize, span);
        if focused {
            ui.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect,
                    cursor_rect: r,
                    should_interrupt_composition: false,
                })
            });
        }
        // The bar and outline are 1 zoom-free px wide.
        let w = 1.0 / m.zoom;
        match (c.shape, focused) {
            (CursorShape::Block, true) => {
                painter.rect_filled(r, 0.0, cursor_color);
                if let Some(row) = g.rows.get(c.y as usize)
                    && let Some(cell) = row.cells.get(c.x as usize)
                {
                    let text = row.cell_text(cell);
                    if !text.trim().is_empty() {
                        let f = if cell.flags & attr::BOLD != 0 {
                            bold.clone()
                        } else {
                            font.clone()
                        };
                        painter.galley(
                            r.min + vec2(0.0, m.text_dy),
                            painter.layout_no_wrap(text.to_string(), f, default_bg),
                            default_bg,
                        );
                    }
                }
            }
            (CursorShape::Bar, true) => {
                painter.rect_filled(
                    Rect::from_min_size(r.min, vec2(w, r.height())),
                    0.0,
                    cursor_color,
                );
            }
            (CursorShape::Underline, true) => {
                painter.rect_filled(
                    Rect::from_min_max(pos2(r.left(), r.bottom() - w), r.max),
                    0.0,
                    cursor_color,
                );
            }
            _ => {
                painter.rect_stroke(
                    r,
                    CornerRadius::ZERO,
                    Stroke::new(w, cursor_color),
                    StrokeKind::Inside,
                );
            }
        }
    }

    // The overlay scrollbar: an 8px slider in
    // the thumb colour at the pane's right edge, over a track as tall as
    // the rows, whenever there is scrollback.
    if let Some(slider) = scrollbar_slider(rect, origin, m, g.rows.len(), scroll, t) {
        let hovered = ui.rect_contains_pointer(slider);
        painter.rect_filled(
            slider,
            CornerRadius::same((t.radii.sm / m.zoom).round() as u8),
            if hovered {
                t.c.scrollbar_thumb_hover
            } else {
                t.c.scrollbar_thumb
            },
        );
    }
}

/// The same track and minimum thumb geometry are used for hit testing
/// and painting. Keep the original grab offset even outside the pane.
fn scrollbar_input(
    ui: &mut Ui,
    pane: &mut TerminalPane,
    resp: &egui::Response,
    origin: Pos2,
    m: Metrics,
    t: &ThemeTokens,
) -> bool {
    let (pressed, down, pointer) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
        )
    });
    if !down && !pressed {
        return pane.thumb_grab.take().is_some();
    }
    let Some(pos) = pointer else { return false };
    let state = pane.engine.scroll_state();
    let rows = pane.engine.size().rows as usize;
    let Some(slider) = scrollbar_slider(resp.rect, origin, m, rows, state, t) else {
        pane.thumb_grab = None;
        return false;
    };
    if pressed && resp.contains_pointer() && pos.x >= slider.left() {
        pane.thumb_grab = Some(if slider.contains(pos) {
            pos.y - slider.top()
        } else {
            slider.height() / 2.0
        });
        pane.drag = None;
        resp.request_focus();
    }
    let Some(grab) = pane.thumb_grab else {
        return false;
    };
    let track = (rows as f32 * m.cell_h).min(resp.rect.bottom() - origin.y);
    let travel = track - slider.height();
    if travel > 0.0 {
        let fraction = ((pos.y - origin.y - grab) / travel).clamp(0.0, 1.0);
        let row = (fraction * state.total.saturating_sub(state.len) as f32).round() as u64;
        pane.engine.scroll_to_row(row);
    }
    true
}

/// The scrollbar slider rect, or `None` without scrollback.
fn scrollbar_slider(
    rect: Rect,
    origin: Pos2,
    m: Metrics,
    rows: usize,
    scroll: super::engine::ScrollState,
    t: &ThemeTokens,
) -> Option<Rect> {
    if scroll.total <= scroll.len || scroll.len == 0 {
        return None;
    }
    let track_h = (rows as f32 * m.cell_h).min(rect.bottom() - origin.y);
    let width = t.layout.scrollbar_size / m.zoom;
    let (y, h) = slider_span(track_h, MIN_SLIDER_PX / m.zoom, scroll);
    Some(Rect::from_min_size(
        pos2(rect.right() - width, origin.y + y),
        vec2(width, h),
    ))
}

/// A match split into the rows it covers; `end` past `cols` wraps.
fn hit_rows(row: u32, start: u16, end: u16, cols: u16) -> impl Iterator<Item = (u32, u16, u16)> {
    let cols = cols.max(1);
    let end = end.max(start + 1);
    (start / cols..=(end - 1) / cols).map(move |i| {
        let base = i * cols;
        (
            row + u32::from(i),
            start.max(base) - base,
            end.min(base.saturating_add(cols)) - base,
        )
    })
}

/// `(offset, height)` of the slider in a `track` tall track.
fn slider_span(track: f32, min: f32, s: super::engine::ScrollState) -> (f32, f32) {
    let h = (track * s.len as f32 / s.total.max(1) as f32)
        .max(min)
        .min(track);
    let range = s.total.saturating_sub(s.len).max(1) as f32;
    let y = (track - h) * (s.offset as f32 / range).clamp(0.0, 1.0);
    (y, h)
}

fn decorate(shapes: &mut Vec<Shape>, r: Rect, flags: u16, color: Color32, m: Metrics) {
    let w = (1.0 / m.ppp).max(1.0);
    let stroke = Stroke::new(w, color);
    let base = r.bottom() - w * 1.5;
    if flags & attr::UNDERLINE != 0 {
        shapes.push(Shape::hline(r.x_range(), base, stroke));
    }
    if flags & attr::DOUBLE_UNDERLINE != 0 {
        shapes.push(Shape::hline(r.x_range(), base, stroke));
        shapes.push(Shape::hline(r.x_range(), base - w * 2.0, stroke));
    }
    if flags & attr::CURLY_UNDERLINE != 0 {
        let amp = w.max(1.0);
        let steps = (r.width() / 2.0).ceil().max(2.0) as usize;
        let pts: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let x = r.left() + r.width() * i as f32 / steps as f32;
                let y = base + if i % 2 == 0 { -amp } else { amp };
                pos2(x, y)
            })
            .collect();
        shapes.push(Shape::line(pts, stroke));
    }
    if flags & attr::DOTTED_UNDERLINE != 0 {
        let mut x = r.left();
        while x < r.right() {
            shapes.push(Shape::hline(x..=(x + w * 2.0).min(r.right()), base, stroke));
            x += w * 4.0;
        }
    }
    if flags & attr::STRIKETHROUGH != 0 {
        shapes.push(Shape::hline(r.x_range(), r.center().y, stroke));
    }
    if flags & attr::OVERLINE != 0 {
        shapes.push(Shape::hline(r.x_range(), r.top() + w / 2.0, stroke));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::engine::ScrollState;

    /// JetBrains Mono: advance 600/1000 em, ascent + descent 1320/1000 em.
    fn jetbrains(size: f32, ppp: f32, zoom: f32) -> Metrics {
        cell_metrics(size, size * 0.6, size * 1.32, ppp, zoom)
    }

    #[test]
    fn cells_are_9_by_20_px_at_zoomed_13pt_on_2x() {
        // `terminal_font_size` 13 at UI zoom 15/13 on a 2x display: 15px
        // JetBrains Mono in 9 x 20 px cells.
        let zoom = 15.0 / 13.0;
        let m = jetbrains(13.0, 2.0 * zoom, zoom);
        assert!((m.cell_w * zoom - 9.0).abs() < 1e-3, "{m:?}");
        assert!((m.cell_h * zoom - 20.0).abs() < 1e-3, "{m:?}");
        // 19.8 px of text centred in the 20 px row.
        assert!((m.text_dy * zoom - 0.1).abs() < 1e-3, "{m:?}");
    }

    #[test]
    fn bundled_font_has_the_assumed_metrics() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let mut got = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            got = Some(metrics(ui, 13.0));
        });
        out.textures_delta.clear();
        let m = got.expect("ran a frame");
        assert!((m.cell_w - 13.0 * 0.6).abs() < 0.01, "{m:?}");
        let row = m.cell_h - 2.0 * m.text_dy;
        assert!((row - 13.0 * 1.32).abs() < 0.05, "{m:?}");
    }

    #[test]
    fn row_height_rounds_up_to_device_pixels() {
        // 11 px at 1x: 14.52 -> 15 (height is rounded up).
        let m = jetbrains(11.0, 1.0, 1.0);
        assert_eq!(m.cell_h, 15.0);
        // An exact fit is not bumped by float noise.
        let m = cell_metrics(10.0, 6.0, 15.0, 2.0, 1.0);
        assert_eq!(m.cell_h, 15.0);
    }

    #[test]
    fn grid_fits_like_the_fit_addon() {
        let zoom = 15.0 / 13.0;
        let m = jetbrains(13.0, 2.0 * zoom, zoom);
        // A 504 x 673 pt (visual) container: (504 - 14) / 9 = 54 cols,
        // 673 / 20 = 33 rows.
        let (cols, rows) = fit_grid(504.0 / zoom, 673.0 / zoom, &m);
        assert_eq!((cols, rows), (54, 33));
        // Tiny panes keep the minimum grid.
        assert_eq!(fit_grid(1.0, 1.0, &m), (MIN_COLS, MIN_ROWS));
    }

    #[test]
    fn copy_shortcut_uses_the_selected_cells_once_and_removes_the_highlight() {
        let ctx = egui::Context::default();
        let mut terminals = crate::terminal::Terminals::default();
        let id = terminals
            .open_transcript(&ctx, &uuid::Uuid::new_v4().to_string(), 1)
            .unwrap();
        let pane = terminals.panes.get_mut(&id).unwrap();
        pane.engine.feed("test Δ 東京\r\nsecond line".as_bytes());
        pane.engine
            .select_range(ScreenPos { row: 0, col: 5 }, ScreenPos { row: 1, col: 5 });
        assert_eq!(
            pane.engine.selection_text().as_deref(),
            Some("Δ 東京\nsecond")
        );
        let map = crate::keymap::Keymap::from_settings(&Default::default());
        let mut copy = || {
            let input = egui::RawInput {
                events: vec![egui::Event::Copy],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                handle_keys(ui, pane, &mut PaneOutput::default(), &map)
            });
            output.textures_delta.clear();
            output
                .platform_output
                .commands
                .into_iter()
                .filter_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(copy(), ["Δ 東京\nsecond"]);
        assert!(
            copy().is_empty(),
            "a second Copy with no selection must leave the clipboard alone"
        );
        assert!(pane.engine.selection_text().is_none());
    }

    #[test]
    fn fast_selection_keeps_both_endpoints_in_a_single_frame() {
        let press = |x, pressed| egui::Event::PointerButton {
            pos: pos2(x, 42.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let events = [
            press(10.0, true),
            egui::Event::PointerMoved(pos2(18.0, 42.0)),
            press(46.0, false),
        ];
        assert_eq!(
            primary_transitions(&events),
            vec![(pos2(10.0, 42.0), true), (pos2(46.0, 42.0), false)]
        );
    }

    #[test]
    fn only_the_press_owner_gets_drag_releases() {
        let mut left = Vec::new();
        let mut right = Vec::new();
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            assert!(route_button(&mut left, button, true, true));
            assert!(!route_button(&mut right, button, true, false));
            assert_eq!(left.last(), Some(&button));
            assert!(!route_button(&mut right, button, false, true));
            assert!(route_button(&mut left, button, false, false));
            assert!(!route_button(&mut left, button, false, true));
        }
        assert!(left.is_empty() && right.is_empty());
    }

    #[test]
    fn wrapped_hits_paint_each_row() {
        let rows = |s, e| hit_rows(3, s, e, 10).collect::<Vec<_>>();
        assert_eq!(rows(2, 5), [(3, 2, 5)]);
        assert_eq!(rows(8, 23), [(3, 8, 10), (4, 0, 10), (5, 0, 3)]);
    }

    #[test]
    fn slider_tracks_the_viewport() {
        let s = |offset, len, total| ScrollState { total, offset, len };
        // At the bottom of 165 rows with 33 visible: the slider ends at the
        // track's end and is 33/165 of it.
        let (y, h) = slider_span(660.0, 10.0, s(132, 33, 165));
        assert!((h - 132.0).abs() < 1e-3 && (y + h - 660.0).abs() < 1e-3);
        // Scrolled to the top.
        assert_eq!(slider_span(660.0, 10.0, s(0, 33, 165)).0, 0.0);
        // Long scrollback keeps the minimum slider.
        assert_eq!(slider_span(660.0, 10.0, s(0, 33, 100_000)).1, 10.0);
    }
}

#[cfg(test)]
mod graphics_tests;
