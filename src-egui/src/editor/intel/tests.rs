//! The editor with a server that answers what each test wants.
use super::*;
use crate::views::file_viewer::commands_tests::Bench;
use claudette::lsp::{
    Action as Fix, Change as FileChange, Diagnostic, Hover as HoverText, Item, Items, Location,
    NotWritten, OpenEdit, Severity, Signature, Span, TextEdit, Trouble, Why, WorkspaceEdit, Write,
    Written,
};
use egui::{Event, Key, Modifiers};

fn all_features() -> Features {
    Features {
        completion: true,
        completion_triggers: vec!['.', ':'],
        completion_resolve: true,
        signature: true,
        signature_triggers: vec!['(', ','],
        hover: true,
        definition: true,
        references: true,
        rename: true,
        prepare_rename: true,
        actions: true,
        format: true,
        ..Features::default()
    }
}

fn status(state: State) -> Status {
    Status {
        workspace: "w".into(),
        server: "rust",
        root: "/p".into(),
        program: Some("/bin/rust-analyzer".into()),
        features: Arc::new(if state == State::Ready {
            all_features()
        } else {
            Features::default()
        }),
        state,
        busy: None,
        note: None,
    }
}

impl Bench {
    fn served(text: &str) -> Self {
        let mut b = Self::new("a.rs", text);
        b.tell(Update::Attached {
            workspace: "w".into(),
            path: "a.rs".into(),
            root: "/p".into(),
        });
        b.tell(Update::Status(Box::new(status(State::Ready))));
        b
    }

    fn tell(&mut self, update: Update) {
        on_update(&mut self.s, update);
        self.idle();
    }

    /// The questions since the last call.
    fn asked(&mut self) -> Vec<(u64, Ask)> {
        std::mem::take(&mut self.doc().intel.asks)
    }

    fn answer(&mut self, id: u64, answer: Answer) {
        self.tell(Update::Answer {
            workspace: "w".into(),
            path: "a.rs".into(),
            id,
            answer,
        });
    }

    fn type_(&mut self, text: &str) {
        for c in text.chars() {
            self.frame(vec![Event::Text(c.into())], Modifiers::NONE);
        }
        self.idle();
    }

    fn plain(&mut self, key: Key) {
        self.key(key, Modifiers::NONE);
    }

    /// Type, and give the list the server is asked for.
    fn complete(&mut self, text: &str, items: Vec<Item>) {
        self.type_(text);
        let asks = self.asked();
        let ask = asks.iter().rfind(|a| matches!(a.1, Ask::Complete { .. }));
        let id = ask.expect("asked for a completion").0;
        self.answer(id, Answer::Items(Arc::new(Items::new(items)), false));
    }

    fn said(&mut self) -> String {
        let mut said = String::new();
        self.s.toasts.each_message(|m| said.clone_from(m));
        said
    }

    /// The files that are to be written, and their new texts. `end` makes an
    /// answer of what was done.
    fn write(
        &mut self,
        end: impl FnOnce(Vec<Written>) -> Result<Vec<Written>, NotWritten>,
    ) -> Vec<(String, String)> {
        let all = std::mem::take(&mut self.s.language.writes);
        let [(_, id, Write::All { changes, .. })] = &all[..] else {
            panic!("{all:?}");
        };
        let done = |c: &FileChange| Written::new(c.path.clone(), "?".into(), c.now().into());
        self.tell(Update::Written {
            workspace: "w".into(),
            id: *id,
            result: end(changes.iter().map(done).collect()),
        });
        let one = |c: &FileChange| (c.path.clone(), c.now().to_owned());
        changes.iter().map(one).collect()
    }

    fn labels(&mut self) -> Vec<String> {
        let list = self.doc().suggest.as_ref();
        list.map_or(Vec::new(), |l| l.labels().map(str::to_owned).collect())
    }
}

fn item(label: &str, sort: &str) -> Item {
    Item {
        label: label.into(),
        filter: label.into(),
        sort: sort.into(),
        insert: label.into(),
        kind: 3,
        ..Item::default()
    }
}

fn pos(line: usize, col: usize) -> lsp::Pos {
    lsp::Pos { line, col }
}

fn span(line: usize, a: usize, b: usize) -> Span {
    (pos(line, a), pos(line, b))
}

fn edit(at: Span, text: &str) -> TextEdit {
    TextEdit {
        span: at,
        text: text.into(),
    }
}

#[test]
fn the_list_narrows_locally_and_imports_come_with_the_item_or_after_it() {
    let mut b = Bench::served("use a;\n\n");
    b.doc().move_to(Pos::new(2, 0), false);
    let list = || vec![item("Zed", "2"), item("HashMap", "1"), item("HashSet", "0")];
    b.complete("H", list());
    assert_eq!(b.labels(), ["HashSet", "HashMap"]);
    assert!(b.stage.has("HashSet"));
    // The documentation of the picked one is asked for once.
    let asked = b.asked();
    let [(detail, Ask::Item { index: 2, .. })] = asked[..] else {
        panic!("{asked:?}");
    };
    b.type_("m");
    assert_eq!(b.labels(), ["HashMap"]);
    let asked = b.asked();
    let [(id, Ask::Item { index: 1, .. })] = asked[..] else {
        panic!("typing on asks nothing new: {asked:?}");
    };
    // A late answer for the other item changes nothing.
    b.answer(
        detail,
        Answer::Item {
            index: 2,
            doc: "wrong".into(),
            extra: vec![],
        },
    );
    assert!(!b.stage.has("wrong"));
    let import = edit(span(0, 0, 0), "use map;\n");
    let extra = Answer::Item {
        index: 1,
        doc: "A map".into(),
        extra: vec![import.clone()],
    };
    b.answer(id, extra.clone());
    assert!(b.stage.has("A map"));
    b.plain(Key::Enter);
    assert_eq!(b.doc().text(), "use map;\nuse a;\n\nHashMap");
    assert_eq!(b.doc().sel.head, Pos::new(3, 7));
    b.doc().undo();
    assert_eq!(b.doc().text(), "use a;\n\nHm", "one step back");

    // Accepted before the server said what to import.
    b.doc().undo();
    b.doc().undo();
    b.asked();
    b.doc().move_to(Pos::new(2, 0), false);
    b.complete("Ha", vec![item("HashMap", "1")]);
    b.plain(Key::Tab);
    assert_eq!(b.doc().text(), "use a;\n\nHashMap");
    let id = b.asked().last().expect("asked again").0;
    b.type_("!");
    let extra = Answer::Item {
        index: 0,
        doc: String::new(),
        extra: vec![import],
    };
    b.answer(id, extra);
    assert_eq!(b.doc().text(), "use map;\nuse a;\n\nHashMap!");
    assert_eq!(b.doc().sel.head, Pos::new(3, 8), "the caret stays");
}

