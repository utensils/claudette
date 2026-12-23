//! File tab host (`F1`): the `File Edit View Go` menu row, the path row,
//! then the native code editor (`crate::editor`) with its overlays and
//! optional minimap. Also hosts `path_bar`, the diff viewer's header.

#[cfg(test)]
pub(crate) mod commands_tests;
mod markdown;
mod preview;

use egui::{Key, Modifiers, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::editor::intel::{self, Do};
use crate::editor::menu::{self, MenuCmd, MenuCtx};
use crate::editor::view::{self, Request};
use crate::editor::{self, DocStatus, Pref, minimap, overlay};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use crate::ui::icons;
use crate::ui::primitives::{icon_button, loading_label, truncated};
use crate::views::palette::{places, symbols};

use super::Cx;

/// The 39px bar shared by the file and diff viewers. Returns true on Close.
pub fn path_bar(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    path: &str,
    extra: impl FnOnce(&mut Ui),
) -> bool {
    let (bar, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), t.layout.tab_bar_h),
        Sense::hover(),
    );
    let p = ui.painter().clone();
    p.rect_filled(bar, 0.0, t.c.chat_header_bg);
    p.hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    icons::paint(
        &p,
        Rect::from_min_size(
            pos2(bar.left() + 20.0, bar.center().y - 7.0),
            Vec2::splat(14.0),
        ),
        glyph,
        t.c.text_muted,
    );
    // Actions first (right to left), so the path truncates into whatever
    // they leave instead of being painted over at narrow widths.
    let name_x = bar.left() + 42.0;
    let mut closed = false;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(name_x, bar.top()),
                pos2(bar.right() - 16.0, bar.bottom()),
            ))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 10.0;
    if icon_button(&mut child, t, "close", "Close (Esc)", false).clicked() {
        closed = true;
    }
    extra(&mut child);
    let actions_left = child.min_rect().left();
    let room = (actions_left - 10.0 - name_x).max(24.0);
    let g = truncated(
        ui,
        path,
        mono(13.0, Weight::Regular),
        t.c.text_primary,
        room.min(bar.width() * 0.6),
    );
    p.galley(
        pos2(name_x, bar.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary,
    );
    closed
        || !egui::Popup::is_any_open(ui.ctx())
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
            && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none())
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, workspace_id: &str, path: &str) {
    let t = cx.t;
    let k = editor::key(workspace_id, path);
    if !s.docs.contains_key(&k)
        && let Some(root) = s
            .workspace(workspace_id)
            .and_then(|w| w.worktree_path.clone())
    {
        editor::open(s, workspace_id, path, root);
    }
    // A pending operation is allowed to replace a *clean* destination doc.
    // Prevent edits in this short interval, including through menu commands.
    let changing = s.explorer.changing(workspace_id, path);
    if changing {
        ui.disable();
    }
    let prefs = s.editor_prefs;
    let workspace_file = !std::path::Path::new(path).is_absolute();
    let agent = s.docs.get(&k).and_then(editor::Doc::agent_kind);
    let close_keys = keys(&s.os.keymap, "global.close-tab");
    let file_keys = keys(&s.os.keymap, "global.open-command-palette-file-mode");
    let format_keys = keys(&s.os.keymap, FORMAT);
    let symbol_keys = keys(&s.os.keymap, SYMBOLS);
    if let Some(d) = s.docs.get_mut(&k) {
        d.keys.format = format_keys.clone().unwrap_or_default();
        d.keys.symbols = symbol_keys.clone().unwrap_or_default();
    }
    let back_keys = keys(&s.os.keymap, BACK);
    let can_go_back = intel::can_go_back(s, workspace_id);
    let code_keys = Do::ALL.map(|d| keys(&s.os.keymap, d.hotkey()));
    if let Some(d) = s.docs.get_mut(&k) {
        let of = |what: &Do| {
            let i = Do::ALL.iter().position(|d| d == what);
            i.and_then(|i| code_keys[i].clone()).unwrap_or_default()
        };
        d.keys.code = Do::MENU.iter().map(of).collect();
    }
    let code: Vec<(bool, Option<String>)> = Do::ALL
        .into_iter()
        .zip(code_keys)
        .map(|(what, keys)| {
            let doc = s.docs.get(&k).filter(|d| d.source_visible());
            (doc.is_some_and(|d| what.offered(d)), keys)
        })
        .collect();
    let menu_ctx = match s.docs.get(&k) {
        Some(d) => MenuCtx {
            workspace_file,
            dirty: d.is_dirty(),
            ready: d.source_visible(),
            editable: d.source_visible() && !d.buf.read_only(),
            can_undo: d.source_visible() && d.history.can_undo(),
            can_redo: d.source_visible() && d.history.can_redo(),
            has_changes: d.source_visible() && !d.gutter.marks.is_empty(),
            close_keys,
            file_keys,
            format_keys,
            symbol_keys,
            code,
            can_go_back,
            back_keys,
            prefs,
        },
        None => MenuCtx {
            workspace_file,
            dirty: false,
            ready: false,
            editable: false,
            can_undo: false,
            can_redo: false,
            has_changes: false,
            close_keys,
            file_keys,
            format_keys,
            symbol_keys,
            code,
            can_go_back,
            back_keys,
            prefs,
        },
    };
    let picked = menu::bar(ui, t, &menu_ctx);
    let dirty = menu_ctx.dirty;
    let saving = s.docs.get(&k).is_some_and(|d| d.saving.is_some());
    let mode = s
        .docs
        .get(&k)
        .filter(|d| markdown::available(d))
        .map(|d| d.preview);
    let chip = intel::status::of(s, workspace_id, path);
    let (save, toggle, problem) = path_row(
        ui,
        t,
        path,
        (dirty, saving),
        mode,
        agent,
        chip.as_ref(),
        &s.os.keymap,
    );
    if save {
        editor::save(s, workspace_id, path);
    }
    let mut rendered = mode == Some(true);
    if mode.is_some()
        && !changing
        && (toggle || markdown::shortcut(ui, s, workspace_id, path, markdown::ACTION))
    {
        rendered = !rendered;
        if let Some(d) = s.docs.get_mut(&k) {
            d.preview = rendered;
        }
        let id = egui::Id::unique(("editor", workspace_id, path));
        if rendered {
            ui.memory_mut(|m| m.surrender_focus(id));
        } else {
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    // The viewer itself takes focus on a press outside the editor; undo
    // of a file operation needs that.
    let pane = ui.max_rect();
    if let Some(pos) = ui.input(|i| {
        let pressed = i.pointer.any_pressed();
        i.pointer.interact_pos().filter(|_| pressed)
    }) {
        let here = pane.contains(pos) && ui.ctx().layer_id_at(pos) == Some(ui.layer_id());
        s.explorer.viewer = here;
        if here && pos.y < ui.cursor().top() {
            let id = egui::Id::unique(("editor", workspace_id, path));
            ui.memory_mut(|m| m.surrender_focus(id));
        }
    }

    // File-pane chords that work without editor focus (the editor's own
    // bindings need focus; these don't).
    let nothing_focused = ui.memory(|m| m.focused().is_none());
    let mut cmds: Vec<MenuCmd> = picked.into_iter().collect();
    cmds.extend(s.docs.get_mut(&k).and_then(|d| d.asked.take()));
    cmds.extend(problem.map(MenuCmd::Code));
    if menu_ctx.editable && !changing && markdown::shortcut(ui, s, workspace_id, path, FORMAT) {
        cmds.push(MenuCmd::Format);
    }
    if menu_ctx.ready && !changing && markdown::shortcut(ui, s, workspace_id, path, SYMBOLS) {
        cmds.push(MenuCmd::GoToSymbol);
    }
    // The file tree has a use of its own for F2.
    let tree = egui::Id::unique(("files-tree", workspace_id));
    if !changing && !ui.memory(|m| m.has_focus(tree)) {
        for (what, (on, _)) in Do::ALL.into_iter().zip(&menu_ctx.code) {
            if *on && markdown::shortcut(ui, s, workspace_id, path, what.hotkey()) {
                cmds.push(MenuCmd::Code(what));
            }
        }
        if menu_ctx.can_go_back && markdown::shortcut(ui, s, workspace_id, path, BACK) {
            cmds.push(MenuCmd::Back);
        }
    }
    if nothing_focused
        && !changing
        && s.explorer.edit.is_none()
        && s.confirm.is_none()
        && ui.memory(|m| m.top_modal_layer().is_none())
    {
        let hit = |m: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(m, key));
        if menu_ctx.editable && hit(Modifiers::COMMAND, Key::S) {
            cmds.push(MenuCmd::Save);
        }
        if menu_ctx.editable && hit(Modifiers::COMMAND | Modifiers::ALT, Key::F) {
            cmds.push(MenuCmd::Replace);
        } else if menu_ctx.ready && hit(Modifiers::COMMAND, Key::F) {
            cmds.push(MenuCmd::Find);
        }
        if menu_ctx.ready && hit(Modifiers::CTRL, Key::G) {
            cmds.push(MenuCmd::GoToLine);
        }
        let undo =
            s.os.keymap
                .effective_of("file-viewer.undo-file-operation")
                .and_then(crate::keymap::parse);
        if s.explorer.viewer
            && let Some(chord) = undo
            && ui.input_mut(|i| take_chord(i, &chord))
        {
            s.act(Action::Explorer(crate::explorer::Intent::Undo(
                workspace_id.into(),
            )));
        }
    }

    let status = s.docs.get(&k).map(|d| d.status.clone());
    match status {
        None | Some(DocStatus::Loading) => {
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                let label = tr("chat", "file_loading").trim_end_matches('…');
                loading_label(ui, t, label, std::time::Instant::now());
            });
        }
        Some(DocStatus::Image { image, bytes }) => preview::image(ui, t, &image, bytes),
        Some(DocStatus::Failed(e)) => {
            preview::message(ui, t, &tf("chat", "file_load_failed", &[("error", &e)]));
        }
        Some(DocStatus::Ready | DocStatus::Large(_)) if rendered => {
            let host = crate::ui::blocks::BlockHost {
                enabled: s
                    .settings
                    .get("rich_blocks_enabled")
                    .is_none_or(|v| v != "false"),
                workspace_id: workspace_file.then(|| workspace_id.into()),
                files: s
                    .file_lists
                    .get(workspace_id)
                    .and_then(|l| l.files.as_ref()?.as_ref().ok())
                    .cloned(),
                source: Some(path.into()),
                worktree: s
                    .workspace(workspace_id)
                    .filter(|_| workspace_file)
                    .and_then(|w| w.worktree_path.as_ref())
                    .map(Into::into),
                ..Default::default()
            };
            if let Some(doc) = s.docs.get_mut(&k) {
                markdown::show(ui, t, doc, host);
            }
        }
        Some(DocStatus::Ready | DocStatus::Large(_)) => {
            let mut area = ui.available_rect_before_wrap();
            ui.allocate_rect(area, Sense::hover());
            if let Some(DocStatus::Large(text)) = s.docs.get(&k).map(|d| &d.status)
                && (text.agent.is_none() && !text.library || text.truncated)
            {
                area = preview::large_footer(ui, t, text, area);
            }
            let mm_w = if prefs.minimap {
                minimap::WIDTH.min(area.width() * 0.2)
            } else {
                0.0
            };
            let code = Rect::from_min_max(area.min, pos2(area.right() - mm_w, area.bottom()));
            if let Some(doc) = s.docs.get_mut(&k) {
                // Never put the first search result behind Find. On wide
                // panes the floating control has room beside most lines.
                let mut source = code;
                if let Some(find) = &doc.find
                    && code.width() < 620.
                {
                    let inset = overlay::find_height(find, code);
                    source.min.y += inset.min((code.height() - 60.).max(0.));
                }
                // Before the editor, which would take the keys.
                if s.palette.is_some() || s.finder.is_some() {
                    symbols::cancel(doc);
                    doc.intel.places = None;
                }
                doc.refocus |= symbols::show(ui.ctx(), t, doc);
                let (place, closed) = places::show(ui.ctx(), t, &mut doc.intel.places);
                doc.refocus |= closed;
                doc.intel.go = place.or(doc.intel.go.take());
                if doc.refocus {
                    // A list that has just closed still holds the keyboard.
                    if ui.memory(|m| m.top_modal_layer().is_none()) {
                        let id = egui::Id::unique(("editor", workspace_id, path));
                        ui.memory_mut(|m| m.request_focus(id));
                        doc.refocus = false;
                    }
                    ui.ctx().request_repaint();
                }
                let (requests, focused) = view::code_area(ui, t, doc, &prefs, source);
                if prefs.minimap {
                    let mm = Rect::from_min_max(pos2(code.right(), area.top()), area.max);
                    minimap::show(ui, t, doc, mm, prefs.line_height());
                }
                let mut refocus = overlay::find_widget(ui, t, doc, code);
                refocus |= overlay::goto_bar(ui, t, doc, code);
                refocus |= intel::show_rename(ui, t, doc, code);
                if refocus {
                    ui.memory_mut(|m| {
                        m.request_focus(egui::Id::unique(("editor", workspace_id, path)))
                    });
                }
                s.editor_focused |= focused;
                for r in requests {
                    cmds.push(match r {
                        Request::Palette => {
                            s.act(Action::OpenPalette);
                            continue;
                        }
                        Request::Save => MenuCmd::Save,
                        Request::Format => MenuCmd::Format,
                        Request::Symbols => MenuCmd::GoToSymbol,
                        Request::Code(what) => MenuCmd::Code(what),
                        Request::ZoomIn => MenuCmd::ZoomIn,
                        Request::ZoomOut => MenuCmd::ZoomOut,
                        Request::ZoomReset => MenuCmd::ZoomReset,
                    });
                }
            }
            if let Some(wait) = editor::sync_gutter(s, workspace_id, path) {
                ui.ctx().request_repaint_after(wait);
            }
        }
    }
    if !changing {
        for c in cmds {
            run(ui, s, workspace_id, path, c);
        }
        intel::go(s, workspace_id, path);
    }
    // Undo may have reached a baseline superseded by an external write.
    if dirty
        && s.docs
            .get(&k)
            .is_some_and(|d| d.externally_changed && !d.is_dirty())
    {
        editor::refresh(s, workspace_id, path);
    }
}

