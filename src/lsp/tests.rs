use super::*;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::model::CodeTrust;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture {
    dir: tempfile::TempDir,
    shared: Arc<Shared>,
    handle: Handle,
    updates: mpsc::UnboundedReceiver<Update>,
}

struct TestHost {
    vars: Vec<(&'static str, String)>,
    tx: mpsc::UnboundedSender<Update>,
}

impl Host for TestHost {
    fn env(&self, _: &str) -> BoxFuture<'static, ResolvedEnv> {
        let vars = self.vars.iter();
        let vars = vars
            .map(|(k, v)| (k.to_string(), Some(v.clone())))
            .collect();
        Box::pin(std::future::ready(ResolvedEnv {
            vars,
            sources: Vec::new(),
        }))
    }

    fn emit(&self, update: Update) {
        let _ = self.tx.send(update);
    }
}

fn quick() -> Limits {
    Limits {
        servers: 2,
        idle: Duration::from_secs(600),
        unused: Duration::from_secs(600),
        backoff: Duration::from_millis(10),
        leave: Duration::from_millis(1500),
        ..Limits::default()
    }
}

impl Fixture {
    fn new(mode: &str, trust: CodeTrust, limits: Limits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path).unwrap();
        let root = dir.path().to_string_lossy();
        db.insert_repository(&make_repo("r", &root, "r")).unwrap();
        for id in ["w", "v", "u"] {
            let tree = dir.path().join(id);
            std::fs::create_dir_all(tree.join(".git")).unwrap();
            let mut ws = make_workspace(id, "r", id);
            ws.worktree_path = Some(tree.to_string_lossy().into_owned());
            ws.code_trust = trust;
            db.insert_workspace(&ws).unwrap();
            db.set_workspace_code_trust(id, trust).unwrap();
        }
        let (tx, updates) = mpsc::unbounded_channel();
        let log = dir.path().join("log").to_string_lossy().into_owned();
        let vars = vec![(fake::LOG, log), (fake::MODE, mode.to_owned())];
        let host = Arc::new(TestHost { vars, tx });
        let shared = Shared::new(db_path, host, limits);
        let handle = Handle::with(shared.clone());
        handle.configure(fake::config());
        Self {
            dir,
            shared,
            handle,
            updates,
        }
    }

    fn db(&self) -> Database {
        Database::open(&self.dir.path().join("test.db")).unwrap()
    }

    fn tree(&self, ws: &str) -> PathBuf {
        self.dir.path().join(ws)
    }

    fn open(&self, ws: &str, text: &str) {
        self.handle.open(Open {
            workspace: ws.into(),
            worktree: self.tree(ws),
            path: "a.rs".into(),
            text: text.into(),
            version: 1,
            from: None,
        });
    }

    async fn until<T>(&mut self, mut want: impl FnMut(Update) -> Option<T>) -> T {
        let wait = async {
            loop {
                let update = self.updates.recv().await.expect("the manager ended");
                if let Some(found) = want(update) {
                    return found;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), wait)
            .await
            .expect("nothing came")
    }

    async fn state(&mut self, ws: &str, want: impl Fn(&State) -> bool) -> Status {
        self.until(|u| match u {
            Update::Status(s) if s.workspace == ws && want(&s.state) => Some(*s),
            _ => None,
        })
        .await
    }

    async fn ready(&mut self, ws: &str) -> Status {
        self.state(ws, |s| *s == State::Ready).await
    }

    async fn ask(&mut self, id: u64, ask: Ask) -> Answer {
        self.handle.ask("w", "a.rs", id, ask);
        self.until(|u| match u {
            Update::Answer { id: i, answer, .. } if i == id => Some(answer),
            _ => None,
        })
        .await
    }

    /// Carry out what is to change in files that are not open.
    fn write(&self, edit: WorkspaceEdit) -> Result<Vec<Written>, NotWritten> {
        let all: Vec<Change> = edit.closed.into_iter().map(ClosedEdit::change).collect();
        commit::commit(&self.tree("w"), &all, &["a.rs".into()])
    }

    /// Wait until the server has written this line to its log `n` times.
    async fn logged(&self, line: &str, n: usize) {
        for _ in 0..500 {
            if self.log().lines().filter(|l| *l == line).count() >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {line}: {}", self.log());
    }

    async fn known_text(&mut self, id: u64) -> String {
        match self.ask(id, Ask::Hover(Pos::default())).await {
            Answer::Hover(Some(h)) => h.text,
            other => panic!("{other:?}"),
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    fn pids(&self, what: &str) -> Vec<u32> {
        let log = self.log();
        let pid = |l: &str| l.strip_prefix(what)?.trim().parse().ok();
        log.lines().filter_map(pid).collect()
    }
}

fn gone(pid: u32) -> bool {
    for _ in 0..200 {
        // A killed grandchild stays a zombie where nobody reaps orphans.
        #[cfg(target_os = "linux")]
        if std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z ")) {
            return true;
        }
        if crate::process_tree::start_time_ms(pid).is_none() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_follows_the_text_and_answers() {
    for encoding in ["utf-16", "utf-8", "utf-32"] {
        let mut f = Fixture::new(encoding, CodeTrust::Trusted, quick());
        f.open("w", "é🦀 one\ntwo");
        let status = f.ready("w").await;
        assert!(status.features.completion && status.features.rename);
        let first = f
            .until(|u| match u {
                Update::Diagnostics { list, version, .. } => Some((list, version)),
                _ => None,
            })
            .await;
        assert_eq!((first.0[0].message.as_str(), first.1), ("odd", 1));
        let splice = |start, old_len, lines: &[&str]| Splice {
            start,
            old_len,
            lines: lines.iter().map(|l| l.to_string()).collect(),
        };
        f.handle.change("w", "a.rs", splice(0, 1, &["🦀é", "x"]), 2);
        f.handle.change("w", "a.rs", splice(2, 1, &["last 🦀"]), 3);
        assert_eq!(f.known_text(1).await, "🦀é\nx\nlast 🦀");
        let Answer::Items(items, false) = f
            .ask(
                2,
                Ask::Complete {
                    at: Pos { line: 1, col: 1 },
                    trigger: None,
                    again: false,
                },
            )
            .await
        else {
            panic!()
        };
        assert_eq!(items[1].label, "beta");
        let Answer::Item { doc, extra, .. } = f.ask(3, Ask::Item { list: 2, index: 1 }).await
        else {
            panic!()
        };
        assert_eq!((doc.as_str(), extra.len()), ("about", 1));
        // The first unit of a line that starts with a crab is half of it.
        let Answer::Definition(places) = f.ask(4, Ask::Definition(Pos::default())).await else {
            panic!()
        };
        assert_eq!(
            (places[0].path.as_str(), places[0].line.as_str()),
            ("a.rs", "🦀é")
        );
        let name = Ask::Rename {
            at: Pos::default(),
            name: "X".into(),
        };
        let Answer::Edit { edit, then: None } = f.ask(5, name).await else {
            panic!()
        };
        assert_eq!((edit.open[0].version, edit.closed.len()), (3, 0));
        f.handle.shutdown().await;
    }
}

fn rename(name: &str) -> Ask {
    Ask::Rename {
        at: Pos::default(),
        name: name.into(),
    }
}

fn line(text: &str) -> Splice {
    Splice {
        start: 0,
        old_len: 1,
        lines: vec![text.into()],
    }
}

/// One change of the first character of these files, with a version each.
fn change(files: &[(&str, Value)]) -> String {
    let one = |(path, version): &(&str, Value)| {
        serde_json::json!({
            "textDocument": { "uri": format!("$ROOT/{path}"), "version": version },
            "edits": [{
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 1 },
                },
                "newText": "X",
            }],
        })
    };
    let all: Vec<Value> = files.iter().map(one).collect();
    serde_json::json!({ "documentChanges": all }).to_string()
}

/// The server's answer is for the text it was asked about, not for the one
/// that is there when it comes.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_for_an_older_text_is_not_passed_on() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    f.open("w", "one");
    f.ready("w").await;
    f.handle.ask("w", "a.rs", 1, rename("late"));
    f.handle.change("w", "a.rs", line("new\none"), 2);
    let answer = f.until(|u| match u {
        Update::Answer { id: 1, answer, .. } => Some(answer),
        _ => None,
    });
    assert_eq!(answer.await, Answer::Outdated);
    // Without a change in between it is.
    let Answer::Edit { edit, .. } = f.ask(2, rename("now")).await else {
        panic!()
    };
    assert_eq!(edit.open[0].version, 2);

    // Its own version counts, also for a file that was opened since.
    for (version, fits) in [(1, true), (7, false)] {
        let mode = change(&[("a.rs", version.into()), ("b.rs", Value::from(0))]);
        let mut f = Fixture::new(&mode, CodeTrust::Trusted, quick());
        std::fs::write(f.tree("w").join("b.rs"), "two").unwrap();
        f.open("w", "one");
        f.ready("w").await;
        match f.ask(1, rename("x")).await {
            Answer::Edit { edit, .. } if fits => {
                assert_eq!((edit.open.len(), edit.closed.len()), (1, 1));
            }
            other => assert_eq!(other, Answer::Outdated),
        }
    }
}

/// Not every server looks at the disk itself.
#[tokio::test(flavor = "multi_thread")]
async fn the_server_is_told_of_files_that_changed() {
    let mode = change(&[("b.rs", Value::Null)]);
    let mut f = Fixture::new(&mode, CodeTrust::Trusted, quick());
    let file = f.tree("w").join("b.rs");
    std::fs::write(&file, "old").unwrap();
    std::fs::write(f.tree("w").join("same.rs"), "").unwrap();
    f.open("w", "o");
    f.ready("w").await;
    let write = |text: &str| {
        // The clock of a file system is coarser than ours.
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(&file, text).unwrap();
        std::thread::sleep(Duration::from_millis(30));
    };
    let closed = |answer: Answer| match answer {
        Answer::Edit { edit, .. } => edit.closed.len(),
        other => panic!("{other:?}"),
    };
    let name = || rename("new");
    assert_eq!(closed(f.ask(1, name()).await), 1);
    // Nobody said so. It hears of it once the file is only on disk again.
    write("old and more");
    assert_eq!(closed(f.ask(2, name()).await), 1);
    // Told by the app.
    // The place need not have the name: receivers in Go are renamed as well.
    write("x, another name");
    let paths = ["b.rs", "gone.rs", "same.rs", "made.rs"];
    std::fs::write(f.tree("w").join("made.rs"), "").unwrap();
    let paths = || paths.map(str::to_owned).to_vec();
    f.handle.changed_on_disk("w", paths());
    // Once is enough.
    f.handle.changed_on_disk("w", paths());
    f.known_text(5).await;
    let log = f.log();
    let told: Vec<&str> = log.lines().filter(|l| l.starts_with("file ")).collect();
    let made = "file made.rs 1";
    assert_eq!(told, ["file b.rs 2", "file b.rs 2", "file gone.rs 3", made]);
}

/// A server that read a file long ago, and nobody told it of the change. The
/// old places still have the name, or something that starts with it.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_is_for_what_is_on_disk_not_for_what_the_server_read() {
    let mut f = Fixture::new("index", CodeTrust::Trusted, quick());
    let (b, c) = (f.tree("w").join("b.rs"), f.tree("w").join("c.rs"));
    std::fs::write(&b, "old\nx\n").unwrap();
    f.open("w", "old");
    f.ready("w").await;
    let all = (Pos::default(), Pos { line: 0, col: 3 });
    for (round, how) in ["rename", "action", "command"].into_iter().enumerate() {
        std::fs::write(&b, "old_limit\nx old\n").unwrap();
        let id = round as u64 * 10;
        let edit = match how {
            "rename" => f.ask(id, rename("new")).await,
            "action" => {
                f.ask(id, Ask::Actions(all)).await;
                f.ask(id + 1, Ask::Act { list: id, index: 0 }).await
            }
            _ => {
                f.ask(id, Ask::Actions(all)).await;
                let run = Ask::Act { list: id, index: 1 };
                let Answer::Edit { then, .. } = f.ask(id + 1, run).await else {
                    panic!()
                };
                assert_eq!(then, Some((id, 1)));
                let command = Ask::Command { list: id, index: 1 };
                f.handle.ask("w", "a.rs", id + 2, command);
                let edit = f.until(|u| match u {
                    Update::Edit { token, edit, .. } => Some((token, edit.unwrap())),
                    _ => None,
                });
                let (token, edit) = edit.await;
                // It was carried out twice, and nothing came of the first.
                let runs = f.log().matches("workspace/executeCommand").count();
                assert_eq!((runs, f.log().matches("\"applied\":false").count()), (2, 1));
                f.handle.applied("w", token, true);
                Answer::Edit { edit, then: None }
            }
        };
        let Answer::Edit { edit, .. } = edit else {
            panic!("{how}: {edit:?}")
        };
        assert_eq!((edit.open.len(), edit.closed.len()), (1, 1), "{how}");
        f.write(edit).unwrap();
        let now = std::fs::read_to_string(&b).unwrap();
        assert_eq!(now, "old_limit\nx new\n", "{how}");
        // The server has it from disk again.
        f.logged("closed b.rs", round + 1).await;
        assert_eq!(f.log().matches("opened b.rs").count(), round + 1);
    }
    // A file it was told of a moment ago, and has not looked at. Its times are
    // no help either.
    std::fs::write(&c, "old").unwrap();
    let late = std::time::SystemTime::now() + Duration::from_secs(100_000);
    let file = std::fs::File::options().write(true).open(&c).unwrap();
    file.set_modified(late).unwrap();
    f.handle.changed_on_disk("w", vec!["c.rs".into()]);
    for id in [40, 41] {
        let Answer::Edit { edit, .. } = f.ask(id, rename("new")).await else {
            panic!()
        };
        let closed: Vec<&str> = edit.closed.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(closed, ["c.rs"]);
    }
}