#[test]
fn keys_are_the_editors_own_while_no_list_is_open() {
    let mut b = Bench::served("ab");
    b.doc().move_to(Pos::new(0, 2), false);
    b.complete("c", vec![item("abc", "0")]);
    assert_eq!(b.labels(), ["abc"]);
    // What is typed is the item already: Enter is a line break.
    b.plain(Key::Enter);
    assert_eq!(b.doc().text(), "abc\n");
    b.complete("x", vec![item("xyz", "0")]);
    b.plain(Key::Escape);
    assert_eq!(b.labels(), Vec::<String>::new());
    b.plain(Key::Enter);
    assert_eq!(b.doc().text(), "abc\nx\n");
    b.plain(Key::Tab);
    assert_eq!(b.doc().text(), "abc\nx\n    ");
    // An answer that comes after the caret went away opens nothing.
    b.type_("y");
    let id = b.asked().last().unwrap().0;
    b.plain(Key::ArrowUp);
    b.answer(
        id,
        Answer::Items(Arc::new(Items::new(vec![item("yes", "0")])), false),
    );
    assert_eq!(b.labels(), Vec::<String>::new());
}

#[test]
fn without_a_server_or_an_answer_the_words_of_the_file_are_suggested() {
    let mut b = Bench::new("a.rs", "\nvalue valid");
    b.type_("v");
    assert_eq!(b.labels(), ["valid", "value"]);
    assert!(b.asked().is_empty());
    let mut b = Bench::served("\nvalue valid");
    b.type_("v");
    let id = b.asked()[0].0;
    b.answer(id, Answer::Failed(String::new()));
    assert_eq!(b.labels(), ["valid", "value"]);
    // Several cursors, a selection and composed text ask for nothing.
    b.plain(Key::Escape);
    b.asked();
    b.doc().toggle_cursor(Pos::new(1, 3));
    b.type_("a");
    let ime = Event::Ime(egui::ImeEvent::Commit("é".into()));
    b.frame(vec![ime], Modifiers::NONE);
    assert_eq!(b.asked(), []);
    assert_eq!(b.doc().text(), "vaé\nvalaéue valid");
}

#[test]
fn an_incomplete_list_is_asked_for_again_and_stays_open_meanwhile() {
    let mut b = Bench::served("");
    b.type_("s");
    let id = b.asked()[0].0;
    let items = vec![item("set", "0"), item("sort", "1")];
    b.answer(id, Answer::Items(Arc::new(Items::new(items)), true));
    b.asked();
    b.type_("o");
    assert_eq!(b.labels(), ["sort"]);
    let asked = b.asked();
    let again = asked.iter().find_map(|a| match a.1 {
        Ask::Complete { again, at, .. } => Some((a.0, again, at)),
        _ => None,
    });
    let (id, again, at) = again.expect("asked again");
    assert!(again && at == pos(0, 2));
    b.answer(
        id,
        Answer::Items(Arc::new(Items::new(vec![item("source", "0")])), false),
    );
    assert_eq!(b.labels(), ["source"]);
}

#[test]
fn a_snippet_is_filled_in_with_tab_and_ends_when_the_caret_leaves() {
    let mut b = Bench::served("    \nx");
    b.doc().move_to(Pos::new(0, 4), false);
    let snippet = Item {
        snippet: true,
        insert: "for ${1:i} in ${2:all} {\n\t$0\n}".into(),
        ..item("for", "0")
    };
    b.complete("f", vec![snippet.clone()]);
    b.plain(Key::Enter);
    let text = "    for i in all {\n        \n    }\nx";
    assert_eq!(b.doc().text(), text);
    assert_eq!(b.doc().selected_text(), "i");
    b.type_("item");
    b.plain(Key::Tab);
    assert_eq!(b.doc().selected_text(), "all");
    b.key(Key::Tab, Modifiers::SHIFT);
    assert_eq!(b.doc().selected_text(), "item");
    b.plain(Key::Tab);
    b.plain(Key::Tab);
    assert_eq!(b.doc().sel.head, Pos::new(1, 8));
    b.plain(Key::Tab);
    assert!(
        b.doc().text().contains("\n            \n"),
        "Tab indents again"
    );

    // A server may have indented the lines itself.
    let mut b = Bench::served("  ");
    b.doc().move_to(Pos::new(0, 2), false);
    let as_is = Item {
        as_is: true,
        insert: "if\n  end".into(),
        ..item("if", "0")
    };
    b.complete("i", vec![as_is]);
    b.plain(Key::Enter);
    assert_eq!(b.doc().text(), "  if\n  end");

    // A quote takes the place of what is to be filled in.
    let mut b = Bench::served("");
    b.complete("f", vec![snippet.clone()]);
    b.plain(Key::Enter);
    b.type_("\"a\"");
    b.plain(Key::Tab);
    assert_eq!(b.doc().buf.line(0), "for \"a\" in all {");
    assert_eq!(b.doc().selected_text(), "all");

    let mut b = Bench::served("\nx");
    b.complete("f", vec![snippet]);
    b.plain(Key::Enter);
    b.doc().move_to(Pos::new(3, 0), false);
    b.plain(Key::Tab);
    assert_eq!(b.doc().text().lines().last(), Some("    x"));
}

#[test]
fn a_range_past_the_caret_and_a_member_of_a_value_are_replaced_right() {
    let mut b = Bench::served("a.lenient()");
    b.doc().move_to(Pos::new(0, 1), false);
    b.doc().delete(true, false, false);
    b.complete(
        ".",
        vec![Item {
            span: Some(span(0, 2, 9)),
            ..item("length", "0")
        }],
    );
    b.type_("le");
    b.plain(Key::Enter);
    assert_eq!(b.doc().text(), "a.length()");
}