const FORMAT: &str = "file-viewer.format-document";
const SYMBOLS: &str = "file-viewer.go-to-symbol";
const BACK: &str = "file-viewer.go-back";

/// An action's live shortcut, as menus write it.
fn keys(map: &crate::keymap::Keymap, action: &str) -> Option<String> {
    use crate::views::settings::sections::workspace::hotkeys::binding_parts;
    let mac = cfg!(target_os = "macos");
    let parts = binding_parts(Some(map.effective_of(action)?), mac);
    Some(parts.join(if mac { "" } else { "+" }))
}

fn format(s: &mut AppState, ws: &str, path: &str) {
    use crate::backend::ToastKind;
    use crate::editor::format::Refusal;
    let Some(d) = s.docs.get_mut(&editor::key(ws, path)) else {
        return;
    };
    if d.format_by_server() {
        return;
    }
    let (kind, message) = match d.format() {
        Ok(()) => return,
        Err(Refusal::Unsupported) => {
            let text = tr("chat", "editor_format_unsupported");
            (ToastKind::Info, text.to_owned())
        }
        Err(Refusal::Unbalanced(line)) => {
            let text = tf("chat", "editor_format_unbalanced", &[("line", &line)]);
            (ToastKind::Error, text)
        }
    };
    s.toasts.push(kind, message);
}

