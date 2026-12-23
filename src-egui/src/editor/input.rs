//! Editor chords and mouse gestures beyond plain caret movement, and the
//! right-click menu.
use super::Doc;
use super::buffer::{Pos, Selection};
use super::intel::Do;
use super::view::Request;
use crate::i18n::t as tr;
use crate::os::clipboard::{OsClipboard, TextClipboard};
use crate::theme::ThemeTokens;
use egui::output::IMEOutput;
use egui::{Button, Key, Modifiers, PointerButton, Rect, Response, Ui};

/// What a pressed mouse button is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    Caret,
    /// The cursor ⌥-click added.
    Added,
    Columns(Pos),
}

const MAC: bool = cfg!(target_os = "macos");

/// Shortcuts that can be changed in Settings, as the context menu shows them.
#[derive(Debug, Clone, Default)]
pub struct MenuKeys {
    pub format: String,
    pub symbols: String,
    /// One for each of [`intel::Do::MENU`].
    pub code: Vec<String>,
}

/// App shortcuts that mean something else while the editor has focus.
pub fn owns(key: Key, m: Modifiers) -> bool {
    m.command && !m.shift && !m.alt && matches!(key, Key::D | Key::Slash)
}

/// Run an editor chord. False: not one.
pub fn chord(ui: &Ui, doc: &mut Doc, key: Key, m: Modifiers, out: &mut Vec<Request>) -> bool {
    let (cmd, alt, shift) = (m.command, m.alt, m.shift);
    let plain = cmd && !alt && !shift;
    match key {
        Key::Slash if plain => doc.toggle_comment(),
        Key::A if alt && shift && !cmd => doc.toggle_block_comment(),
        Key::ArrowUp | Key::ArrowDown if alt && cmd && !shift => {
            add_cursor(doc, key == Key::ArrowDown);
        }
        Key::ArrowUp | Key::ArrowDown if alt && !cmd => {
            let down = key == Key::ArrowDown;
            if shift {
                doc.copy_lines(down);
            } else {
                doc.move_lines(down);
            }
        }
        Key::K if cmd && shift && !alt => doc.delete_lines(),
        Key::Enter if cmd && !alt => doc.insert_line(!shift),
        Key::OpenBracket | Key::CloseBracket if cmd && if MAC { alt } else { shift } => {
            doc.fold(key == Key::OpenBracket);
        }
        Key::OpenBracket if plain => doc.shift_lines(true),
        Key::CloseBracket if plain => doc.shift_lines(false),
        Key::Backslash if cmd && shift => doc.jump_to_bracket(),
        Key::D if plain => doc.add_next_occurrence(),
        Key::L if cmd && shift && !alt => doc.select_all_occurrences(),
        Key::L if plain => doc.expand_lines(),
        Key::F2 if plain => doc.select_all_occurrences(),
        Key::I if alt && shift && !cmd => doc.carets_at_line_ends(),
        Key::Space if cmd && shift && doc.offers_signature() => doc.signature_help(None),
        Key::Space if m.ctrl => doc.suggest(true),
        Key::F1 => out.push(Request::Palette),
        Key::Escape if !doc.more.is_empty() => {
            doc.more.clear();
            ui.ctx().request_repaint();
        }
        _ => return false,
    }
    true
}

/// ⌥⌘↑ and ⌥⌘↓: a cursor on the next line, at the same column.
fn add_cursor(doc: &mut Doc, down: bool) {
    let mut all = doc.all();
    let next: Vec<_> = all
        .iter()
        .filter_map(|s| {
            let line = doc.visible_from(s.head.line, down)?;
            let at = |p: Pos| doc.buf.clamp(Pos::new(line, p.col));
            Some(if s.anchor.line == s.head.line {
                Selection {
                    anchor: at(s.anchor),
                    head: at(s.head),
                }
            } else {
                Selection::caret(at(s.head))
            })
        })
        .collect();
    all.extend(next);
    doc.history.seal();
    doc.select_many(all);
    let edge = doc.sorted();
    let edge = if down { edge.last() } else { edge.first() };
    if let Some(s) = edge {
        doc.reveal = Some(super::Reveal::Show(s.head.line));
    }
}

