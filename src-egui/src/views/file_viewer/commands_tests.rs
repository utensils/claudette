//! Editor commands through the viewer: shortcuts, rebinding, the palette.
use super::*;
use crate::editor::buffer::Pos;
use crate::ui::testing::Stage;
use crate::views::palette;

pub(crate) struct Bench {
    pub s: AppState,
    pub stage: Stage,
    path: &'static str,
    themes: crate::theme::ThemeRegistry,
}

const MAC: bool = cfg!(target_os = "macos");

impl Bench {
    pub fn new(path: &'static str, text: &str) -> Self {
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            workspaces: vec![crate::state::tests_support::workspace("w")],
            ..Default::default()
        };
        s.panes
            .insert("w".into(), crate::state::Pane::File { path: path.into() });
        s.os.refresh_keymap(&s.settings);
        let mut doc = editor::Doc::new("w", path);
        doc.load(text);
        s.docs.insert(editor::key("w", path), doc);
        let mut bench = Self {
            s,
            stage: Stage::new(900., 600.),
            path,
            themes: crate::theme::ThemeRegistry::load(),
        };
        bench.idle();
        let id = egui::Id::unique(("editor", "w", path));
        bench.stage.ctx.memory_mut(|m| m.request_focus(id));
        bench.idle();
        bench
    }

    pub fn frame(&mut self, events: Vec<egui::Event>, mods: Modifiers) {
        let t = self.themes.get(crate::theme::DEFAULT_DARK);
        let appearance = crate::theme::Appearance::default();
        let cx = Cx {
            t: &t,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &self.themes,
            appearance: &appearance,
            db_path: std::path::Path::new(""),
            version: "",
        };
        let (s, path) = (&mut self.s, self.path);
        self.stage
            .frame(events, mods, |ui| show(ui, s, &cx, "w", path));
    }

    pub fn idle(&mut self) {
        for _ in 0..3 {
            self.frame(vec![], Modifiers::NONE);
        }
    }

    /// A key and, as macOS sends it with ⌥, the character it makes.
    pub fn key(&mut self, key: Key, mods: Modifiers) {
        let press = |pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: mods,
        };
        let mut events = vec![press(true)];
        if mods.alt {
            events.push(egui::Event::Text("Ï".into()));
        }
        events.push(press(false));
        self.frame(events, mods);
        self.idle();
    }

    /// The default shortcut of an action, or the one it was given.
    pub fn press(&mut self, action: &str) {
        let binding = self.s.os.keymap.effective_of(action).expect("bound");
        let chord = crate::keymap::parse(binding).expect("a chord");
        let mut mods = chord.modifiers();
        if mods.command {
            mods |= if MAC {
                Modifiers::MAC_CMD
            } else {
                Modifiers::CTRL
            };
        }
        self.key(chord.key, mods);
    }

    pub fn doc(&mut self) -> &mut editor::Doc {
        self.s.docs.get_mut(&editor::key("w", self.path)).unwrap()
    }

    pub fn palette(&mut self, query: &str) -> Vec<palette::Command> {
        let cx = palette::Inputs {
            themes: &self.themes,
            ui_font_size: 13.,
            current_theme: "",
            dark_slot: true,
        };
        palette::filtered(&self.s, &cx, palette::Mode::Main, query)
    }

    fn bind(&mut self, action: &str, binding: &str) {
        let key = format!("keybinding:{action}");
        self.s.settings.insert(key, binding.into());
        self.s.os.refresh_keymap(&self.s.settings);
    }
}

#[test]
fn format_runs_from_its_shortcut_a_new_binding_and_the_palette() {
    let mut b = Bench::new("a.json", "{\"a\":1}");
    b.press(FORMAT);
    assert_eq!(b.doc().text(), "{\n    \"a\": 1\n}");
    assert!(b.doc().is_dirty());
    b.doc().undo();
    assert!(!b.doc().is_dirty());
    b.bind(FORMAT, "mod+shift+y");
    let cmd = if MAC {
        Modifiers::MAC_CMD
    } else {
        Modifiers::CTRL
    };
    let cmd = cmd | Modifiers::COMMAND | Modifiers::SHIFT;
    b.key(Key::F, Modifiers::ALT | Modifiers::SHIFT);
    assert!(!b.doc().text().contains('\n'), "the old shortcut is gone");
    b.doc().undo();
    b.key(Key::Y, cmd);
    assert_eq!(b.doc().buf.line_count(), 3);
    b.doc().undo();
    let found = b.palette("format doc").swap_remove(0);
    assert_eq!(found.name, "Format Document");
    assert_eq!(found.shortcut.as_deref(), Some("mod+shift+y"));
    palette::run(&mut b.s, found.effect);
    b.idle();
    assert_eq!(b.doc().buf.line_count(), 3);
    assert!(b.s.toasts.is_empty());
}