fn take_chord(i: &mut egui::InputState, chord: &crate::keymap::Chord) -> bool {
    let mac = cfg!(target_os = "macos");
    let found = i.events.iter().position(|e| {
        matches!(e, egui::Event::Key { key, physical_key, modifiers, pressed: true, repeat: false }
            if chord.matches(*key, *physical_key, *modifiers, mac))
    });
    found.map(|at| i.events.remove(at)).is_some()
}

/// Execute a menu command or shortcut against the open doc.
fn run(ui: &Ui, s: &mut AppState, ws: &str, path: &str, cmd: MenuCmd) {
    let k = editor::key(ws, path);
    let focus_editor = |ui: &Ui| {
        ui.memory_mut(|m| m.request_focus(egui::Id::unique(("editor", ws, path))));
    };
    match cmd {
        MenuCmd::Save => editor::save(s, ws, path),
        MenuCmd::Revert => editor::revert(s, ws, path),
        MenuCmd::RevealInFiles => {
            s.right_open = true;
            s.right_tab = crate::state::RightTab::Files;
            s.file_filter.remove(ws);
            s.open_file_tab(ws, path);
            crate::explorer::reveal(s, ws, path);
            s.explorer.focus = Some(ws.into());
        }
        MenuCmd::Close => s.act(Action::CloseFileTab {
            workspace_id: ws.to_string(),
            path: path.to_string(),
        }),
        MenuCmd::Undo
        | MenuCmd::Redo
        | MenuCmd::Find
        | MenuCmd::Replace
        | MenuCmd::GoToLine
        | MenuCmd::GoToSymbol
        | MenuCmd::NextChange
        | MenuCmd::PrevChange => {
            let Some(d) = s.docs.get_mut(&k) else { return };
            match cmd {
                MenuCmd::Undo => d.undo(),
                MenuCmd::Redo => d.redo(),
                MenuCmd::Find => d.open_find(false),
                MenuCmd::Replace => d.open_find(true),
                MenuCmd::GoToLine => {
                    d.goto = Some(String::new());
                    d.find = None;
                }
                MenuCmd::GoToSymbol => {
                    symbols::open(d);
                    ui.ctx().request_repaint();
                }
                MenuCmd::NextChange => d.goto_change(true),
                MenuCmd::PrevChange => d.goto_change(false),
                _ => {}
            }
            if matches!(
                cmd,
                MenuCmd::Undo | MenuCmd::Redo | MenuCmd::NextChange | MenuCmd::PrevChange
            ) {
                focus_editor(ui);
            }
        }
        MenuCmd::Code(what) => {
            if let Some(d) = s.docs.get_mut(&k) {
                d.intel(what);
            }
            focus_editor(ui);
        }
        MenuCmd::Back => intel::back(s, ws),
        MenuCmd::Format => {
            format(s, ws, path);
            focus_editor(ui);
        }
        MenuCmd::CopyContents => {
            if let Some(d) = s.docs.get(&k) {
                let text = d.text();
                crate::explorer::copy(s, text, "editor_toast_copied_contents");
            }
        }
        MenuCmd::CopyPath => {
            let text = match s.workspace(ws).and_then(|w| w.worktree_path.clone()) {
                Some(wt) => std::path::Path::new(&wt)
                    .join(path)
                    .to_string_lossy()
                    .into_owned(),
                None => path.to_string(),
            };
            crate::explorer::copy(s, text, "files_toast_copied_path");
        }
        MenuCmd::CopyRelativePath => {
            crate::explorer::copy(s, path.to_string(), "files_toast_copied_relative_path");
        }
        MenuCmd::ToggleWordWrap => editor::toggle_pref(s, Pref::WordWrap),
        MenuCmd::ToggleMinimap => editor::toggle_pref(s, Pref::Minimap),
        MenuCmd::ToggleLineNumbers => editor::toggle_pref(s, Pref::LineNumbers),
        MenuCmd::ToggleGutterBase => editor::toggle_pref(s, Pref::GutterBase),
        MenuCmd::ZoomIn => editor::zoom(s, editor::ZOOM_STEP),
        MenuCmd::ZoomOut => editor::zoom(s, -editor::ZOOM_STEP),
        MenuCmd::ZoomReset => editor::zoom(s, 0.0),
        MenuCmd::GoToFile => s.act(Action::OpenFinder),
    }
}