/// Mouse work at `p`. `lane`: the pointer is on the fold controls.
/// Returns whether the caret moved and must stay in view.
pub fn pointer(ui: &Ui, doc: &mut Doc, resp: &Response, p: Pos, lane: bool) -> bool {
    let (m, primary, middle, secondary) = ui.input(|i| {
        let down = |b| i.pointer.button_pressed(b);
        (
            i.modifiers,
            down(PointerButton::Primary),
            down(PointerButton::Middle),
            down(PointerButton::Secondary),
        )
    });
    if resp.drag_started() || resp.clicked() || resp.is_pointer_button_down_on() {
        resp.request_focus();
    }
    let moving = resp.dragged_by(PointerButton::Primary) || resp.dragged_by(PointerButton::Middle);
    let select = |doc: &mut Doc, sel: Selection| {
        if m.alt && !m.shift {
            let mut all = doc.all();
            all.push(sel);
            doc.select_many(all);
        } else {
            doc.select(sel);
        }
    };
    if primary || middle || secondary {
        doc.suggest = None;
        doc.link_highlight = None;
        doc.desired_x = None;
        doc.history.seal();
        doc.drag = None;
    }
    if secondary {
        let inside = |s: &Selection| s.range().0 <= p && p < s.range().1;
        if !doc.all().iter().any(inside) {
            doc.select(Selection::caret(p));
        }
    } else if resp.triple_clicked() {
        let end = if p.line + 1 < doc.buf.line_count() {
            Pos::new(p.line + 1, 0)
        } else {
            doc.buf.end()
        };
        let anchor = Pos::new(p.line, 0);
        select(doc, Selection { anchor, head: end });
    } else if resp.double_clicked() && !lane {
        let (anchor, head) = doc.buf.word_at(p);
        select(doc, Selection { anchor, head });
    } else if primary && lane && doc.folds.end(p.line).is_some() {
        doc.toggle_fold(p.line);
    } else if primary && m.command && !m.alt && doc.link_at(p).is_some() {
        if let Some(url) = doc.link_at(p) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
    } else if primary
        && m.command
        && !m.alt
        && !m.shift
        && Do::Definition.offered(doc)
        && doc.word_here(p).is_some()
    {
        doc.move_to(p, false);
        doc.reveal = None;
        doc.intel(Do::Definition);
    } else if middle || primary && m.alt && m.shift {
        let from = if middle { p } else { doc.sel.anchor };
        doc.drag = Some(Drag::Columns(from));
        doc.select_columns(from, p);
    } else if primary && m.alt {
        doc.toggle_cursor(p);
        doc.drag = Some(Drag::Added);
    } else if primary {
        doc.move_to(p, m.shift);
        doc.reveal = None;
        doc.drag = Some(Drag::Caret);
    } else if moving {
        match doc.drag {
            Some(Drag::Caret) => doc.sel.head = p,
            Some(Drag::Added) => match doc.more.last_mut() {
                Some(c) => c.sel.head = p,
                None => doc.sel.head = p,
            },
            Some(Drag::Columns(from)) => doc.select_columns(from, p),
            None => return false,
        }
        return doc.drag == Some(Drag::Caret);
    }
    false
}

/// The right-click menu.
pub fn context_menu(ui: &Ui, t: &ThemeTokens, doc: &mut Doc, resp: &Response) -> Option<Request> {
    let was_open = resp.context_menu_opened();
    let escape = was_open && ui.input(|i| i.key_pressed(Key::Escape));
    let editable = !doc.buf.read_only();
    let formats = doc.can_format();
    let (mut request, mut acted) = (None, false);
    crate::ui::menu::context(resp, t, |ui| {
        let mut item = |label: &str, mac: &str, other: &str| {
            let keys = if MAC { mac } else { other };
            let hit = ui.add(Button::new(label).shortcut_text(keys)).clicked();
            acted |= hit;
            hit
        };
        let keys = &doc.keys.symbols;
        if item(tr("chat", "editor_menu_go_to_symbol"), keys, keys) {
            request = Some(Request::Symbols);
        }
        let offered: Vec<bool> = Do::MENU.iter().map(|d| d.offered(doc)).collect();
        for (i, what) in Do::MENU.into_iter().enumerate() {
            let keys = doc.keys.code.get(i).map_or("", String::as_str);
            if offered[i] && item(tr("chat", what.label()), keys, keys) {
                request = Some(Request::Code(what));
            }
        }
        if editable {
            if item("Change All Occurrences", "⌘F2", "Ctrl+F2") {
                doc.select_all_occurrences();
            }
            let keys = &doc.keys.format;
            if formats && item(tr("chat", "editor_menu_edit_format"), keys, keys) {
                request = Some(Request::Format);
            }
            if item("Cut", "⌘X", "Ctrl+X") {
                cut(resp, doc);
            }
        }
        if item(tr("common", "copy"), "⌘C", "Ctrl+C") {
            resp.ctx.copy_text(doc.copy_text());
        }
        if editable
            && item(tr("common", "terminal_paste"), "⌘V", "Ctrl+V")
            && let Some(text) = OsClipboard::default().get_text()
        {
            doc.paste(&text);
        }
        if item("Command Palette", "F1", "F1") {
            request = Some(Request::Palette);
        }
        if acted {
            ui.close();
        }
    });
    if request.is_none() && (acted || escape) {
        resp.request_focus();
        ui.ctx().request_repaint();
    }
    request
}