/// Written, and taken back because the user typed on.
#[tokio::test(flavor = "multi_thread")]
async fn the_server_hears_of_what_was_written_and_taken_back() {
    let mut f = Fixture::new("index", CodeTrust::Trusted, quick());
    let b = f.tree("w").join("b.rs");
    std::fs::write(&b, "old").unwrap();
    f.open("w", "one");
    f.ready("w").await;
    let changes = vec![Change::new("b.rs".into(), "old".into(), "new".into())];
    let tabs = vec!["a.rs".to_owned()];
    f.handle
        .write("w", &f.tree("w"), 1, Write::All { changes, tabs });
    let mut done = Vec::new();
    for (id, text) in [(1, "new"), (2, "old")] {
        let written = f.until(|u| match u {
            Update::Written { id: i, result, .. } if i == id => Some(result),
            _ => None,
        });
        done.extend(written.await.unwrap());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), text);
        // A new file takes the place of the old one: created, then changed.
        f.logged(&format!("file b.rs {id}"), 1).await;
        if id == 1 {
            let back = Write::Back(std::mem::take(&mut done));
            f.handle.write("w", &f.tree("w"), 2, back);
        }
    }
}

fn git_init(tree: &Path) {
    let git = crate::process::std_command("git")
        .args(["init", "-q"])
        .current_dir(tree)
        .status();
    assert!(git.unwrap().success());
}