/// The 31px path row: the worktree-relative path in mono, plus a Save
/// button while the buffer has unsaved edits. Returns true on Save.
#[allow(clippy::too_many_arguments)]
fn path_row(
    ui: &mut Ui,
    t: &ThemeTokens,
    path: &str,
    (dirty, saving): (bool, bool),
    mode: Option<bool>,
    agent: Option<claudette::agent_files::AgentFileKind>,
    chip: Option<&intel::status::Chip>,
    map: &crate::keymap::Keymap,
) -> (bool, bool, Option<Do>) {
    // 20px side padding, the path in 12px mono `--text-muted`,
    // leading directories ellipsized first, an 8px accent dot when dirty and
    // an icon-only Save button on the right.
    let save = (dirty || saving) && mode != Some(true);
    let height = if save || mode.is_some() { 37.0 } else { 31.0 };
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let mut end = row.right() - 20.0;
    if save {
        end -= 30.0;
    }
    let toggle = if let Some(active) = mode {
        let rect = Rect::from_center_size(pos2(end - 31.5, row.center().y), vec2(63.0, 24.0));
        end = rect.left() - 12.0;
        markdown::buttons(ui, t, rect, map, active)
    } else {
        false
    };
    if let Some(kind) = agent {
        end = preview::badge(ui, t, kind, row, end);
    }
    let mut problem = None;
    if let Some(chip) = chip.filter(|_| mode != Some(true)) {
        (end, problem) = intel::status::show(ui, t, chip, row, end);
    }
    let font = mono(12.0, Weight::Regular);
    let char_w = ui.fonts_mut(|f| f.glyph_width(&font, 'x')).max(1.0);
    let room = (end - row.left() - 20.0 - if dirty { 14.0 } else { 0.0 }).max(0.0);
    let shown = elide_start(path, (room / char_w).floor() as usize);
    let mut g = ui
        .painter()
        .layout_no_wrap(shown.clone(), font.clone(), t.c.text_muted);
    if g.size().x > room {
        // Wide glyphs (CJK, emoji) can exceed the mono column estimate.
        let mut lo = 0usize;
        let mut hi = shown.chars().count();
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let probe =
                ui.painter()
                    .layout_no_wrap(elide_start(&shown, mid), font.clone(), t.c.text_muted);
            if probe.size().x <= room {
                lo = mid;
                g = probe;
            } else {
                hi = mid - 1;
            }
        }
    }
    if shown != path || g.text() != path {
        resp.on_hover_text(path);
    }
    let gw = g.size().x.min(room);
    let x = row.left() + 20.0;
    if gw > 0.0 {
        ui.painter()
            .with_clip_rect(
                Rect::from_min_max(pos2(x, row.top()), pos2(x + room, row.bottom()))
                    .intersect(ui.clip_rect()),
            )
            .galley(
                pos2(x, row.center().y - g.size().y / 2.0),
                g,
                t.c.text_muted,
            );
    }
    if dirty {
        ui.painter()
            .circle_filled(pos2(x + gw + 10.0, row.center().y), 4.0, t.c.accent_primary);
    }
    ui.painter().hline(
        row.x_range(),
        row.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let mut clicked = false;
    if save {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(row.right() - 60.0, row.top()),
                    pos2(row.right() - 20.0, row.bottom()),
                ))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let tip = if saving {
            "Saving…"
        } else {
            tr("chat", "file_tooltip_save")
        };
        let resp = icon_button(&mut child, t, "save", tip, false);
        clicked = resp.clicked() && !saving;
    }
    (clicked, toggle, problem)
}

