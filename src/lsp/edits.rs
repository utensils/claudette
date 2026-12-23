//! Turning what a server says about files into something to show or apply.
//! Only files inside the worktree are ever changed, by [`super::commit`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::Value;

use super::commit::Change;
use super::text::{self, Encoding, Pos, Span, Text, TextEdit};
use super::types;

/// Files longer than this are not looked into.
const MOST_BYTES: usize = 5 * 1024 * 1024;
/// Places in one list.
const MOST_PLACES: usize = 2_000;

/// A place in some file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Relative to the worktree with `/`, or absolute when outside.
    pub path: String,
    pub span: (Pos, Pos),
    /// The line it is on.
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceEdit {
    pub open: Vec<OpenEdit>,
    pub closed: Vec<ClosedEdit>,
}

/// Edits to a file that is open in the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenEdit {
    pub path: String,
    /// The version the edits are for.
    pub version: u64,
    pub edits: Vec<TextEdit>,
}

/// A change to a file that the server has open with the text on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedEdit {
    pub path: String,
    before: String,
    after: String,
    /// The same change, for an editor that has the file open with this text.
    pub edits: Vec<TextEdit>,
}

/// When a file changed last, and when it was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub changed: SystemTime,
    pub made: Option<SystemTime>,
    /// Its number and size: the clock of a file system stands still for some
    /// milliseconds, in which a file can change twice.
    which: (u64, u64),
}

impl Stamp {
    /// `None`: there is no such file.
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        // Whoever writes a file can give it any other time, also a later one.
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            let (s, ns) = (meta.ctime().max(0) as u64, meta.ctime_nsec() as u32);
            SystemTime::UNIX_EPOCH + std::time::Duration::new(s, ns)
        };
        #[cfg(unix)]
        let number = std::os::unix::fs::MetadataExt::ino(&meta);
        #[cfg(not(unix))]
        let (changed, number) = (meta.modified().ok()?, 0);
        Some(Self {
            changed,
            made: meta.created().ok(),
            which: (number, meta.len()),
        })
    }
}

impl ClosedEdit {
    pub fn before(&self) -> &str {
        &self.before
    }

    pub fn change(self) -> Change {
        Change::new(self.path, self.before, self.after)
    }
}

/// Why an edit cannot be carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// It is for a text that is gone.
    Outdated,
    Other(String),
}

/// The versions of the texts a question was about.
pub type Seen = HashMap<String, u64>;

/// Some editors on Windows start a file with it. Servers do not count it.
const MARK: char = '\u{feff}';

fn split_mark(text: &str) -> (&str, usize) {
    text.strip_prefix(MARK).map_or((text, 0), |text| (text, 1))
}

/// A place as the editor counts, which shows the mark as a character.
fn past_mark((mut a, mut b): Span, mark: usize) -> Span {
    for p in [&mut a, &mut b] {
        if p.line == 0 {
            p.col += mark;
        }
    }
    (a, b)
}

impl WorkspaceEdit {
    pub fn is_empty(&self) -> bool {
        self.open.is_empty() && self.closed.is_empty()
    }
}

/// The path without Windows' `\\?\` prefix, which servers do not write.
pub fn simple(path: PathBuf) -> PathBuf {
    match path.to_str().map(crate::path::strip_verbatim_prefix) {
        Some(short) if cfg!(windows) => PathBuf::from(short),
        _ => path,
    }
}

pub fn uri(worktree: &Path, path: &str) -> String {
    let url = url::Url::from_file_path(worktree.join(path));
    url.map(String::from).unwrap_or_default()
}

/// The path of a `file:` uri: relative with `/` inside the worktree.
pub fn path_of(worktree: &Path, uri: &str) -> Option<String> {
    let path = url::Url::parse(uri).ok()?.to_file_path().ok()?;
    let mut parts = path.components();
    // Windows drives and folders differ in case only.
    let same = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| {
        a == b || cfg!(windows) && a.eq_ignore_ascii_case(b)
    };
    let inside = worktree.components().all(|w| {
        let part = parts.next();
        part.is_some_and(|p| same(p.as_os_str(), w.as_os_str()))
    });
    if !inside {
        return path.to_str().map(str::to_owned);
    }
    let parts: Option<Vec<&str>> = parts.map(|p| p.as_os_str().to_str()).collect();
    parts.map(|p| p.join("/"))
}

/// A text that a server has open.
#[derive(Debug, Clone)]
pub struct Known {
    /// No other text ever has it, see [`text::next_version`].
    pub version: u64,
    pub text: Arc<Text>,
    /// Of a file that only the server has open: what is on disk.
    pub disk: Option<Disk>,
}