/// An agent made files, or a terminal did, and nobody has said so yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_rename_finds_new_files_by_itself() {
    let mut f = Fixture::new("index", CodeTrust::Trusted, quick());
    let tree = f.tree("w");
    git_init(&tree);
    std::fs::create_dir(tree.join("deep")).unwrap();
    let write = |path: &str, text: &str| std::fs::write(tree.join(path), text).unwrap();
    write(".gitignore", "made.rs\n");
    write("b.rs", "nothing yet");
    f.open("w", "old");
    f.ready("w").await;
    // The clock of a file system is coarser than ours.
    tokio::time::sleep(Duration::from_millis(30)).await;
    for path in ["b.rs", "c.rs", "deep/d.rs", "made.rs", "notes.txt"] {
        write(path, "old");
    }
    let Answer::Edit { edit, .. } = f.ask(1, rename("new")).await else {
        panic!()
    };
    let mut closed: Vec<&str> = edit.closed.iter().map(|e| e.path.as_str()).collect();
    closed.sort_unstable();
    assert_eq!(closed, ["b.rs", "c.rs", "deep/d.rs"]);
    assert!(!f.log().contains("notes.txt"));
    // One that was only ever here for a moment.
    f.write(edit).unwrap();
    std::fs::remove_file(tree.join("c.rs")).unwrap();
    f.ask(2, rename("newer")).await;
    f.logged("file c.rs 3", 1).await;
}

/// Git describes the same files again and again while the server thinks.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_without_changes_does_not_disturb_a_rename() {
    let mut f = Fixture::new("slowindex", CodeTrust::Trusted, quick());
    std::fs::write(f.tree("w").join("b.rs"), "old").unwrap();
    f.open("w", "old");
    f.ready("w").await;
    let handle = f.handle.clone();
    let refresh = tokio::spawn(async move {
        loop {
            handle.changed_on_disk("w", vec!["b.rs".into()]);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let answer = f.ask(1, rename("new")).await;
    refresh.abort();
    let Answer::Edit { edit, .. } = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(edit.closed.len(), 1);
    assert_eq!(f.log().matches("opened b.rs").count(), 1);
}

/// The marker can't be written without a git folder. The server goes anyway.
#[tokio::test(flavor = "multi_thread")]
async fn a_marker_that_cannot_be_written_still_ends_the_server() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    f.open("w", "one");
    f.ready("w").await;
    std::fs::remove_dir_all(f.tree("w").join(".git")).unwrap();
    assert!(crate::code_trust::write_marker(&f.tree("w")).is_err());
    assert!(gone(f.pids("start")[0]));
}

/// Something writes the file between the two questions, and after the second.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changes_during_a_rename_is_looked_at_again() {
    for name in ["late", "later"] {
        let mut f = Fixture::new("index", CodeTrust::Trusted, quick());
        let b = f.tree("w").join("b.rs");
        std::fs::write(&b, "old").unwrap();
        f.open("w", "old");
        f.ready("w").await;
        f.handle.ask("w", "a.rs", 1, rename(name));
        let asked = if name == "late" { 1 } else { 2 };
        f.logged("textDocument/rename", asked).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        std::fs::write(&b, "theirs old").unwrap();
        f.handle.changed_on_disk("w", vec!["b.rs".into()]);
        let answer = f.until(|u| match u {
            Update::Answer { id: 1, answer, .. } => Some(answer),
            _ => None,
        });
        let Answer::Edit { edit, .. } = answer.await else {
            panic!("{name}")
        };
        f.write(edit).unwrap();
        let now = std::fs::read_to_string(&b).unwrap();
        assert_eq!(now, format!("theirs {name}"));
    }
}