/// `direction: rtl` ellipsis: keep the end of `path` (the filename) and
/// drop leading characters behind a `…` when it is wider than `cols`.
pub(super) fn elide_start(path: &str, cols: usize) -> String {
    let n = path.chars().count();
    if n <= cols {
        return path.to_string();
    }
    let keep = cols.saturating_sub(1);
    let tail: String = path.chars().skip(n - keep).collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_keep_the_filename() {
        assert_eq!(elide_start("src/lib.rs", 20), "src/lib.rs");
        // Ten columns: the ellipsis plus the last nine characters.
        assert_eq!(elide_start("apps/macos/src/lib.rs", 10), "…rc/lib.rs");
        assert_eq!(elide_start("apps/macos/src/lib.rs", 11), "…src/lib.rs");
        assert_eq!(elide_start("abc", 0), "…");
    }

    #[test]
    fn copy_path_without_a_worktree_copies_the_relative_path() {
        let ctx = egui::Context::default();
        let mut s = AppState::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            run(ui, &mut s, "w", "src/a.rs", MenuCmd::CopyPath)
        });
        out.textures_delta.clear();
        assert!(matches!(s.actions.as_slice(), [Action::Copy(p)] if p == "src/a.rs"));
    }

    #[test]
    fn undoing_a_file_operation_needs_a_press_in_the_viewer_outside_the_editor() {
        use crate::ui::testing::Stage;
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            workspaces: vec![crate::state::tests_support::workspace("w")],
            ..Default::default()
        };
        s.os.refresh_keymap(&s.settings);
        let mut doc = editor::Doc::new("w", "a.rs");
        doc.load("fn a() {}");
        s.docs.insert(editor::key("w", "a.rs"), doc);
        let appearance = crate::theme::Appearance::default();
        let cx = Cx {
            t: &t,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &themes,
            appearance: &appearance,
            db_path: std::path::Path::new(""),
            version: "",
        };
        let undone = |s: &AppState| {
            let undo = |a: &Action| matches!(a, Action::Explorer(crate::explorer::Intent::Undo(ws)) if ws == "w");
            s.actions.iter().any(undo)
        };
        let cmd = Modifiers::COMMAND
            | if cfg!(target_os = "macos") {
                Modifiers::MAC_CMD
            } else {
                Modifiers::CTRL
            };
        let mut stage = Stage::new(700., 400.);
        let mut run = |s: &mut AppState, press: Option<&str>| {
            let mut draw = |ui: &mut Ui| show(ui, s, &cx, "w", "a.rs");
            stage.frame(vec![], Modifiers::NONE, &mut draw);
            stage.frame(vec![], Modifiers::NONE, &mut draw);
            if let Some(text) = press {
                let at = stage.at(text).center();
                stage.wait();
                stage.click(at, &mut draw);
            }
            stage.key(Key::Z, cmd, &mut draw);
        };
        run(&mut s, None);
        assert!(!undone(&s));
        run(&mut s, Some("fn a() {}"));
        assert!(!undone(&s), "the editor undoes text");
        // The path row: nothing keeps the focus there.
        run(&mut s, Some("a.rs"));
        assert!(undone(&s));
    }

    #[test]
    fn code_metrics_at_default_zoom() {
        // 13px code at zoom 1.0.
        assert_eq!(editor::BASE_FONT_SIZE, 13.0);
        let line = if cfg!(target_os = "macos") { 20. } else { 18. };
        assert_eq!(editor::EditorPrefs::default().line_height(), line);
    }
}