#[derive(Debug, Clone)]
pub struct Disk {
    whole: Arc<str>,
    newline: &'static str,
    /// 1 if it starts with [`MARK`].
    mark: usize,
    /// From before it was read.
    stamp: Option<Stamp>,
}

impl Known {
    pub async fn read(worktree: &Path, path: &str, encoding: Encoding) -> Option<Self> {
        let place = worktree.join(path);
        let at = place.clone();
        let stamp = tokio::task::spawn_blocking(move || Stamp::of(&at));
        let stamp = stamp.await.ok()?;
        let whole = read(place).await?;
        let (body, mark) = split_mark(&whole);
        let (text, newline) = Text::of_file(body, encoding);
        Some(Self {
            version: text::next_version(),
            text: Arc::new(text),
            disk: Some(Disk {
                whole: whole.into(),
                newline,
                mark,
                stamp,
            }),
        })
    }

    /// Whether the file on disk is the one that was read.
    pub fn is_still(&self, stamp: Option<Stamp>) -> bool {
        self.disk.as_ref().is_none_or(|d| d.stamp == stamp)
    }

    pub fn size(&self) -> usize {
        self.disk.as_ref().map_or(0, |d| d.whole.len())
    }
}

async fn read(path: PathBuf) -> Option<String> {
    let meta = tokio::fs::metadata(&path).await.ok()?;
    if !meta.is_file() || meta.len() > MOST_BYTES as u64 {
        return None;
    }
    String::from_utf8(tokio::fs::read(&path).await.ok()?).ok()
}

/// The open files a server's answer may speak of.
pub type Open = HashMap<String, Known>;

pub async fn locations(
    worktree: PathBuf,
    encoding: Encoding,
    open: Open,
    found: Vec<(String, Value)>,
) -> Vec<Location> {
    let mut texts: HashMap<String, Option<(Arc<Text>, usize)>> = HashMap::new();
    let mut out: Vec<Location> = Vec::new();
    for (uri, range) in found.into_iter().take(MOST_PLACES) {
        let Some(path) = path_of(&worktree, &uri) else {
            continue;
        };
        if !texts.contains_key(&path) {
            let text = match open.get(&path) {
                Some(known) => Some((known.text.clone(), 0)),
                None => read(worktree.join(&path)).await.map(|t| {
                    let (text, mark) = split_mark(&t);
                    (Arc::new(Text::new(text, encoding)), mark)
                }),
            };
            texts.insert(path.clone(), text);
        }
        let Some(Some((text, mark))) = texts.get(&path) else {
            continue;
        };
        if let Some(span) = text.span(&range) {
            let line = text.lines.get(span.0.line).map_or("", String::as_str);
            let place = Location {
                line: line.trim().chars().take(200).collect(),
                path,
                span: past_mark(span, *mark),
            };
            if !out.contains(&place) {
                out.push(place);
            }
        }
    }
    out
}

/// Two changes to the same text: which one is meant is anybody's guess.
fn overlap(edits: &[TextEdit]) -> bool {
    let mut spans: Vec<_> = edits.iter().map(|e| e.span).collect();
    spans.sort_unstable();
    spans.windows(2).any(|w| w[1].0 < w[0].1)
}

/// What a server wants to change in one file of the worktree.
#[derive(Debug, Clone)]
pub struct Target {
    pub path: String,
    /// Of the text it means, if it says so.
    version: Option<u64>,
    edits: Vec<Value>,
}

/// The files of a workspace edit, each once.
pub fn targets(worktree: &Path, edit: &Value) -> Result<Vec<Target>, Trouble> {
    let other = |why: &str| Trouble::Other(why.to_owned());
    let all = types::document_edits(edit)
        .ok_or_else(|| other("The server wants to move or delete files"))?;
    let mut files: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Target> = Vec::new();
    for file in all {
        let path = path_of(worktree, &file.uri)
            .ok_or_else(|| other("The server wants to change what is no file"))?;
        if Path::new(&path).is_absolute() {
            return Err(Trouble::Other(format!("{path} is outside the workspace")));
        }
        if let Some(&i) = files.get(&path) {
            let known = &mut out[i];
            if known.version.is_some() && file.version.is_some() && known.version != file.version {
                return Err(Trouble::Outdated);
            }
            known.version = known.version.or(file.version);
            known.edits.extend(file.edits);
            continue;
        }
        files.insert(path.clone(), out.len());
        out.push(Target {
            path,
            version: file.version,
            edits: file.edits,
        });
    }
    Ok(out)
}