#[test]
fn problems_are_marked_counted_and_visited_and_move_with_the_text() {
    let mut b = Bench::served("let a = 1;\nlet b = c;\n");
    let version = b.doc().version;
    let problem = |at, severity, message: &str| Diagnostic {
        span: at,
        severity,
        message: message.into(),
        source: "rustc E0425".into(),
        unused: false,
    };
    let list = vec![
        problem(span(1, 8, 9), Severity::Error, "cannot find c"),
        problem(span(0, 4, 5), Severity::Warning, "unused a"),
    ];
    let update = |version, list| Update::Diagnostics {
        workspace: "w".into(),
        path: "a.rs".into(),
        version,
        list,
    };
    b.tell(update(version, list));
    assert_eq!(b.doc().problems.count(), (1, 1));
    b.press("file-viewer.next-problem");
    assert_eq!(b.doc().sel.head, Pos::new(0, 4));
    assert!(b.stage.has("unused a"));
    b.press("file-viewer.next-problem");
    assert_eq!(b.doc().sel.head, Pos::new(1, 8));
    assert!(b.stage.has("cannot find c") && !b.stage.has("unused a"));
    b.plain(Key::Escape);
    assert!(!b.stage.has("cannot find c"));
    b.press("file-viewer.previous-problem");
    assert_eq!(b.doc().sel.head, Pos::new(0, 4));
    // What the server found in an older text does not replace this.
    b.doc().move_to(Pos::new(0, 0), false);
    b.doc().insert("\n", false);
    b.tell(update(version, vec![]));
    assert_eq!(b.doc().problems.count(), (1, 1));
    assert_eq!(b.doc().problems.list[0].from, Pos::new(1, 4));
    // They go with their server, except when it only rests.
    b.tell(Update::Status(Box::new(status(State::Idle))));
    assert_eq!(b.doc().problems.count(), (1, 1));
    b.tell(Update::Status(Box::new(status(State::Ready))));
    b.tell(update(b.s.docs[&key("w", "a.rs")].version, vec![]));
    assert_eq!(b.doc().problems.count(), (0, 0));
}

#[test]
fn hovering_waits_shows_and_goes_away() {
    let mut b = Bench::served("let name = 1;");
    let r = b.stage.at("let name = 1;");
    let x = r.left() + r.width() * 5.5 / 13.;
    let at = egui::pos2(x, r.center().y);
    b.frame(vec![Event::PointerMoved(at)], Modifiers::NONE);
    assert_eq!(b.asked(), []);
    for _ in 0..12 {
        b.frame(vec![], Modifiers::NONE);
    }
    let asked = b.asked();
    let [(id, Ask::Hover(p))] = asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(p, pos(0, 5));
    let text = HoverText {
        text: "the *name*".into(),
        span: Some(span(0, 4, 8)),
    };
    b.answer(id, Answer::Hover(Some(text)));
    assert!(b.stage.has("the name"));
    b.frame(
        vec![Event::PointerMoved(at + egui::vec2(300., 200.))],
        Modifiers::NONE,
    );
    for _ in 0..12 {
        b.frame(vec![], Modifiers::NONE);
    }
    assert!(!b.stage.has("the name"));
    assert_eq!(b.asked(), [], "nothing is out there");
}

#[test]
fn the_signature_follows_the_arguments_and_escape_closes_it() {
    let mut b = Bench::served("");
    b.type_("f(");
    let asked = b.asked();
    let ask = asked.iter().find_map(|a| match a.1 {
        Ask::Signature { at, trigger, open } => Some((a.0, at, trigger, open)),
        _ => None,
    });
    let (id, at, trigger, open) = ask.expect("asked");
    assert_eq!((at, trigger, open), (pos(0, 2), Some('('), false));
    let help = Signature {
        label: "f(a: u8, b: u8)".into(),
        active: Some((2, 7)),
        doc: "Does f.".into(),
        param: String::new(),
        index: 0,
        count: 2,
    };
    b.answer(id, Answer::Signature(Some(help.clone())));
    assert!(b.stage.has("1/2  f(a: u8, b: u8)") && b.stage.has("Does f."));
    b.type_("1");
    let last = |b: &mut Bench| b.asked().last().cloned().expect("asked");
    assert!(matches!(last(&mut b).1, Ask::Signature { open: true, .. }));
    b.plain(Key::ArrowLeft);
    let (id, _) = last(&mut b);
    b.answer(id, Answer::Signature(None));
    assert!(!b.stage.has("Does f."));
    let mods = Modifiers::COMMAND | Modifiers::SHIFT;
    b.key(Key::Space, mods);
    let (id, _) = last(&mut b);
    b.answer(id, Answer::Signature(Some(help)));
    assert!(b.stage.has("Does f.") && b.doc().wants_escape());
    b.plain(Key::Escape);
    assert!(!b.stage.has("Does f."));
}

fn place(path: &str, line: usize) -> Location {
    Location {
        path: path.into(),
        span: span(line, 0, 1),
        line: format!("line {line} of {path}"),
    }
}

#[test]
fn definitions_open_other_files_and_go_back_returns() {
    let mut b = Bench::served("one\ntwo\nthree");
    b.doc().move_to(Pos::new(1, 1), false);
    b.press("file-viewer.go-to-definition");
    let id = b.asked()[0].0;
    b.answer(id, Answer::Definition(vec![place("a.rs", 2)]));
    assert_eq!(b.doc().sel.head, Pos::new(2, 0));
    b.press("file-viewer.go-to-definition");
    let id = b.asked()[0].0;
    b.s.actions.clear();
    b.answer(id, Answer::Definition(vec![place("src/b.rs", 7)]));
    let [
        crate::state::Action::OpenFileAt {
            path,
            jump: super::super::Jump::At(at),
            ..
        },
    ] = &b.s.actions[..]
    else {
        panic!("{:?}", b.s.actions.len());
    };
    assert_eq!((path.as_str(), *at), ("src/b.rs", Pos::new(7, 0)));
    // Two steps back.
    b.press("file-viewer.go-back");
    assert_eq!(b.doc().sel.head, Pos::new(2, 0));
    b.press("file-viewer.go-back");
    assert_eq!(b.doc().sel.head, Pos::new(1, 1));
    assert!(!can_go_back(&b.s, "w"));

    b.press("file-viewer.find-references");
    let id = b.asked()[0].0;
    b.answer(id, Answer::References(vec![]));
    assert!(b.said().contains("No references"));
    b.press("file-viewer.find-references");
    let id = b.asked()[0].0;
    let both = vec![place("a.rs", 0), place("src/b.rs", 7)];
    b.answer(id, Answer::References(both));
    assert!(b.stage.has("line 7 of src/b.rs") && b.stage.has("a.rs:1"));
    b.plain(Key::Enter);
    assert_eq!(b.doc().sel.head, Pos::new(0, 0));
    assert_eq!(b.doc().text(), "one\ntwo\nthree");
    // An answer for a text that changed since is not followed.
    b.press("file-viewer.go-to-definition");
    let id = b.asked()[0].0;
    b.doc().insert("x", false);
    let head = b.doc().sel.head;
    b.answer(id, Answer::Definition(vec![place("a.rs", 2)]));
    assert_eq!(b.doc().sel.head, head);
}