/// Closed, changed and opened again while the server thinks.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_was_opened_again_is_another_text() {
    let mut f = Fixture::new("index", CodeTrust::Trusted, quick());
    let open = |f: &Fixture, text: &str| {
        f.handle.open(Open {
            workspace: "w".into(),
            worktree: f.tree("w"),
            path: "b.rs".into(),
            text: text.into(),
            version: next_version(),
            from: None,
        });
    };
    f.open("w", "old");
    f.ready("w").await;
    open(&f, "old");
    f.handle.ask("w", "a.rs", 1, rename("late"));
    f.logged("textDocument/rename", 1).await;
    f.handle.close("w", "b.rs");
    open(&f, "abc");
    f.handle.changed_on_disk("w", vec!["c.rs".into()]);
    let answer = f.until(|u| match u {
        Update::Answer { id: 1, answer, .. } => Some(answer),
        _ => None,
    });
    assert_eq!(answer.await, Answer::Outdated);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_names_new_files_every_time_is_not_asked_for_ever() {
    let mut f = Fixture::new("chase", CodeTrust::Trusted, quick());
    for i in 0..9 {
        std::fs::write(f.tree("w").join(format!("f{i}.rs")), "one").unwrap();
    }
    f.open("w", "old");
    f.ready("w").await;
    assert_eq!(f.ask(1, rename("new")).await, Answer::Outdated);
    f.logged("closed f2.rs", 1).await;
    let log = f.log();
    assert_eq!(log.matches("textDocument/rename").count(), 4);
    let count = |what: &str| log.lines().filter(|l| l.starts_with(what)).count();
    assert_eq!(count("opened f"), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_cannot_pile_up_edits() {
    let mut f = Fixture::new("burst", CodeTrust::Trusted, quick());
    f.open("w", "one");
    f.ready("w").await;
    let all = (Pos::default(), Pos { line: 0, col: 3 });
    f.ask(1, Ask::Actions(all)).await;
    f.ask(2, Ask::Act { list: 1, index: 0 }).await;
    let command = Ask::Command { list: 1, index: 0 };
    f.handle.ask("w", "a.rs", 3, command);
    let mut tokens = Vec::new();
    while tokens.len() < 4 {
        let token = f.until(|u| match u {
            Update::Edit { token, .. } => Some(token),
            _ => None,
        });
        tokens.push(token.await);
    }
    // The other six were refused at once.
    let refused = "reply {\"applied\":false,\"failureReason\":\"Too many edits at once\"}";
    f.logged(refused, 6).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), f.updates.recv())
            .await
            .is_ok_and(|u| !matches!(u, Some(Update::Edit { .. })))
            || f.updates.is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_hears_what_became_of_its_edit_once_that_is_known() {
    for applied in [true, false] {
        let mode = change(&[("a.rs", Value::Null)]);
        let mut f = Fixture::new(&mode, CodeTrust::Trusted, quick());
        f.open("w", "one");
        f.ready("w").await;
        let all = (Pos::default(), Pos { line: 0, col: 3 });
        f.ask(1, Ask::Actions(all)).await;
        f.ask(2, Ask::Act { list: 1, index: 0 }).await;
        let command = Ask::Command { list: 1, index: 0 };
        f.handle.ask("w", "a.rs", 3, command);
        let (token, edit) = f
            .until(|u| match u {
                Update::Edit { token, edit, .. } => Some((token, edit)),
                _ => None,
            })
            .await;
        assert_eq!(edit.unwrap().open[0].path, "a.rs");
        // It answers other questions meanwhile.
        assert_eq!(f.known_text(4).await, "one");
        assert!(!f.log().contains("reply"));
        f.handle.applied("w", token, applied);
        f.known_text(5).await;
        f.known_text(6).await;
        assert!(f.log().contains(&format!("\"applied\":{applied}")));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_command_that_runs_may_edit() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    f.open("w", "one");
    f.ready("w").await;
    let all = (Pos::default(), Pos { line: 0, col: 3 });
    f.ask(1, Ask::Actions(all)).await;
    f.ask(2, Ask::Act { list: 1, index: 0 }).await;
    // The second takes the place of the first, which gets no answer.
    for id in [3, 4] {
        let command = Ask::Command { list: 1, index: 0 };
        f.handle.ask("w", "a.rs", id, command);
    }
    f.until(|u| matches!(u, Update::Answer { id: 4, .. }).then_some(()))
        .await;
    f.handle.change("w", "a.rs", line("PUSH"), 2);
    f.known_text(5).await;
    f.known_text(6).await;
    let log = f.log();
    let last = log.lines().rfind(|l| l.starts_with("reply")).unwrap();
    assert!(last.contains("\"applied\":false"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_is_resolved_and_its_command_may_edit() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    f.open("w", "one");
    f.ready("w").await;
    f.until(|u| matches!(u, Update::Diagnostics { .. }).then_some(()))
        .await;
    let all = (Pos::default(), Pos { line: 0, col: 3 });
    let Answer::Actions(list) = f.ask(1, Ask::Actions(all)).await else {
        panic!()
    };
    assert_eq!(list[0].title, "Fix \"odd\"");
    let got = f.ask(2, Ask::Act { list: 1, index: 0 }).await;
    let Answer::Edit { then, .. } = got else {
        panic!("{got:?}")
    };
    assert_eq!(then, Some((1, 0)));
    f.handle
        .ask("w", "a.rs", 3, Ask::Command { list: 1, index: 0 });
    f.until(|u| matches!(u, Update::Answer { id: 3, .. }).then_some(()))
        .await;
    assert!(f.log().contains("reply {\"applied\":true}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_in_an_untrusted_workspace_until_it_is_allowed() {
    let mut f = Fixture::new("", CodeTrust::Untrusted, quick());
    f.open("w", "one");
    f.state("w", |s| *s == State::Untrusted).await;
    // Asking, typing and coming back do not get around it.
    f.handle.touch("w", "a.rs");
    let hover = f.ask(1, Ask::Hover(Pos::default())).await;
    assert_eq!(hover, Answer::Failed(String::new()));
    f.handle.recheck("w");
    f.handle.restart("w", "rust");
    f.state("w", |s| *s == State::Untrusted).await;
    assert_eq!(f.log(), "", "not even started");
    // The row alone is not enough either: the marker still says no.
    f.db()
        .set_workspace_code_trust("w", CodeTrust::Trusted)
        .unwrap();
    crate::code_trust::write_marker(&f.tree("w")).unwrap();
    f.handle.recheck("w");
    let hover = f.ask(3, Ask::Hover(Pos::default())).await;
    assert_eq!(hover, Answer::Failed(String::new()));
    assert_eq!(f.log(), "");
    crate::code_trust::clear_marker(&f.tree("w")).unwrap();
    f.handle.recheck("w");
    f.ready("w").await;
    assert_eq!(f.known_text(2).await, "one");
    // And back: the running server ends.
    let pid = f.pids("start")[0];
    f.db()
        .set_workspace_code_trust("w", CodeTrust::Untrusted)
        .unwrap();
    f.handle.recheck("w");
    f.state("w", |s| *s == State::Untrusted).await;
    assert!(gone(pid));
}

/// The folder a server works in can be the worktree of another workspace.
#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_inside_a_trusted_one_is_judged_by_itself() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    let outer = f.tree("w");
    let inner = outer.join("inner");
    std::fs::create_dir_all(inner.join(".git")).unwrap();
    for tree in [&outer, &inner] {
        std::fs::write(tree.join("Cargo.toml"), "").unwrap();
    }
    let mut ws = make_workspace("inner", "r", "inner");
    ws.worktree_path = Some(inner.to_string_lossy().into_owned());
    f.db().insert_workspace(&ws).unwrap();
    let trust = |f: &Fixture, trust| {
        f.db().set_workspace_code_trust("inner", trust).unwrap();
    };
    trust(&f, CodeTrust::Untrusted);
    #[cfg(unix)]
    std::os::unix::fs::symlink("inner", outer.join("link")).unwrap();
    let paths = ["inner/a.rs", "link/a.rs"];
    for path in &paths[..if cfg!(unix) { 2 } else { 1 }] {
        f.handle.open(Open {
            workspace: "w".into(),
            worktree: outer.clone(),
            path: path.to_string(),
            text: "one".into(),
            version: 1,
            from: None,
        });
        let s = f.state("w", |s| *s != State::Starting).await;
        assert_eq!(s.state, State::Untrusted, "{path}");
        assert!(s.root.ends_with("inner"), "{:?}", s.root);
    }
    assert_eq!(f.log(), "", "nothing ran");
    // The outer one is not held back.
    f.open("w", "one");
    f.ready("w").await;
    let own = f.pids("start")[0];
    trust(&f, CodeTrust::Trusted);
    f.handle.restart("w", "rust");
    while f.pids("start").len() < 3 {
        f.ready("w").await;
    }
    assert!(gone(own));
    // Taking the inner one away ends its server, and that alone.
    let pids = f.pids("start")[1..].to_vec();
    crate::code_trust::write_marker(&inner).unwrap();
    f.state("w", |s| *s == State::Idle).await;
    let runs = |pid: &&u32| crate::process_tree::ProcessId::of(**pid).is_running();
    assert_eq!(pids.iter().filter(runs).count(), 1);
}

/// The gate is read while the list of servers is locked, and putting a lost
/// marker back ends servers.
#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_that_turns_untrusted_at_the_last_moment_stops_the_start() {
    let f = Fixture::new("", CodeTrust::Untrusted, quick());
    let (db, tree) = (f.dir.path().join("test.db"), f.tree("w"));
    let found = detect::Found {
        program: std::env::current_exe().unwrap(),
        args: Vec::new(),
    };
    let permit = f.shared.take(0, "w", &mpsc::unbounded_channel().0).await;
    let start = tokio::task::spawn_blocking(move || {
        let place = (tree.as_path(), tree.as_path());
        let env = ResolvedEnv::default();
        let gate = || process::may_start(&db, "w", place, Some(&env));
        process::Process::start(0, &found, place, (Vec::new(), permit), &env, gate).err()
    });
    let refused = tokio::time::timeout(Duration::from_secs(10), start).await;
    let refused = refused.expect("it waits for itself").unwrap();
    assert_eq!(refused, Some(process::Refused::Untrusted));
}

/// Starting again by itself is no use of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_nobody_uses_is_not_started_again_for_ever() {
    // It dies after 0.3 s, is started again 2 s later, dies again, and is not
    // wanted any more before the next time, which is 8 s later.
    let limits = Limits {
        idle: Duration::from_secs(8),
        backoff: Duration::from_secs(2),
        ..quick()
    };
    let mut f = Fixture::new("dies", CodeTrust::Trusted, limits);
    f.open("w", "one");
    f.ready("w").await;
    let end = |s: &State| matches!(s, State::Idle | State::Failed(_));
    assert_eq!(f.state("w", end).await.state, State::Idle);
    assert_eq!(f.pids("start").len(), 2);
    f.handle.touch("w", "a.rs");
    f.ready("w").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_goes_soon_when_the_user_looks_elsewhere() {
    let limits = Limits {
        unused: Duration::from_millis(200),
        ..quick()
    };
    let mut f = Fixture::new("", CodeTrust::Trusted, limits);
    f.open("w", "one");
    f.ready("w").await;
    f.handle.shown(Some("w"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(f.known_text(1).await, "one");
    f.handle.shown(Some("v"));
    f.state("w", |s| *s == State::Idle).await;
    // It is back with the user.
    f.handle.shown(Some("w"));
    f.handle.touch("w", "a.rs");
    f.ready("w").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(f.pids("start").len(), 2);
    assert_eq!(f.known_text(2).await, "one");
}

/// Going to and fro between two others is no use of this one.
#[tokio::test(flavor = "multi_thread")]
async fn looking_at_other_workspaces_does_not_keep_a_server() {
    let limits = Limits {
        unused: Duration::from_millis(400),
        ..quick()
    };
    let mut f = Fixture::new("", CodeTrust::Trusted, limits);
    f.open("w", "one");
    f.ready("w").await;
    let handle = f.handle.clone();
    let other = tokio::spawn(async move {
        for ws in ["v", "u"].into_iter().cycle().take(400) {
            handle.shown(Some(ws));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let idle = f.state("w", |s| *s == State::Idle);
    let idle = tokio::time::timeout(Duration::from_secs(10), idle).await;
    other.abort();
    assert!(idle.is_ok(), "it stays as long as the user looks around");
}

/// They hold 100 each, and may hold 150 together, then 50.
#[tokio::test(flavor = "multi_thread")]
async fn servers_nobody_sees_go_when_memory_runs_short() {
    static EACH: AtomicU64 = AtomicU64::new(0);
    let limits = |memory| Limits {
        memory,
        sample: Duration::from_millis(100),
        measure: |pids| vec![EACH.load(Ordering::Relaxed); pids.len()],
        ..quick()
    };
    let mut f = Fixture::new("", CodeTrust::Trusted, limits(150));
    f.handle.shown(Some("w"));
    for ws in ["w", "v"] {
        f.open(ws, "one");
        f.ready(ws).await;
    }
    // `w` was used longer ago, but it is on screen.
    EACH.store(100, Ordering::Relaxed);
    f.state("v", |s| *s == State::Idle).await;
    let pids = f.pids("start");
    assert!(gone(pids[1]));
    tokio::time::sleep(Duration::from_millis(400)).await;
    let runs = |pid| crate::process_tree::ProcessId::of(pid).is_running();
    assert!(runs(pids[0]));
    assert_eq!(f.known_text(1).await, "one");

    let mut f = Fixture::new("", CodeTrust::Trusted, limits(50));
    f.handle.shown(Some("w"));
    f.open("w", "one");
    f.ready("w").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(f.known_text(1).await, "one");
    // Settings, and back.
    f.handle.shown(None);
    tokio::time::sleep(Duration::from_millis(400)).await;
    f.handle.shown(Some("w"));
    assert_eq!(f.known_text(2).await, "one");
    assert_eq!(f.pids("start").len(), 1, "never the one on screen");
}

/// The thread that starts a process can't be stopped. It counts until it ends,
/// and starts nothing when nobody waits for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_was_given_up_keeps_its_place_until_it_is_over() {
    let limits = Limits {
        servers: 1,
        ..quick()
    };
    let mut f = Fixture::new("", CodeTrust::Trusted, limits);
    let lock = tokio::task::spawn_blocking(|| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (locked, is_locked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _all = process::running();
            locked.send(()).unwrap();
            let _ = rx.recv_timeout(Duration::from_secs(10));
        });
        is_locked.recv().unwrap();
        tx
    });
    let lock = lock.await.unwrap();
    f.open("w", "one");
    while f.shared.waiting().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Into the thread that waits for the lock.
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.open("v", "one");
    f.state("w", |s| *s == State::Idle).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.shared.waiting(), ["w"]);
    drop(lock);
    f.ready("v").await;
    assert_eq!(f.pids("start").len(), 1, "{}", f.log());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_crash_leaves_no_helpers_behind() {
    let mut f = Fixture::new("child", CodeTrust::Trusted, quick());
    f.open("w", "one CRASH");
    f.ready("w").await;
    let child = f.pids("child")[0];
    f.handle.ask("w", "a.rs", 1, Ask::Hover(Pos::default()));
    f.state("w", |s| *s != State::Ready).await;
    assert!(gone(child));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sleep_and_the_marker_end_the_server_with_its_helpers() {
    use crate::ops::{NoopHooks, workspace_sleep::set_sleeping};
    let mut f = Fixture::new("child", CodeTrust::Trusted, quick());
    for (round, way) in ["sleep", "marker", "quit"].into_iter().enumerate() {
        f.open("w", "one");
        f.ready("w").await;
        let (server, child) = (f.pids("start")[round], f.pids("child")[round]);
        let link = f.dir.path().join(format!("link{round}"));
        std::os::unix::fs::symlink(f.tree("w"), &link).unwrap();
        match way {
            "sleep" => assert!(set_sleeping(&f.db(), &NoopHooks, "w", true).unwrap()),
            // Whichever way the folder is named.
            "marker" => crate::code_trust::write_marker(&link).unwrap(),
            _ => f.handle.shutdown().await,
        }
        assert!(gone(server) && gone(child), "{way}");
        if way == "quit" {
            return;
        }
        // No crash, and it stays down until the workspace may run again.
        f.state("w", |s| *s == State::Idle).await;
        f.open("w", "one");
        let hover = f.ask(99, Ask::Hover(Pos::default())).await;
        assert_eq!(hover, Answer::Failed(String::new()));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(f.pids("start").len(), round + 1);
        set_sleeping(&f.db(), &NoopHooks, "w", false).unwrap();
        crate::code_trust::clear_marker(&f.tree("w")).unwrap();
    }
}

/// Another window can't check a fork's files out under a running server, and
/// closing the gate here is enough to let go of them.
#[tokio::test(flavor = "multi_thread")]
async fn the_files_stay_until_the_server_has_ended() {
    use crate::code_trust::in_use::replacing;
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    let (db, tree) = (f.dir.path().join("test.db"), f.tree("w"));
    f.open("w", "one");
    f.ready("w").await;
    assert!(replacing(&db, &tree).await.is_err());
    crate::code_trust::write_marker(&tree).unwrap();
    // A busy machine takes a moment to end it.
    let mut alone = replacing(&db, &tree).await;
    for _ in 0..50 {
        if alone.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
            alone = replacing(&db, &tree).await;
        }
    }
    // While they are replaced, nothing starts.
    crate::code_trust::clear_marker(&tree).unwrap();
    f.handle.recheck("w");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.pids("start").len(), 1);
    drop(alone.unwrap());
    f.ready("w").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_restarts_with_the_text_and_repeated_ones_end_it() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    f.open("w", "one CRASH");
    for round in 1..=3 {
        f.ready("w").await;
        assert_eq!(f.pids("start").len(), round);
        f.handle.ask("w", "a.rs", 1, Ask::Hover(Pos::default()));
    }
    let end = f.state("w", |s| matches!(s, State::Failed(_))).await;
    assert_eq!(end.state, State::Failed("thread main panicked".into()));
    f.handle.touch("w", "a.rs");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.pids("start").len(), 3);
    let calm = Splice {
        start: 0,
        old_len: 1,
        lines: vec!["calm".into()],
    };
    f.handle.change("w", "a.rs", calm, 2);
    f.handle.restart("w", "rust");
    f.ready("w").await;
    assert_eq!(f.known_text(2).await, "calm");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_cannot_start_says_why_once() {
    let mut f = Fixture::new("fail", CodeTrust::Trusted, quick());
    f.open("w", "one");
    let end = f.state("w", |s| matches!(s, State::Failed(_))).await;
    assert_eq!(end.state, State::Failed("error: no toolchain".into()));
    f.handle.touch("w", "a.rs");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.pids("start").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_question_cancels_the_older_one() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    f.open("w", "HANG");
    f.ready("w").await;
    f.handle.ask("w", "a.rs", 1, Ask::Hover(Pos::default()));
    let calm = Splice {
        start: 0,
        old_len: 1,
        lines: vec!["calm".into()],
    };
    f.handle.change("w", "a.rs", calm, 2);
    assert_eq!(f.known_text(2).await, "calm");
    f.logged("$/cancelRequest", 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_and_surplus_servers_stop_and_come_back() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    for ws in ["w", "v"] {
        f.open(ws, "one");
        f.ready(ws).await;
    }
    // Two at most: the first one makes room.
    f.open("u", "one");
    f.state("w", |s| *s == State::Idle).await;
    f.ready("u").await;
    let pids = f.pids("start");
    assert!(gone(pids[0]) && pids.len() == 3);
    f.handle.touch("w", "a.rs");
    f.ready("w").await;
    assert_eq!(f.known_text(1).await, "one");
    f.handle.shutdown().await;

    // The next one starts when there is room, not when there will be.
    let mut f = Fixture::new("slow", CodeTrust::Trusted, quick());
    for ws in ["w", "v", "u"] {
        f.open(ws, "one");
        f.ready(ws).await;
    }
    let log = f.log();
    let at = |what: &str| log.lines().position(|l| l == what);
    let third = format!("start {}", f.pids("start")[2]);
    assert!(at("exit").unwrap() < at(&third).unwrap(), "{log}");
    f.handle.shutdown().await;

    let mut f = Fixture::new(
        "",
        CodeTrust::Trusted,
        Limits {
            idle: Duration::from_millis(300),
            ..quick()
        },
    );
    f.open("w", "one");
    f.ready("w").await;
    f.state("w", |s| *s == State::Idle).await;
    assert!(gone(f.pids("start")[0]));
    f.handle.touch("w", "a.rs");
    f.ready("w").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_can_turn_it_off_and_a_missing_server_is_said() {
    let mut f = Fixture::new("", CodeTrust::Trusted, quick());
    let mut config = fake::config();
    config.servers.get_mut("rust").unwrap().command = "no-such-server-anywhere".into();
    f.handle.configure(config.clone());
    f.open("w", "one");
    f.state("w", |s| *s == State::NotFound).await;
    config.enabled = false;
    f.handle.configure(config);
    f.open("w", "one");
    let hover = f.ask(1, Ask::Hover(Pos::default())).await;
    assert_eq!(hover, Answer::Failed(String::new()));
    assert_eq!(f.log(), "");
}

/// `cargo test -p claudette --lib real_servers -- --ignored --nocapture` with
/// the servers on `PATH`. Those that are missing are skipped.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs language servers"]
async fn real_servers() {
    // File, text, where to complete, what must be offered, what defines it.
    let projects: [(&str, &str, &str, &str, &str, usize); 4] = [
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            "src/lib.rs",
            "pub struct Crab { pub claws: u8 }\npub fn f(c: Crab) -> u8 {\n    let n: &str = 1;\n    c.\n}\n",
            "claws",
            6,
        ),
        (
            "package.json",
            "{}",
            "a.ts",
            "interface Crab { claws: number }\nexport function f(c: Crab) {\n  const n: string = 1;\n  c.\n}\n",
            "claws",
            4,
        ),
        (
            "pyproject.toml",
            "",
            "a.py",
            "class Crab:\n    claws = 1\ndef f(c: Crab):\n    n: str = 1; c.\n",
            "claws",
            18,
        ),
        (
            "go.mod",
            "module x\n\ngo 1.21\n",
            "a.go",
            "package x\ntype Crab struct{ Claws int }\nfunc f(c Crab) {\n\tvar n string = 1; c.\n}\n",
            "Claws",
            21,
        ),
    ];
    for (marker, manifest, path, text, field, col) in projects {
        let mut f = Fixture::new("", CodeTrust::Trusted, quick());
        f.handle.configure(Config::default());
        let tree = f.tree("w");
        std::fs::create_dir_all(tree.join(path).parent().unwrap()).unwrap();
        std::fs::write(tree.join(marker), manifest).unwrap();
        std::fs::write(tree.join(path), text).unwrap();
        let began = Instant::now();
        f.handle.open(Open {
            workspace: "w".into(),
            worktree: tree,
            path: path.into(),
            text: text.into(),
            version: 1,
            from: None,
        });
        let settled = |s: &State| !matches!(s, State::Starting | State::Idle);
        let status = f.state("w", settled).await;
        println!(
            "{path}: {:?} {:?} after {:?}",
            status.state,
            status.program,
            began.elapsed()
        );
        if status.state != State::Ready {
            continue;
        }
        println!("  {:?}", status.features);
        let at = Pos { line: 3, col };
        let mut id = 0;
        let items = loop {
            id += 1;
            let ask = Ask::Complete {
                at,
                trigger: Some('.'),
                again: false,
            };
            f.handle.ask("w", path, id, ask);
            let answer = f.until(|u| match u {
                Update::Answer { id: i, answer, .. } if i == id => Some(answer),
                _ => None,
            });
            if let Answer::Items(items, _) = answer.await
                && items.iter().any(|i| i.label == field)
            {
                break items;
            }
            assert!(began.elapsed() < Duration::from_secs(60), "{path}");
            tokio::time::sleep(Duration::from_millis(300)).await;
        };
        println!("  {} items after {:?}", items.len(), began.elapsed());
        println!("  {:?}", items.iter().find(|i| i.label == field));
        let name = Pos {
            line: 3,
            col: col - 2,
        };
        for ask in [
            Ask::Definition(name),
            Ask::References(name),
            Ask::Hover(name),
            Ask::Rename {
                at: name,
                name: "crab".into(),
            },
            Ask::Actions((Pos { line: 2, col: 0 }, at)),
            Ask::Format {
                width: 4,
                spaces: true,
            },
        ] {
            id += 1;
            f.handle.ask("w", path, id, ask.clone());
            let answer = f.until(|u| match u {
                Update::Answer { id: i, answer, .. } if i == id => Some(answer),
                _ => None,
            });
            println!("  {ask:?} -> {:?}", answer.await);
        }
        f.handle.open(Open {
            workspace: "w".into(),
            worktree: f.tree("w"),
            path: path.into(),
            text: text.into(),
            version: 2,
            from: None,
        });
        let found = f.until(|u| match u {
            Update::Diagnostics { list, .. } if !list.is_empty() => Some(list),
            _ => None,
        });
        println!("  {:?}", found.await);
        f.handle.shutdown().await;
    }
}

/// An agent adds lines to a file that the server has read, and the user renames
/// what is used there. Run it like [`real_servers`].
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs language servers"]
async fn real_servers_after_an_edit_from_outside() {
    // Manifest, the open file, the name in it, the closed file, new lines.
    let cargo = "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let projects = [
        (
            ("Cargo.toml", cargo),
            (
                "src/lib.rs",
                "mod b;\nmod c;\npub fn price(x: u8) -> u8 { x }\n",
            ),
            Pos { line: 2, col: 8 },
            ("src/b.rs", "pub fn t() -> u8 { crate::price(1) }\n"),
            "// one\n// two\n",
        ),
        (
            ("tsconfig.json", "{}"),
            ("a.ts", "export function price(x: number) { return x; }\n"),
            Pos { line: 0, col: 17 },
            (
                "b.ts",
                "\u{feff}import { price } from './a'; price(1);\nprice(2);\n",
            ),
            "",
        ),
        (
            ("go.mod", "module x\n\ngo 1.21\n"),
            ("a.go", "package x\n\nfunc price(x int) int { return x }\n"),
            Pos { line: 2, col: 6 },
            ("b.go", "package x\n\nfunc T() int { return price(1) }\n"),
            "// one\n// two\n",
        ),
        (
            ("pyproject.toml", ""),
            ("a.py", "def price(x):\n    return x\n"),
            Pos { line: 0, col: 5 },
            ("b.py", "from a import price\n\nprint(price(1))\n"),
            "import os\nimport sys\n",
        ),
    ];
    for (manifest, (path, text), at, (other, used), lines) in projects {
        let mut f = Fixture::new("", CodeTrust::Trusted, quick());
        f.handle.configure(Config::default());
        let tree = f.tree("w");
        std::fs::create_dir_all(tree.join(path).parent().unwrap()).unwrap();
        for (name, text) in [manifest, (path, text), (other, used)] {
            std::fs::write(tree.join(name), text).unwrap();
        }
        git_init(&tree);
        f.handle.open(Open {
            workspace: "w".into(),
            worktree: tree.clone(),
            path: path.into(),
            text: text.into(),
            version: 1,
            from: None,
        });
        let settled = |s: &State| !matches!(s, State::Starting | State::Idle);
        let status = f.state("w", settled).await;
        println!("{path}: {:?} {:?}", status.state, status.program);
        if status.state != State::Ready {
            continue;
        }
        let mut id = 0;
        let mut ask = async |f: &mut Fixture, ask: Ask| {
            id += 1;
            f.handle.ask("w", path, id, ask);
            f.until(|u| match u {
                Update::Answer { id: i, answer, .. } if i == id => Some(answer),
                _ => None,
            })
            .await
        };
        for _ in 0..60 {
            let found = ask(&mut f, Ask::References(at)).await;
            if matches!(found, Answer::References(all) if all.iter().any(|l| l.path == other)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let now = format!("{lines}{used}");
        let new = other.replace("b.", "c.");
        let copy = now.replace("func T", "func U");
        for fresh in [false, true] {
            std::fs::write(tree.join(other), &now).unwrap();
            // Without a word from the app, also about a file that the server
            // has never seen.
            if fresh {
                std::fs::write(tree.join(&new), &copy).unwrap();
            }
            let (name, began) = ("cost".into(), Instant::now());
            let Answer::Edit { edit, .. } = ask(&mut f, Ask::Rename { at, name }).await else {
                panic!("{path}")
            };
            println!("  {} files in {:?}", edit.closed.len(), began.elapsed());
            f.write(edit).unwrap();
            let read = |path: &str| std::fs::read_to_string(tree.join(path)).unwrap_or_default();
            assert_eq!(read(other), now.replace("price", "cost"));
            assert!(!fresh || read(&new) == copy.replace("price", "cost"));
        }
        f.handle.shutdown().await;
    }
}