/// Make the edit of `targets`, which answer a question about the texts in
/// `seen`. `open`: the texts as they are now. `Err`: it cannot be carried out
/// as a whole.
pub fn collect(targets: Vec<Target>, open: &Open, seen: &Seen) -> Result<WorkspaceEdit, Trouble> {
    let mut out = WorkspaceEdit::default();
    for Target {
        path,
        version,
        edits,
    } in targets
    {
        let known = open.get(&path).ok_or(Trouble::Outdated)?;
        // The server knows best which text it means.
        if version.or(seen.get(&path).copied()) != Some(known.version) {
            return Err(Trouble::Outdated);
        }
        let unreadable = || Trouble::Other(format!("Could not read the change to {path}"));
        let edits: Option<Vec<TextEdit>> = edits.iter().map(|e| known.text.edit(e)).collect();
        let mut edits = edits.ok_or_else(unreadable)?;
        edits.dedup_by(|a, b| a == b && a.span.0 != a.span.1);
        if overlap(&edits) {
            return Err(unreadable());
        }
        let Some(disk) = &known.disk else {
            out.open.push(OpenEdit {
                version: known.version,
                edits,
                path,
            });
            continue;
        };
        let mut after = String::new();
        if disk.mark > 0 {
            after.push(MARK);
        }
        after.push_str(&known.text.edited(edits.clone(), disk.newline));
        for e in &mut edits {
            e.span = past_mark(e.span, disk.mark);
        }
        if *after != *disk.whole {
            out.closed.push(ClosedEdit {
                path,
                before: disk.whole.to_string(),
                after,
                edits,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::commit::{commit, undo};
    use super::*;
    use serde_json::json;

    fn edit(line: usize, a: usize, b: usize, text: &str) -> Value {
        json!({
            "range": {
                "start": { "line": line, "character": a },
                "end": { "line": line, "character": b },
            },
            "newText": text,
        })
    }

    fn seen(versions: &[(&str, u64)]) -> Seen {
        let one = |v: &(&str, u64)| (v.0.to_owned(), v.1);
        versions.iter().map(one).collect()
    }

    fn known(version: u64, text: &str) -> Known {
        Known {
            version,
            text: Arc::new(Text::new(text, Encoding::Utf16)),
            disk: None,
        }
    }

    /// The edit, with `lent` read from disk, and `open` in the editor.
    async fn go(
        root: &Path,
        mut open: Open,
        lent: &[&str],
        mut seen: Seen,
        edit: Value,
    ) -> Result<WorkspaceEdit, Trouble> {
        for path in lent {
            let known = Known::read(root, path, Encoding::Utf16).await.unwrap();
            seen.insert(path.to_string(), known.version);
            open.insert(path.to_string(), known);
        }
        collect(targets(root, &edit)?, &open, &seen)
    }

    fn changes(edit: WorkspaceEdit) -> Vec<Change> {
        edit.closed.into_iter().map(ClosedEdit::change).collect()
    }

    /// The clock of a file system is coarse: many of these are made in one tick.
    #[cfg(unix)]
    #[test]
    fn a_file_that_was_replaced_has_another_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let (file, new) = (dir.path().join("a"), dir.path().join("new"));
        std::fs::write(&file, "one").unwrap();
        for _ in 0..200 {
            let before = Stamp::of(&file);
            std::fs::write(&new, "two").unwrap();
            std::fs::rename(&new, &file).unwrap();
            assert_ne!(Stamp::of(&file), before);
        }
    }

    #[test]
    fn paths_survive_the_way_through_a_uri() {
        let dir = tempfile::tempdir().unwrap();
        let root = simple(dir.path().canonicalize().unwrap());
        for path in ["src/a b#é%.rs", "x.ts"] {
            assert_eq!(path_of(&root, &uri(&root, path)).as_deref(), Some(path));
        }
        let outside = root.parent().unwrap().join("other.rs");
        let link = uri(&root, outside.to_str().unwrap());
        assert_eq!(path_of(&root, &link).as_deref(), outside.to_str());
        assert_eq!(path_of(&root, "jdt://contents/A.class"), None);
    }

    #[tokio::test]
    async fn an_edit_is_split_between_open_and_closed_files_and_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = simple(dir.path().canonicalize().unwrap());
        std::fs::write(root.join("b.txt"), "🦀one\r\ntwo\r\n").unwrap();
        let open = Open::from([("a.txt".to_owned(), known(7, "one"))]);
        let change = json!({ "changes": {
            uri(&root, "a.txt"): [edit(0, 0, 3, "uno")],
            uri(&root, "b.txt"): [edit(0, 2, 5, "uno\ndos")],
        }});
        let got = go(&root, open, &["b.txt"], seen(&[("a.txt", 7)]), change);
        let got = got.await.unwrap();
        assert_eq!(
            (got.open[0].path.as_str(), got.open[0].version),
            ("a.txt", 7)
        );
        let all = changes(got);
        let done = commit(&root, &all, &[]).unwrap();
        assert_eq!(done[0].path, "b.txt");
        let now = std::fs::read_to_string(root.join("b.txt")).unwrap();
        assert_eq!(now, "🦀uno\r\ndos\r\ntwo\r\n");
        // The file is another one by now.
        assert!(commit(&root, &all, &[]).is_err());
        undo(&root, &done).unwrap();
        let now = std::fs::read_to_string(root.join("b.txt")).unwrap();
        assert_eq!(now, "🦀one\r\ntwo\r\n");
    }

    #[tokio::test]
    async fn an_edit_for_another_text_is_refused_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        let root = simple(dir.path().canonicalize().unwrap());
        std::fs::write(root.join("b.txt"), "one\r\ntwo\nthree").unwrap();
        let open = || Open::from([("a.txt".to_owned(), known(7, "one"))]);
        let b = ["b.txt"];
        let both = json!({ "changes": {
            uri(&root, "a.txt"): [edit(0, 0, 3, "uno")],
            uri(&root, "b.txt"): [edit(1, 0, 3, "dos")],
        }});
        let old = || seen(&[("a.txt", 7)]);
        let got = go(&root, open(), &b, old(), both.clone()).await.unwrap();
        // Lines that are not changed keep their own breaks.
        assert_eq!(got.closed[0].after, "one\r\ndos\nthree");
        let outdated = Err(Trouble::Outdated);
        // Changed, opened or closed since the question, or never lent.
        for (open, lent, seen) in [
            (open(), &b[..], seen(&[("a.txt", 6)])),
            (open(), &b, seen(&[])),
            (Open::new(), &b, old()),
            (open(), &[], old()),
        ] {
            let got = go(&root, open, lent, seen, both.clone()).await;
            assert_eq!(got, outdated);
        }
        // The server knows better than we do which text it means, unless it
        // says 0 for all of them.
        for (version, fits) in [
            (json!(7), true),
            (json!(8), false),
            (json!(0), false),
            (Value::Null, false),
        ] {
            let file = json!({ "uri": uri(&root, "a.txt"), "version": version });
            let one = json!({ "textDocument": file, "edits": [edit(0, 0, 1, "x")] });
            let all = json!({ "documentChanges": [one] });
            let got = go(&root, open(), &[], seen(&[("a.txt", 6)]), all.clone()).await;
            assert_eq!(got.is_ok(), fits, "{version}");
            let got = go(&root, open(), &[], old(), all).await;
            assert_eq!(got.is_ok(), version != 8, "{version}");
        }
        let twice = json!({ "changes": {
            uri(&root, "a.txt"): [edit(0, 0, 3, "uno"), edit(0, 2, 3, "dos")],
        }});
        assert!(matches!(
            go(&root, open(), &[], old(), twice).await,
            Err(Trouble::Other(_))
        ));
    }

    #[tokio::test]
    async fn a_byte_order_mark_is_no_part_of_the_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = simple(dir.path().canonicalize().unwrap());
        std::fs::write(root.join("b.ts"), "\u{feff}one one\none").unwrap();
        let file = uri(&root, "b.ts");
        let change = json!({ "changes": { file.clone(): [
            edit(0, 0, 3, "uno"), edit(1, 0, 3, "uno"),
        ] } });
        let got = go(&root, Open::new(), &["b.ts"], seen(&[]), change);
        let got = got.await.unwrap();
        // The editor shows the mark, so for a tab the places are one further.
        let from: Vec<_> = got.closed[0].edits.iter().map(|e| e.span.0).collect();
        assert_eq!(from, [Pos { line: 0, col: 1 }, Pos { line: 1, col: 0 }]);
        commit(&root, &changes(got), &[]).unwrap();
        let now = std::fs::read_to_string(root.join("b.ts")).unwrap();
        assert_eq!(now, "\u{feff}uno one\nuno");
        let range = edit(0, 4, 7, "")["range"].clone();
        let found = vec![(file, range)];
        let at = locations(root, Encoding::Utf16, Open::new(), found).await;
        assert_eq!((at[0].span.0.col, at[0].line.as_str()), (5, "uno one"));
    }

    #[tokio::test]
    async fn nothing_outside_the_worktree_is_changed() {
        let dir = tempfile::tempdir().unwrap();
        let base = simple(dir.path().canonicalize().unwrap());
        let root = base.join("tree");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(base.join("secret"), "one").unwrap();
        let bad = |link: String| json!({ "changes": { link: [edit(0, 0, 3, "bad")] } });
        assert!(targets(&root, &bad(uri(&base, "secret"))).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../secret", root.join("link")).unwrap();
            let change = bad(uri(&root, "link"));
            let got = go(&root, Open::new(), &["link"], seen(&[]), change).await;
            assert!(commit(&root, &changes(got.unwrap()), &[]).is_err());
        }
        assert_eq!(std::fs::read_to_string(base.join("secret")).unwrap(), "one");
    }
}