#[test]
fn a_library_opens_read_only_and_only_after_going_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    std::fs::write(&path, "pub fn far() {}").unwrap();
    let path = path.to_string_lossy().into_owned();
    let load = || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let ctx = egui::Context::default();
        rt.block_on(crate::backend::viewer::load(&ctx, dir.path(), &path, None))
    };
    assert!(load().is_err());
    let mut b = Bench::served("far()");
    b.press("file-viewer.go-to-definition");
    let id = b.asked()[0].0;
    b.answer(id, Answer::Definition(vec![place(&path, 0)]));
    let Ok(crate::backend::viewer::Content::Large(text)) = load() else {
        panic!("can be read now");
    };
    assert!(text.library && text.agent.is_none());
    let k = key("w", &path);
    assert_eq!(b.s.docs[&k].origin.as_deref(), Some("a.rs"));
    super::super::open(&mut b.s, "w", &path, "/x".into());
    let request = b.s.next_request;
    let content = Ok(crate::backend::viewer::Content::Large(text));
    super::super::on_content(&mut b.s, "w", &path, request, content);
    let d = b.s.docs.get_mut(&k).unwrap();
    assert_eq!(d.origin.as_deref(), Some("a.rs"));
    d.insert("no", false);
    assert_eq!(d.text(), "pub fn far() {}");
}

#[test]
fn rename_asks_for_a_name_and_changes_every_file_or_none() {
    let mut b = Bench::served("let old = old;");
    let other = |b: &mut Bench, text: &str| {
        let mut d = Doc::new("w", "b.rs");
        d.load(text);
        b.s.docs.insert(key("w", "b.rs"), d);
    };
    other(&mut b, "old");
    b.doc().move_to(Pos::new(0, 5), false);
    let start = |b: &mut Bench| {
        b.press("file-viewer.rename-symbol");
        let asked = b.asked();
        let [(id, Ask::PrepareRename(at))] = asked[..] else {
            panic!("{asked:?}");
        };
        assert_eq!(at, pos(0, 5));
        b.answer(id, Answer::RenameAt(Some(span(0, 4, 7)), None));
        b.type_("new");
        b.plain(Key::Enter);
        let asked = b.asked();
        let [(id, Ask::Rename { name, .. })] = &asked[..] else {
            panic!("{asked:?}");
        };
        assert_eq!(name, "new");
        *id
    };
    let id = start(&mut b);
    let edits = |b: &mut Bench| {
        let version = |path: &str| b.s.docs[&key("w", path)].version;
        let open = |path: &str, spans: &[(usize, usize)]| OpenEdit {
            path: path.into(),
            version: version(path),
            edits: spans
                .iter()
                .map(|s| edit(span(0, s.0, s.1), "new"))
                .collect(),
        };
        WorkspaceEdit {
            open: vec![open("a.rs", &[(4, 7), (10, 13)]), open("b.rs", &[(0, 3)])],
            closed: vec![],
        }
    };
    let edit_ = edits(&mut b);
    // The other file changes before the answer is here.
    b.s.docs
        .get_mut(&key("w", "b.rs"))
        .unwrap()
        .insert("x", false);
    let answer = |edit| Answer::Edit { edit, then: None };
    b.answer(id, answer(edit_));
    assert_eq!(b.doc().text(), "let old = old;");
    assert!(b.said().contains("Nothing was changed"));
    other(&mut b, "old");
    let id = start(&mut b);
    let edit_ = edits(&mut b);
    b.answer(id, answer(edit_));
    assert_eq!(b.doc().text(), "let old = old;", "first the disk");
    let both = [("a.rs", "let new = new;"), ("b.rs", "new")];
    let both = both.map(|(path, text)| (path.to_owned(), text.to_owned()));
    assert_eq!(b.write(Ok), both);
    for (path, text) in &both {
        let d = &b.s.docs[&key("w", path)];
        assert_eq!((&d.text(), d.is_dirty(), d.saving), (text, false, None));
    }
    // An answer nobody waits for changes nothing.
    let edit_ = edits(&mut b);
    b.answer(id + 1000, answer(edit_));
    assert_eq!(b.doc().text(), "let new = new;");
    // Nor one to a question about an earlier text, whatever it says it is for.
    b.asked();
    b.doc().load("let old = old;");
    b.doc().move_to(Pos::new(0, 5), false);
    let id = start(&mut b);
    b.doc().insert("x", false);
    let edit_ = edits(&mut b);
    b.answer(id, answer(edit_));
    assert_eq!(b.doc().text(), "let oxld = old;");
    // And none that the server knows to be old.
    b.doc().load("let old = old;");
    b.doc().move_to(Pos::new(0, 5), false);
    let id = start(&mut b);
    b.s.toasts = Default::default();
    b.answer(id, Answer::Outdated);
    assert!(b.said().contains("Nothing was changed"));
}

/// `prepareRename` is about the name the caret was on.
#[test]
fn a_rename_is_of_the_name_it_was_asked_for() {
    let mut b = Bench::served("foo bar");
    b.press("file-viewer.rename-symbol");
    let id = b.asked()[0].0;
    b.doc().move_to(Pos::new(0, 5), false);
    let name = Answer::RenameAt(Some(span(0, 0, 3)), Some("foo".into()));
    b.answer(id, name.clone());
    b.plain(Key::Enter);
    assert_eq!(b.asked(), [], "no field opens for a name the caret left");
    b.doc().load("foo bar");
    b.press("file-viewer.rename-symbol");
    let id = b.asked()[0].0;
    b.answer(id, name);
    b.frame(vec![Event::Text("new".into())], Modifiers::NONE);
    b.plain(Key::Enter);
    let asked = b.asked();
    let [(_, Ask::Rename { at, name })] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!((*at, name.as_str()), (pos(0, 0), "new"));
}