#[test]
fn format_says_why_it_did_nothing() {
    let mut b = Bench::new("a.json", "{\n[}");
    b.press(FORMAT);
    assert_eq!(b.doc().text(), "{\n[}");
    let mut said = String::new();
    b.s.toasts.each_message(|m| said.clone_from(m));
    assert!(said.contains("line 2"), "{said}");
    let mut b = Bench::new("a.rs", "fn  a() {}");
    assert!(
        b.palette("format doc")
            .iter()
            .all(|c| c.id != "format-document")
    );
    b.press(FORMAT);
    assert!(!b.s.toasts.is_empty());
    assert!(!b.doc().is_dirty());
}

const CODE: &str = "fn first() {}\n\nfn second() {}\n\nfn third() {}\n";

#[test]
fn go_to_symbol_previews_jumps_and_goes_back() {
    let long = CODE.replace("\n\n", &"\n".repeat(120));
    let mut b = Bench::new("a.rs", &long);
    b.doc().move_to(Pos::new(3, 0), false);
    b.idle();
    let scroll = |b: &mut Bench| editor::view::scroll_metrics(b.doc()).1;
    let before = scroll(&mut b);
    b.press(SYMBOLS);
    assert!(b.doc().outline.is_some() && b.stage.has("second"));
    assert_eq!(b.doc().sel.head, Pos::new(3, 0), "opening moves nothing");
    // From `first`, where the cursor is.
    b.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(b.doc().sel.head, Pos::new(120, 3));
    assert!(scroll(&mut b) > before);
    assert!(b.doc().link_highlight.is_some());
    b.key(Key::Escape, Modifiers::NONE);
    assert!(b.doc().outline.is_none());
    assert_eq!(b.doc().sel.head, Pos::new(3, 0));
    assert_eq!(scroll(&mut b), before);
    assert!(b.doc().link_highlight.is_none());

    // The palette opens it too; typing filters, and Enter jumps.
    let found = b.palette("symbol").swap_remove(0);
    assert_eq!(found.id, "go-to-symbol");
    palette::run(&mut b.s, found.effect);
    b.idle();
    b.frame(vec![egui::Event::Text("thi".into())], Modifiers::NONE);
    b.idle();
    assert!(!b.stage.has("second"));
    b.key(Key::Enter, Modifiers::NONE);
    assert!(b.doc().outline.is_none());
    assert_eq!(b.doc().sel.head, Pos::new(240, 3));
    assert_eq!(b.doc().text(), long, "nothing was typed into the file");
    let id = egui::Id::unique(("editor", "w", "a.rs"));
    assert!(b.stage.ctx.memory(|m| m.has_focus(id)));
}

#[test]
fn go_to_symbol_follows_its_binding_and_gives_way() {
    let mut b = Bench::new("a.rs", CODE);
    b.bind(SYMBOLS, "mod+shift+y");
    b.press(SYMBOLS);
    assert!(b.doc().outline.is_some());
    // Nothing matches: Enter has nowhere to go.
    b.frame(vec![egui::Event::Text("zzz".into())], Modifiers::NONE);
    b.idle();
    b.key(Key::Enter, Modifiers::NONE);
    assert!(b.doc().outline.is_some());
    // The command palette takes over, and an outside change ends it.
    b.s.palette = Some(Default::default());
    b.idle();
    assert!(b.doc().outline.is_none());
    b.s.palette = None;
    b.press(SYMBOLS);
    b.doc().reload_external("fn other() {}\n");
    b.idle();
    assert!(b.doc().outline.is_none());
    assert_eq!(b.doc().text(), "fn other() {}\n");
}