pub fn cut(resp: &Response, doc: &mut Doc) {
    cut_to(&resp.ctx, doc);
}

pub fn cut_to(ctx: &egui::Context, doc: &mut Doc) {
    ctx.copy_text(doc.copy_text());
    if doc.all().iter().all(Selection::is_empty) {
        doc.cut_empty();
    } else {
        doc.insert("", false);
    }
}

/// Tell the system where composed text goes, and assistive tools what this is.
pub fn announce(ui: &Ui, doc: &Doc, resp: &Response, caret: Option<Rect>) {
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(
            egui::Role::MultilineTextInput,
            !doc.buf.read_only(),
            &doc.path,
        );
        let line = doc.buf.line(doc.sel.head.line);
        let end = line.floor_char_boundary(1024.min(line.len()));
        info.current_text_value = Some(line[..end].to_owned());
        info
    });
    if let Some(cursor_rect) = caret.filter(|_| resp.has_focus() && !doc.buf.read_only()) {
        ui.output_mut(|o| {
            o.ime = Some(IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: resp.rect,
                cursor_rect,
                should_interrupt_composition: false,
            });
        });
    }
}

impl Doc {
    /// ⌘L: select whole lines, one more each time.
    fn expand_lines(&mut self) {
        let sels = self.all().into_iter().map(|s| {
            let (a, b) = s.range();
            let head = if b.line + 1 < self.buf.line_count() {
                Pos::new(b.line + 1, 0)
            } else {
                Pos::new(b.line, self.buf.line_chars(b.line))
            };
            Selection {
                anchor: Pos::new(a.line, 0),
                head,
            }
        });
        let sels = sels.collect();
        self.select_many(sels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::view::{code_area, scroll_metrics};
    use crate::editor::{EditorPrefs, find::FindState};
    use crate::ui::testing::Stage;
    use egui::{Event, vec2};

    struct Pane {
        stage: Stage,
        doc: Doc,
        t: std::sync::Arc<crate::theme::ThemeTokens>,
        out: Vec<Request>,
    }

    impl Pane {
        fn new(path: &str, text: &str) -> Self {
            let mut doc = Doc::new("w", path);
            doc.load(text);
            let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
            let mut p = Self {
                stage: Stage::new(700., 400.),
                doc,
                t,
                out: Vec::new(),
            };
            p.frame(vec![], Modifiers::NONE);
            let id = egui::Id::unique(("editor", &p.doc.workspace_id, &p.doc.path));
            p.stage.ctx.memory_mut(|m| m.request_focus(id));
            p.frame(vec![], Modifiers::NONE);
            p
        }

        fn with(&mut self, f: impl FnOnce(&mut Stage, &mut dyn FnMut(&mut Ui))) {
            let (doc, t, out) = (&mut self.doc, &self.t, &mut self.out);
            let mut draw = |ui: &mut Ui| {
                let rect = ui.available_rect_before_wrap();
                out.extend(code_area(ui, t, doc, &EditorPrefs::default(), rect).0);
            };
            f(&mut self.stage, &mut draw);
        }

        fn frame(&mut self, events: Vec<Event>, m: Modifiers) {
            self.with(|s, f| s.frame(events, m, f));
        }

        fn key(&mut self, key: Key, m: Modifiers) {
            self.with(|s, f| s.key(key, m, f));
        }

        fn text(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())], Modifiers::NONE);
        }