/// An agent writes the file while a list is open.
#[test]
fn a_list_goes_when_the_file_is_reloaded() {
    let mut b = Bench::served("\nlong line\n");
    let value = Item {
        span: Some(span(0, 0, 2)),
        ..item("value", "0")
    };
    b.complete("va", vec![value]);
    assert_eq!(b.labels(), ["value"]);
    b.doc().reload_external("keep this\nva\nlong line\n");
    b.idle();
    b.plain(Key::Enter);
    assert!(!b.doc().text().contains("value"), "{}", b.doc().text());

    b.press("file-viewer.quick-fix");
    let id = b.asked().last().unwrap().0;
    let fix = Fix {
        title: "Fix it".into(),
        preferred: true,
        fix: true,
    };
    b.answer(id, Answer::Actions(vec![fix]));
    assert_eq!(b.labels(), ["Fix it"]);
    b.doc().reload_external("first\nbad\n");
    b.idle();
    b.plain(Key::Enter);
    let asked = b.asked();
    assert!(!asked.iter().any(|a| matches!(a.1, Ask::Act { .. })));
}

/// Read by the real code, since only that makes an edit for a closed file.
fn closed(dir: &std::path::Path, paths: &[&str]) -> WorkspaceEdit {
    let one = |path: &&str| {
        let range = serde_json::json!({
            "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 3 },
        });
        let edit = serde_json::json!({ "range": range, "newText": "new" });
        (lsp::edits::uri(dir, path), serde_json::json!([edit]))
    };
    let files: serde_json::Map<_, _> = paths.iter().map(one).collect();
    let edit = serde_json::json!({ "changes": files });
    let edit = async {
        let (mut open, mut seen) = (HashMap::new(), HashMap::new());
        for path in paths {
            let known = lsp::edits::Known::read(dir, path, Default::default()).await;
            let known = known.unwrap();
            seen.insert(path.to_string(), known.version);
            open.insert(path.to_string(), known);
        }
        let targets = lsp::edits::targets(dir, &edit).unwrap();
        lsp::edits::collect(targets, &open, &seen)
    };
    let rt = tokio::runtime::Builder::new_current_thread().build();
    rt.unwrap().block_on(edit).unwrap()
}

/// The server of `a.rs` knows nothing of the tab with `b.txt`.
#[test]
fn a_tab_the_server_does_not_know_is_no_closed_file() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    std::fs::write(dir.join("b.txt"), "old").unwrap();
    let mut b = Bench::served("old");
    let mut other = Doc::new("w", "b.txt");
    other.load("old");
    b.s.docs.insert(key("w", "b.txt"), other);
    fn tab(b: &mut Bench) -> &mut Doc {
        b.s.docs.get_mut(&key("w", "b.txt")).unwrap()
    }
    let ask = |b: &mut Bench| {
        let version = b.doc().version;
        b.doc()
            .intel
            .wait(Waiting::Edit, version, Ask::Hover(pos(0, 0)));
        b.asked()[0].0
    };
    let both = |b: &mut Bench| WorkspaceEdit {
        open: vec![OpenEdit {
            path: "a.rs".into(),
            version: b.doc().version,
            edits: vec![edit(span(0, 0, 3), "new")],
        }],
        ..closed(&dir, &["b.txt"])
    };
    // With changes that are not saved: nothing happens.
    tab(&mut b).insert("my ", false);
    let (id, edit_) = (ask(&mut b), both(&mut b));
    b.answer(
        id,
        Answer::Edit {
            edit: edit_,
            then: None,
        },
    );
    assert_eq!(
        (b.doc().text().as_str(), tab(&mut b).text().as_str()),
        ("old", "my old")
    );
    assert!(b.s.language.writes.is_empty());
    assert!(b.said().contains("b.txt"), "{}", b.said());
    // Without: the tab changes, and is saved with the other one.
    tab(&mut b).undo();
    let (id, edit_) = (ask(&mut b), both(&mut b));
    b.answer(
        id,
        Answer::Edit {
            edit: edit_,
            then: None,
        },
    );
    let both = ["a.rs", "b.txt"].map(|path| (path.to_owned(), "new".to_owned()));
    assert_eq!(b.write(Ok), both);
    assert_eq!(
        (b.doc().text().as_str(), tab(&mut b).text().as_str()),
        ("new", "new")
    );
    assert!(!b.doc().is_dirty() && !tab(&mut b).is_dirty());
}

/// `old` becomes `new` in `a.rs`, which is open, and in `c.rs`, which is not.
fn both(b: &mut Bench, dir: &std::path::Path, then: Option<(u64, usize)>) {
    let version = b.doc().version;
    b.doc()
        .intel
        .wait(Waiting::Edit, version, Ask::Hover(pos(0, 0)));
    let id = b.asked()[0].0;
    let edit = WorkspaceEdit {
        open: vec![OpenEdit {
            path: "a.rs".into(),
            version,
            edits: vec![edit(span(0, 0, 3), "new")],
        }],
        ..closed(dir, &["c.rs"])
    };
    b.answer(id, Answer::Edit { edit, then });
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("c.rs"), "old").unwrap();
    (dir, root)
}

#[test]
fn open_files_and_the_command_wait_until_all_are_written() {
    let (_dir, dir) = project();
    for end in ["written", "failed", "typed", "opened"] {
        let mut b = Bench::served("old");
        both(&mut b, &dir, Some((1, 0)));
        assert_eq!(b.doc().text(), "old", "{end}");
        assert!(b.asked().is_empty());
        // The user saves, which has to wait.
        super::super::save(&mut b.s, "w", "a.rs");
        let saves = |b: &Bench| {
            let save = |c: &&crate::backend::Command| {
                matches!(c, crate::backend::Command::WriteFile { .. })
            };
            b.s.outbox.iter().filter(save).count()
        };
        assert_eq!(saves(&b), 0);
        let typed = matches!(end, "typed" | "opened");
        if end == "typed" {
            b.doc().insert("x", false);
        }
        if end == "opened" {
            // The other file, and typed in before it is written.
            let mut d = Doc::new("w", "c.rs");
            d.load("old");
            d.insert("x", false);
            b.s.docs.insert(key("w", "c.rs"), d);
        }
        let all = b.write(|done| match end {
            "failed" => Err(NotWritten {
                why: Why::Changed("c.rs".into()),
                restored: vec!["a.rs".into()],
                left: vec!["d.rs".into()],
            }),
            _ => Ok(done),
        });
        let new = |path: &str| (path.to_owned(), "new".to_owned());
        assert_eq!(all, [new("c.rs"), new("a.rs")]);
        let asked = b.asked();
        let command = matches!(asked[..], [(_, Ask::Command { .. })]);
        assert_eq!(command, end == "written", "{asked:?}");
        let text = match end {
            "written" => "new",
            "typed" => "xold",
            _ => "old",
        };
        assert_eq!(b.doc().text(), text, "{end}");
        assert_eq!(b.doc().is_dirty(), end == "typed");
        let said = b.said();
        if end == "failed" {
            let named = ["c.rs", "back: a.rs", "Still changed: d.rs"];
            assert!(named.iter().all(|n| said.contains(n)), "{said}");
        }
        // What was written is taken back, and only then is it said.
        let back = std::mem::take(&mut b.s.language.writes);
        assert_eq!(back.len(), typed as usize, "{end}");
        if let [(_, id, Write::Back(done))] = &back[..] {
            assert_eq!(done.len(), 2);
            assert!(!said.contains("Nothing was changed"), "{said}");
            let left = end == "opened";
            let not = NotWritten {
                why: Why::Changed("a.rs".into()),
                restored: vec![],
                left: vec!["a.rs".into()],
            };
            b.tell(Update::Written {
                workspace: "w".into(),
                id: *id,
                result: if left { Err(not) } else { Ok(vec![]) },
            });
            let said = b.said();
            assert_eq!(said.contains("Nothing was changed"), !left, "{said}");
            assert_eq!(said.contains("Still changed: a.rs"), left, "{said}");
        }
        assert_eq!(b.doc().saving, None, "{end}");
        super::super::save(&mut b.s, "w", "a.rs");
        assert_eq!(saves(&b), 1, "it can be saved again");
    }
}

/// The other name of a file is found where the disk is.
#[test]
fn a_file_that_is_open_under_another_name_is_named() {
    let (_dir, dir) = project();
    let mut b = Bench::served("old");
    let mut link = Doc::new("w", "link.rs");
    link.load("old");
    b.s.docs.insert(key("w", "link.rs"), link);
    both(&mut b, &dir, None);
    let tabs = match &b.s.language.writes[..] {
        [(.., Write::All { tabs, .. })] => tabs.clone(),
        all => panic!("{all:?}"),
    };
    assert!(tabs.contains(&"link.rs".into()));
    let (path, tab) = ("c.rs".to_owned(), "link.rs".to_owned());
    b.write(|_| Err(Why::Alias { path, tab }.into()));
    let said = b.said();
    assert!(said.contains("c.rs") && said.contains("link.rs"), "{said}");
    assert_eq!(b.doc().text(), "old");
}

/// Picked, then typed on, and the server answers with a command alone.
#[test]
fn a_command_is_not_run_for_a_text_that_is_gone() {
    for typed in [false, true] {
        let mut b = Bench::served("old");
        b.doc().act(1, 0);
        let id = b.asked()[0].0;
        if typed {
            b.doc().insert("x", false);
        }
        let edit = WorkspaceEdit::default();
        let then = Some((1, 0));
        b.answer(id, Answer::Edit { edit, then });
        let asked = b.asked();
        let runs = asked.iter().any(|a| matches!(a.1, Ask::Command { .. }));
        assert_eq!(runs, !typed, "{asked:?}");
    }
}

/// The same while the other files of the action are written.
#[test]
fn a_command_is_not_run_when_the_file_changes_during_the_writing() {
    let (_dir, dir) = project();
    for typed in [false, true] {
        let mut b = Bench::served("old");
        b.doc().act(1, 0);
        let id = b.asked()[0].0;
        let edit = closed(&dir, &["c.rs"]);
        let then = Some((1, 0));
        b.answer(id, Answer::Edit { edit, then });
        if typed {
            b.doc().insert("x", false);
        }
        b.write(Ok);
        let asked = b.asked();
        let runs = asked.iter().any(|a| matches!(a.1, Ask::Command { .. }));
        assert_eq!(runs, !typed, "{asked:?}");
        let back = matches!(b.s.language.writes[..], [(.., Write::Back(_))]);
        assert_eq!(back, typed);
    }
}

/// An answer about the text before says so by its version.
#[test]
fn a_file_that_was_opened_again_has_another_version() {
    let version = || {
        let mut d = Doc::new("w", "b.rs");
        d.load("old");
        d.version
    };
    assert_ne!(version(), version());
}

/// ⌃Space right after an agent wrote the file.
#[test]
fn the_words_after_a_reload_are_those_of_the_new_text() {
    // Other tests count versions as well, so not every round has two in a row.
    for _ in 0..50 {
        let mut b = Bench::new("a.rs", "value\n");
        let end = b.doc().buf.end();
        b.doc().move_to(end, false);
        b.type_("va");
        assert_eq!(b.labels(), ["value"]);
        b.doc().reload_external("vault\nva");
        let end = b.doc().buf.end();
        b.doc().move_to(end, false);
        b.doc().suggest(true);
        assert_eq!(b.labels(), ["vault"]);
    }
}

#[test]
fn a_server_that_asks_for_an_edit_is_told_the_result() {
    let mut b = Bench::served("old");
    let ask = |b: &mut Bench, token, edit| {
        b.tell(Update::Edit {
            workspace: "w".into(),
            token,
            edit,
        });
        std::mem::take(&mut b.s.language.applied)
    };
    let version = b.doc().version;
    let one = |version| WorkspaceEdit {
        open: vec![OpenEdit {
            path: "a.rs".into(),
            version,
            edits: vec![edit(span(0, 0, 3), "new")],
        }],
        closed: vec![],
    };
    let old = ask(&mut b, 1, Ok(one(version + 1_000_000)));
    assert_eq!(old, [("w".to_owned(), 1, false)]);
    assert_eq!(b.doc().text(), "old");
    let now = ask(&mut b, 2, Ok(one(version)));
    assert_eq!(now, [("w".to_owned(), 2, true)]);
    assert_eq!(b.doc().text(), "new");
    // The session has said so already. The edit before stays.
    assert_eq!(ask(&mut b, 3, Err(Trouble::Outdated)), []);
    assert!(b.said().contains("only carried out in part"));
    let old = ask(&mut b, 4, Ok(one(version)));
    assert_eq!(old, [("w".to_owned(), 4, false)]);
    assert!(b.said().contains("only carried out in part"));
}