        fn at(&self, text: &str, col: f32) -> egui::Pos2 {
            let r = self.stage.at(text);
            r.left_center() + vec2(r.width() * col / text.chars().count() as f32, 0.)
        }
    }

    const CMD: Modifiers = if MAC {
        Modifiers::MAC_CMD.plus(Modifiers::COMMAND)
    } else {
        Modifiers::CTRL.plus(Modifiers::COMMAND)
    };

    #[test]
    fn cursors_from_the_mouse_and_keys_edit_together_in_both_layouts() {
        // The second file is past the size that is drawn in pages.
        for filler in [0, 20_000] {
            let text = format!("alpha\nbravo\ncargo\n{}", "x\n".repeat(filler));
            let mut p = Pane::new("a.txt", &text);
            assert_eq!(p.doc.pages.is_some(), filler > 0);
            let (a, b) = (p.at("alpha", 1.), p.at("bravo", 3.));
            p.with(|s, f| s.click(a, f));
            p.with(|s, f| s.press(b, PointerButton::Primary, Modifiers::ALT, f));
            assert_eq!(p.doc.all().len(), 2);
            p.text("-");
            p.frame(
                vec![Event::Ime(egui::ImeEvent::Commit("é".into()))],
                Modifiers::NONE,
            );
            assert!(p.doc.text().starts_with("a-élpha\nbra-évo\ncargo\n"));
            p.key(Key::Z, CMD);
            p.key(Key::Z, CMD);
            assert_eq!(p.doc.text(), text);
            assert_eq!(p.doc.all().len(), 2);
            p.key(Key::Escape, Modifiers::NONE);
            assert_eq!(p.doc.all().len(), 1);
            p.key(Key::ArrowDown, CMD | Modifiers::ALT);
            p.key(Key::ArrowRight, Modifiers::SHIFT);
            assert_eq!(p.doc.copy_text(), "l\nr");
            // ⇧⌥-drag from the caret.
            p.stage.wait();
            let (a, c) = (p.at("alpha", 1.), p.at("cargo", 3.));
            p.with(|s, f| s.click(a, f));
            p.stage.wait();
            p.with(|s, f| s.drag(a, c, Modifiers::ALT | Modifiers::SHIFT, f));
            assert_eq!(p.doc.copy_text(), "lp\nra\nar");
        }
    }

    #[test]
    fn chords_do_not_type_their_character_and_fold_controls_fold() {
        let mut p = Pane::new("a.rs", "fn a() {\n    b;\n}\nfn c() {}");
        let alt = Modifiers::ALT | Modifiers::SHIFT;
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: alt,
        };
        p.frame(vec![key(Key::A), Event::Text("Å".into())], alt);
        assert_eq!(p.doc.text().lines().next(), Some("/*  */fn a() {"));
        p.key(Key::Z, CMD);
        p.key(Key::Slash, CMD);
        assert!(p.doc.text().starts_with("// fn a()"));
        p.key(Key::Z, CMD);
        assert!(p.stage.has("    b;"));
        let arrow = egui::pos2(56., p.at("}", 0.).y - 40.);
        p.with(|s, f| s.click(arrow, f));
        assert!(!p.stage.has("    b;") && p.stage.has("⋯"));
        p.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(p.doc.sel.head.line, 2);
        p.key(Key::ArrowUp, Modifiers::NONE);
        p.key(Key::F1, Modifiers::NONE);
        assert_eq!(p.out, [Request::Palette]);
        p.key(
            Key::CloseBracket,
            if MAC {
                CMD | Modifiers::ALT
            } else {
                CMD | Modifiers::SHIFT
            },
        );
        assert!(p.stage.has("    b;"));
    }

    #[test]
    fn the_menu_keeps_the_selection_and_copies_it() {
        let mut p = Pane::new("a.rs", "one two one");
        let two = p.at("one two one", 5.);
        p.with(|s, f| s.click(two, f));
        p.with(|s, f| s.click(two, f));
        assert_eq!(p.doc.selected_text(), "two");
        p.with(|s, f| s.press(two, PointerButton::Secondary, Modifiers::NONE, f));
        p.frame(vec![], Modifiers::NONE);
        let copy = p.stage.at("Copy").center();
        p.with(|s, f| s.click(copy, f));
        assert_eq!(p.stage.copied.as_deref(), Some("two"));
        // Elsewhere, the caret goes to the pointer first.
        p.stage.wait();
        let one = p.at("one two one", 1.);
        p.with(|s, f| s.press(one, PointerButton::Secondary, Modifiers::NONE, f));
        assert_eq!(p.doc.sel, Selection::caret(Pos::new(0, 1)));
        p.frame(vec![], Modifiers::NONE);
        let all = p.stage.at("Change All Occurrences").center();
        p.with(|s, f| s.click(all, f));
        p.text("x");
        assert_eq!(p.doc.text(), "x two x");
    }

    #[test]
    fn suggestions_take_the_arrow_keys_and_enter() {
        let mut p = Pane::new("a.rs", "\nvalue valid");
        p.text("v");
        p.frame(vec![], Modifiers::NONE);
        assert!(p.stage.has("valid"));
        p.key(Key::ArrowDown, Modifiers::NONE);
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(p.doc.text(), "value\nvalue valid");
        p.frame(vec![], Modifiers::NONE);
        assert!(!p.stage.has("valid"));
    }

    #[test]
    fn find_jumps_into_a_folded_block_and_a_large_file_keeps_its_place() {
        let mut p = Pane::new("a.py", &"def a():\n    needle\n".repeat(9000));
        assert!(p.doc.pages.is_some());
        p.doc.toggle_fold(8000);
        p.frame(vec![], Modifiers::NONE);
        let (height, ..) = scroll_metrics(&p.doc);
        assert_eq!(height, 18_000. * EditorPrefs::default().line_height());
        let mut find = FindState::default();
        find.query = "needle".into();
        p.doc.find = Some(find);
        p.doc.sel = Selection::caret(Pos::new(7998, 0));
        p.doc.find_step(true);
        p.frame(vec![], Modifiers::NONE);
        assert_eq!(p.doc.sel.head.line, 8001);
        assert!(!p.doc.hidden(8001));
    }
}