/// The changes of an action are made before its command runs.
#[test]
fn what_an_action_changed_is_not_denied_when_its_command_fails() {
    for (changes, ends) in [(true, false), (false, false), (true, true)] {
        let mut b = Bench::served("old");
        b.doc().act(1, 0);
        let id = b.asked()[0].0;
        let version = b.doc().version;
        let open = vec![OpenEdit {
            path: "a.rs".into(),
            version,
            edits: vec![edit(span(0, 0, 3), "new")],
        }];
        let edit = WorkspaceEdit {
            open: if changes { open } else { vec![] },
            closed: vec![],
        };
        let then = Some((1, 0));
        b.answer(id, Answer::Edit { edit, then });
        let id = b.asked()[0].0;
        let partly = |b: &mut Bench| b.said().contains("only carried out in part");
        if ends {
            // It is over, and the next question is another matter.
            let edit = WorkspaceEdit::default();
            b.answer(id, Answer::Edit { edit, then: None });
        } else {
            b.answer(id, Answer::Outdated);
            assert_eq!(partly(&mut b), changes);
            assert_eq!(b.said().contains("Nothing was changed"), !changes);
        }
        b.doc().act(1, 0);
        let id = b.asked()[0].0;
        b.answer(id, Answer::Outdated);
        assert!(b.said().contains("Nothing was changed"), "{changes} {ends}");
    }
}

/// The list of files is what is on screen while an agent works.
#[test]
fn servers_hear_of_files_that_the_file_list_finds() {
    use crate::backend::listing::Listing;
    let mut b = Bench::served("old");
    b.s.language.open.insert(key("w", "a.rs"));
    let mut list = |paths: &[&str], git: &[&str]| {
        crate::workspace_refresh::request_files(&mut b.s, "w", "/tmp/x".into());
        let started = b.s.file_lists["w"].pending.unwrap();
        let paths = paths.iter().map(|p| p.to_string()).collect();
        let entry = |p: &&str| {
            let entry = claudette::model::diff::GitStatusEntry {
                status: claudette::model::diff::FileStatus::Modified,
                layer: claudette::model::diff::GitFileLayer::Unstaged,
            };
            (p.to_string(), entry)
        };
        let listing = Listing {
            paths: Arc::new(crate::file_links::Index::new(paths)),
            statuses: git.iter().map(entry).collect(),
        };
        crate::workspace_refresh::apply_files(&mut b.s, "w", started, Ok(listing));
        let told = std::mem::take(&mut b.s.language.disk);
        assert!(told.iter().all(|t| t.0 == "w"));
        told.into_iter().flat_map(|t| t.1).collect::<Vec<_>>()
    };
    // The first list says nothing new, but for what git says.
    assert_eq!(list(&["a", "c", "d"], &["c"]), ["c"]);
    // Which of them changed is found out elsewhere.
    assert_eq!(list(&["a", "c", "d"], &["c"]), ["c"]);
    // Made, and committed at once; deleted; and changed back.
    assert_eq!(list(&["a", "b", "d", "e"], &[]), ["b", "c", "e"]);
    assert_eq!(list(&["a", "b", "d", "e"], &[]), Vec::<String>::new());
}

#[test]
fn an_undone_item_gets_no_imports_and_a_kept_one_is_undone_with_them() {
    let import = || Answer::Item {
        index: 0,
        doc: String::new(),
        extra: vec![edit(span(0, 0, 0), "use map;\n")],
    };
    let accept = |b: &mut Bench| {
        b.doc().move_to(Pos::new(1, 0), false);
        b.complete("Ha", vec![item("HashMap", "1")]);
        b.plain(Key::Tab);
        assert_eq!(b.doc().text(), "\nHashMap");
        b.asked().last().expect("asked for the imports").0
    };
    let mut b = Bench::served("\n");
    let id = accept(&mut b);
    b.doc().undo();
    b.answer(id, import());
    assert_eq!(b.doc().text(), "\nHa");

    let mut b = Bench::served("\n");
    let id = accept(&mut b);
    b.answer(id, import());
    assert_eq!(b.doc().text(), "use map;\n\nHashMap");
    b.doc().undo();
    assert_eq!(b.doc().text(), "\nHa");
    b.doc().redo();
    assert_eq!(b.doc().text(), "use map;\n\nHashMap");
    b.doc().undo();

    // Undoing what was typed after it leaves it in.
    let mut b = Bench::served("\n");
    let id = accept(&mut b);
    b.type_("!");
    b.doc().undo();
    b.answer(id, import());
    assert_eq!(b.doc().text(), "use map;\n\nHashMap");
}

#[test]
fn a_quick_fix_is_picked_applied_and_followed_by_its_command() {
    let mut b = Bench::served("a");
    b.press("file-viewer.quick-fix");
    let id = b.asked()[0].0;
    b.answer(id, Answer::Actions(vec![]));
    assert!(b.said().contains("No fixes"));
    b.press("file-viewer.quick-fix");
    let list = b.asked()[0].0;
    let fix = |title: &str| Fix {
        title: title.into(),
        preferred: false,
        fix: true,
    };
    b.answer(list, Answer::Actions(vec![fix("First"), fix("Second")]));
    assert!(b.stage.has("Second"));
    b.plain(Key::ArrowDown);
    b.plain(Key::Enter);
    let asked = b.asked();
    let [
        (
            id,
            Ask::Act {
                list: from,
                index: 1,
            },
        ),
    ] = asked[..]
    else {
        panic!("{asked:?}");
    };
    assert_eq!(from, list);
    let version = b.doc().version;
    let edit = WorkspaceEdit {
        open: vec![OpenEdit {
            path: "a.rs".into(),
            version,
            edits: vec![edit(span(0, 0, 1), "b")],
        }],
        closed: vec![],
    };
    let then = Some((list, 1));
    b.answer(id, Answer::Edit { edit, then });
    assert_eq!(b.doc().text(), "b");
    assert!(b.doc().saving.is_none(), "one file stays unsaved");
    assert!(matches!(
        b.asked()[..],
        [(_, Ask::Command { index: 1, .. })]
    ));
}

#[test]
fn the_server_formats_and_the_built_in_formatter_steps_in() {
    let mut b = Bench::served("fn  a()  {}\nfn b() {}");
    b.doc().move_to(Pos::new(1, 3), false);
    b.press("file-viewer.format-document");
    let id = b.asked()[0].0;
    let whole = edit((pos(0, 0), pos(1, 9)), "fn a() {}\n\nfn b() {}");
    b.answer(id, Answer::Format(vec![whole]));
    assert_eq!(b.doc().text(), "fn a() {}\n\nfn b() {}");
    assert_eq!(
        b.doc().sel.head,
        Pos::new(2, 3),
        "the caret keeps its place"
    );
    b.doc().undo();
    assert_eq!(b.doc().text(), "fn  a()  {}\nfn b() {}");

    let mut b = Bench::new("a.json", "{\"a\":1}");
    let mut ready = status(State::Ready);
    ready.server = "json";
    b.tell(Update::Attached {
        workspace: "w".into(),
        path: "a.json".into(),
        root: "/p".into(),
    });
    b.tell(Update::Status(Box::new(ready)));
    b.press("file-viewer.format-document");
    let id = b.asked()[0].0;
    b.tell(Update::Answer {
        workspace: "w".into(),
        path: "a.json".into(),
        id,
        answer: Answer::Failed(String::new()),
    });
    assert_eq!(b.doc().text(), "{\n    \"a\": 1\n}");
}

#[test]
fn the_row_with_the_path_says_what_the_server_does() {
    let mut b = Bench::served("");
    assert!(b.stage.has("rust-analyzer"));
    let mut busy = status(State::Ready);
    busy.busy = Some("Indexing 40%".into());
    b.tell(Update::Status(Box::new(busy)));
    assert!(b.stage.has("rust-analyzer · Indexing 40%"));
    b.tell(Update::Status(Box::new(status(State::NotFound))));
    assert!(!b.stage.has("rust-analyzer"));
    let mut off = status(State::Untrusted);
    off.program = None;
    b.tell(Update::Status(Box::new(off)));
    assert!(b.stage.has("Rust"));
    let chip = status::of(&b.s, "w", "a.rs").unwrap();
    assert!(chip.trouble && chip.tip.contains("fork"), "{chip:?}");
}

#[test]
fn a_version_from_the_future_does_not_break_the_settings() {
    let mut s = AppState::default();
    assert!(config(&s).enabled);
    s.settings.insert(sync::SERVERS.into(), "[1]".into());
    assert!(config(&s).servers.is_empty());
    let user = lsp::Override {
        command: "/opt/ra".into(),
        ..Default::default()
    };
    setting(&mut s, "rust", user.clone());
    assert_eq!(config(&s).servers["rust"], user);
    setting(&mut s, "rust", Default::default());
    assert_eq!(s.settings[sync::SERVERS], "{}");
    let text = r#"{"rust":{"enabled":false,"later":1}}"#;
    s.settings.insert(sync::SERVERS.into(), text.into());
    assert!(!config(&s).servers["rust"].enabled);
}

struct Nowhere(std::sync::Mutex<Vec<Update>>);

impl lsp::Host for Nowhere {
    fn env(&self, _: &str) -> lsp::BoxFuture<'static, claudette::env_provider::ResolvedEnv> {
        Box::pin(async { Default::default() })
    }

    fn emit(&self, update: Update) {
        self.0.lock().unwrap().push(update);
    }
}

#[tokio::test]
async fn only_the_open_files_of_an_awake_local_workspace_are_sent() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Nowhere(Default::default()));
    let to = lsp::Handle::start(dir.path().join("none.db"), host.clone());
    let mut b = Bench::new("a.rs", "a");
    let ctx = egui::Context::default();
    b.s.workspaces[0].worktree_path = Some(dir.path().to_string_lossy().into_owned());
    b.s.settings.insert("theme".into(), "x".into());
    b.s.view = crate::state::View::Workspace;
    let mut large = Doc::new("w", "b.rs");
    large.status = DocStatus::Failed("no".into());
    b.s.docs.insert(key("w", "b.rs"), large);
    b.s.docs.insert(key("w", "a.txt"), {
        let mut d = Doc::new("w", "a.txt");
        d.load("words");
        d
    });
    let open = |s: &AppState| {
        let mut all: Vec<_> = s.language.open.iter().map(|k| k.1.clone()).collect();
        all.sort();
        all
    };
    sync(&ctx, &mut b.s, &to);
    assert_eq!(open(&b.s), ["a.rs"]);
    b.s.workspaces[0].sleeping = true;
    sync(&ctx, &mut b.s, &to);
    assert!(open(&b.s).is_empty());
    b.s.workspaces[0].sleeping = false;
    sync(&ctx, &mut b.s, &to);
    assert_eq!(open(&b.s), ["a.rs"]);
    b.s.settings.insert(ENABLED.into(), "false".into());
    sync(&ctx, &mut b.s, &to);
    assert!(open(&b.s).is_empty());
    b.s.settings.insert(ENABLED.into(), "true".into());
    sync(&ctx, &mut b.s, &to);
    assert_eq!(open(&b.s), ["a.rs"]);
    b.s.docs.remove(&key("w", "a.rs"));
    sync(&ctx, &mut b.s, &to);
    assert!(open(&b.s).is_empty());
    let mut again = Doc::new("w", "a.rs");
    again.load("a");
    b.s.docs.insert(key("w", "a.rs"), again);
    sync(&ctx, &mut b.s, &to);
    // The database does not know the workspace, so nothing may run in it.
    let states = || -> Vec<State> {
        let seen = host.0.lock().unwrap();
        let state = |u: &Update| match u {
            Update::Status(s) => Some(s.state.clone()),
            _ => None,
        };
        seen.iter().filter_map(state).collect()
    };
    let settled = || states().last() == Some(&State::Idle);
    for _ in 0..3000 {
        if states().len() > 1 && settled() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(settled(), "{:?}", states());
    to.shutdown().await;
    assert!(!states().contains(&State::Ready), "{:?}", states());
}
