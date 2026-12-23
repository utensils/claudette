//! Writing a change to several files: all of them, or none. Nothing that
//! somebody else wrote meanwhile is ever lost.
//!
//! Every new text is first written beside its file. Then each file is compared
//! with what it should be and replaced at once by a rename. Between those two
//! steps are microseconds, which is as good as it gets without locks. A file
//! with several names (hard links) is written over instead, so that it stays
//! one file.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::file_expand::fingerprint;

/// What has to be in a file for it to be changed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Was {
    Text(String),
    /// Its [`fingerprint`].
    Print(u64),
}

/// One file, and its whole new text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    was: Was,
    now: String,
}

impl Change {
    pub fn new(path: String, was: String, now: String) -> Self {
        let was = Was::Text(was);
        Self { path, was, now }
    }

    /// Of a file whose text is known by its fingerprint.
    pub fn of_print(path: String, was: u64, now: String) -> Self {
        let was = Was::Print(was);
        Self { path, was, now }
    }

    pub fn now(&self) -> &str {
        &self.now
    }

    fn fits(&self, bytes: &[u8]) -> bool {
        match &self.was {
            Was::Text(text) => text.as_bytes() == bytes,
            Was::Print(print) => *print == fingerprint(bytes),
        }
    }
}

/// A change that was made. The text that was there before is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub path: String,
    before: String,
    now: String,
}

impl Written {
    pub fn new(path: String, before: String, now: String) -> Self {
        Self { path, before, now }
    }

    /// What the file has now.
    pub fn now(&self) -> &str {
        &self.now
    }

    fn reversed(&self) -> Change {
        Change::new(self.path.clone(), self.now.clone(), self.before.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Somebody else changed this file.
    Changed(String),
    /// The file is open under another name.
    Alias {
        path: String,
        tab: String,
    },
    Other(String),
}

/// Why nothing was changed, and what is not as it was before all the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotWritten {
    pub why: Why,
    /// Changed, and changed back.
    pub restored: Vec<String>,
    /// These stay changed, or somebody else changed them after us.
    pub left: Vec<String>,
}

impl From<Why> for NotWritten {
    fn from(why: Why) -> Self {
        Self {
            why,
            restored: Vec::new(),
            left: Vec::new(),
        }
    }
}

/// Which file a path leads to, whatever it is called.
#[derive(PartialEq, Eq, Hash)]
struct Identity(PathBuf, Option<(u64, u64)>);

fn identity(place: &Path) -> Option<Identity> {
    let real = fs::canonicalize(place).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(&real).ok()?;
        // The numbers say it all. A hard link has another path.
        Some(Identity(PathBuf::new(), Some((meta.dev(), meta.ino()))))
    }
    #[cfg(not(unix))]
    Some(Identity(real, None))
}

/// Where the text of `path` is: behind links, but inside the worktree.
fn place_of(root: &Path, path: &str) -> Result<PathBuf, Why> {
    let other = |why: String| Why::Other(format!("{path}: {why}"));
    let place = match fs::canonicalize(root.join(path)) {
        Ok(place) => place,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Why::Changed(path.to_owned()));
        }
        Err(e) => return Err(other(e.to_string())),
    };
    if !place.starts_with(root) {
        return Err(other("outside the workspace".into()));
    }
    let meta = fs::metadata(&place).map_err(|e| other(e.to_string()))?;
    if meta.permissions().readonly() {
        return Err(other("read-only".into()));
    }
    Ok(place)
}

/// Nothing of ours is needed for that long.
const OLD: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// A new text beside the file it is for. Removed unless it takes its place.
struct Beside(PathBuf);

impl Beside {
    fn write(place: &Path, text: &str) -> std::io::Result<Self> {
        let folder = place.parent().unwrap_or(Path::new("."));
        let name = format!(
            ".claudette-{}-{}.tmp",
            std::process::id(),
            super::process::fresh()
        );
        let path = folder.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let beside = Self(path);
        file.write_all(text.as_bytes())?;
        file.set_permissions(fs::metadata(place)?.permissions())?;
        Ok(beside)
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        // It is gone when it was moved.
        let _ = fs::remove_file(&self.0);
    }
}

/// Remove what an app that was killed at the wrong moment left in `folder`: a
/// text beside its file is there for less than a second. The age is for folders
/// that several computers share.
fn tidy(folder: &Path) {
    let old = |e: &fs::DirEntry| {
        let name = e.file_name();
        let pid = name.to_str()?.strip_prefix(".claudette-")?;
        let (pid, n) = pid.strip_suffix(".tmp")?.split_once('-')?;
        let (pid, _) = (pid.parse().ok()?, n.parse::<u64>().ok()?);
        let age = e.metadata().ok()?.modified().ok()?.elapsed().ok()?;
        let runs = crate::process_tree::ProcessId::of(pid).is_running();
        (age > OLD && !runs).then_some(())
    };
    let all = fs::read_dir(folder).into_iter().flatten().flatten();
    for e in all.filter(|e| old(e).is_some()) {
        let _ = fs::remove_file(e.path());
    }
}

/// The file has other names, which a rename would leave with the old text.
fn has_links(place: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(place).is_ok_and(|m| m.nlink() > 1)
    }
    #[cfg(not(unix))]
    {
        let _ = place;
        false
    }
}

fn overwrite(place: &Path, text: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).open(place)?;
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)
}

/// Why a file was not replaced, and whether it is as it was.
struct Failed(Why, bool);

/// Put `new` in the place of the file, if that is still what it should be.
/// Returns what was there.
fn replace(place: &Path, change: &Change, new: &Beside) -> Result<String, Failed> {
    let changed = || Failed(Why::Changed(change.path.clone()), true);
    let bytes = fs::read(place).map_err(|_| changed())?;
    if !change.fits(&bytes) {
        return Err(changed());
    }
    let before = String::from_utf8(bytes).map_err(|_| changed())?;
    #[cfg(test)]
    tests::meanwhile(&change.path);
    let (done, whole) = if has_links(place) {
        let done = overwrite(place, &change.now);
        let whole = done.is_ok() || overwrite(place, &before).is_ok();
        (done, whole)
    } else {
        (fs::rename(&new.0, place), true)
    };
    match done {
        Ok(()) => Ok(before),
        Err(e) => Err(Failed(Why::Other(format!("{}: {e}", change.path)), whole)),
    }
}

/// Take changes back where nobody changed the file since. Returns the paths
/// of those, and of the others.
fn take_back(root: &Path, done: &[Written]) -> (Vec<String>, Vec<String>) {
    let back = |w: &&Written| {
        let change = w.reversed();
        let place = place_of(root, &w.path).ok();
        let done = place.and_then(|place| {
            let new = Beside::write(&place, &change.now).ok()?;
            replace(&place, &change, &new).ok()
        });
        done.is_some()
    };
    let (restored, left): (Vec<_>, Vec<_>) = done.iter().partition(back);
    let paths = |all: Vec<&Written>| all.iter().map(|w| w.path.clone()).collect();
    (paths(restored), paths(left))
}

/// Make all of these changes, or none. `tabs`: the paths of the open files.
/// Blocks.
pub fn commit(
    worktree: &Path,
    changes: &[Change],
    tabs: &[String],
) -> Result<Vec<Written>, NotWritten> {
    let root = fs::canonicalize(worktree);
    let root = root.map_err(|e| Why::Other(e.to_string()))?;
    let mut places = Vec::new();
    let mut files = HashSet::new();
    for c in changes {
        let place = place_of(&root, &c.path)?;
        let id = identity(&place).ok_or_else(|| Why::Changed(c.path.clone()))?;
        // The same file under two names would be changed twice, and one that
        // is open under another name could have unsaved changes there.
        let same = |tab: &&String| identity(&root.join(tab)).is_some_and(|other| other == id);
        if let Some(tab) = tabs.iter().filter(|t| **t != c.path).find(same) {
            return Err(Why::Alias {
                path: c.path.clone(),
                tab: tab.clone(),
            }
            .into());
        }
        if !files.insert(id) {
            let why = format!("{} is there under two names", c.path);
            return Err(Why::Other(why).into());
        }
        places.push(place);
    }
    let folders: HashSet<_> = places.iter().filter_map(|p| p.parent()).collect();
    folders.into_iter().for_each(tidy);
    let mut new = Vec::new();
    for (c, place) in changes.iter().zip(&places) {
        let beside = Beside::write(place, &c.now);
        new.push(beside.map_err(|e| Why::Other(format!("{}: {e}", c.path)))?);
    }
    let mut done: Vec<Written> = Vec::new();
    for ((c, place), new) in changes.iter().zip(&places).zip(&new) {
        match replace(place, c, new) {
            Ok(before) => done.push(Written::new(c.path.clone(), before, c.now.clone())),
            Err(Failed(why, whole)) => {
                let (restored, mut left) = take_back(&root, &done);
                if !whole {
                    left.push(c.path.clone());
                }
                return Err(NotWritten {
                    why,
                    restored,
                    left,
                });
            }
        }
    }
    Ok(done)
}

/// Take back what [`commit`] did. `Err`: where that was not possible.
pub fn undo(worktree: &Path, done: &[Written]) -> Result<Vec<String>, NotWritten> {
    let root = fs::canonicalize(worktree);
    let root = root.map_err(|e| Why::Other(e.to_string()))?;
    let (restored, left) = take_back(&root, done);
    let Some(first) = left.first() else {
        return Ok(restored);
    };
    Err(NotWritten {
        why: Why::Changed(first.clone()),
        restored,
        left,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    type Hook = Box<dyn Fn(&str)>;

    thread_local! {
        /// Runs between the last look at a file and the rename.
        static MEANWHILE: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(super) fn meanwhile(path: &str) {
        MEANWHILE.with_borrow(|f| f.iter().for_each(|f| f(path)));
    }

    fn folder(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in files {
            fs::write(root.join(name), "one").unwrap();
        }
        (dir, root)
    }

    fn change(path: &str) -> Change {
        Change::new(path.into(), "one".into(), "two".into())
    }

    fn all(root: &Path, files: &[&str]) -> Vec<String> {
        let read = |f: &&str| fs::read_to_string(root.join(f)).unwrap_or_default();
        files.iter().map(read).collect()
    }

    fn count(root: &Path) -> usize {
        fs::read_dir(root).unwrap().count()
    }

    /// One text under two names stays that, forwards and backwards.
    #[cfg(unix)]
    #[test]
    fn a_file_with_hard_links_keeps_them() {
        let files = ["a", "twin", "b"];
        let (_dir, root) = folder(&["a", "b"]);
        fs::hard_link(root.join("a"), root.join("twin")).unwrap();
        let long = Change::new("a".into(), "one".into(), "a longer text".into());
        let done = commit(&root, &[long], &[]).unwrap();
        assert_eq!(
            all(&root, &files),
            ["a longer text", "a longer text", "one"]
        );
        undo(&root, &done).unwrap();
        assert_eq!(all(&root, &files), ["one"; 3]);
        // The second file was changed by somebody else.
        fs::write(root.join("b"), "mine").unwrap();
        let not = commit(&root, &[change("a"), change("b")], &[]).unwrap_err();
        assert_eq!(not.why, Why::Changed("b".into()));
        assert_eq!((not.restored, not.left), (vec!["a".into()], vec![]));
        assert_eq!(all(&root, &files), ["one", "one", "mine"]);
        // And the first one, under its other name.
        fs::write(root.join("twin"), "mine").unwrap();
        let not = commit(&root, &[change("a")], &[]).unwrap_err();
        assert_eq!(not.why, Why::Changed("a".into()));
        assert_eq!(all(&root, &files), ["mine"; 3]);
        assert_eq!(count(&root), 3);
    }

    #[test]
    fn what_a_killed_app_left_is_removed_and_nothing_else() {
        let (_dir, root) = folder(&["a"]);
        let mut child = crate::process::std_command("git")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let old = std::time::SystemTime::now() - OLD * 2;
        let me = std::process::id();
        let names = [
            (format!(".claudette-{dead}-7.tmp"), old, false),
            (format!(".claudette-{dead}-8.tmp"), old + OLD * 2, true),
            (format!(".claudette-{me}-7.tmp"), old, true),
            (format!(".claudette-{dead}-x.tmp"), old, true),
            (".claudette-notes.tmp".into(), old, true),
            (format!("claudette-{dead}-7.tmp"), old, true),
        ];
        for (name, at, _) in &names {
            let file = fs::File::create(root.join(name)).unwrap();
            file.set_modified(*at).unwrap();
        }
        commit(&root, &[change("a")], &[]).unwrap();
        for (name, _, stays) in &names {
            assert_eq!(root.join(name).exists(), *stays, "{name}");
        }
    }

    #[test]
    fn all_are_written_and_can_be_taken_back() {
        let files = ["a", "b"];
        let (_dir, root) = folder(&files);
        let print = Change::of_print("b".into(), fingerprint(b"one"), "2".into());
        let done = commit(&root, &[change("a"), print], &["a".into()]).unwrap();
        assert_eq!(all(&root, &files), ["two", "2"]);
        // Somebody else changed one of them since: that one stays.
        fs::write(root.join("a"), "mine").unwrap();
        let why = undo(&root, &done).unwrap_err();
        assert_eq!(why.why, Why::Changed("a".into()));
        assert_eq!(
            (why.restored, why.left),
            (vec!["b".into()], vec!["a".into()])
        );
        assert_eq!(all(&root, &files), ["mine", "one"]);
        fs::write(root.join("a"), "two").unwrap();
        fs::write(root.join("b"), "2").unwrap();
        assert_eq!(undo(&root, &done).unwrap(), files);
        assert_eq!(all(&root, &files), ["one", "one"]);
        assert_eq!(count(&root), 2, "nothing is left beside them");
    }

    /// Somebody else writes to the last file while the first ones are written,
    /// and to one of those before they are taken back.
    #[test]
    fn what_somebody_else_writes_meanwhile_is_never_lost() {
        let files = ["a", "b", "c"];
        let (_dir, root) = folder(&files);
        let tree = root.clone();
        let hook = move |path: &str| {
            if path == "b" {
                fs::write(tree.join("a"), "theirs a").unwrap();
                fs::write(tree.join("c"), "theirs c").unwrap();
            }
        };
        MEANWHILE.set(Some(Box::new(hook)));
        let why = commit(&root, &files.map(change), &[]).unwrap_err();
        MEANWHILE.set(None);
        assert_eq!(why.why, Why::Changed("c".into()));
        assert_eq!(
            (why.restored, why.left),
            (vec!["b".into()], vec!["a".into()])
        );
        assert_eq!(all(&root, &files), ["theirs a", "one", "theirs c"]);
        assert_eq!(count(&root), 3);
    }

    #[test]
    fn one_that_cannot_be_written_leaves_all_as_they_were() {
        let files = ["a", "b", "c"];
        for way in ["read-only", "changed", "gone"] {
            let (_dir, root) = folder(&files);
            let b = root.join("b");
            match way {
                "read-only" => {
                    let mut p = fs::metadata(&b).unwrap().permissions();
                    p.set_readonly(true);
                    fs::set_permissions(&b, p).unwrap();
                }
                "changed" => fs::write(&b, "theirs").unwrap(),
                _ => fs::remove_file(&b).unwrap(),
            }
            let why = commit(&root, &files.map(change), &[]).unwrap_err();
            assert_eq!(why.left, Vec::<String>::new(), "{way}");
            match why.why {
                Why::Other(why) => assert!(way == "read-only" && why.starts_with("b: ")),
                why => assert_eq!(why, Why::Changed("b".into())),
            }
            let now = all(&root, &["a", "c"]);
            assert_eq!(now, ["one", "one"], "{way}");
            assert_eq!(count(&root), if way == "gone" { 2 } else { 3 });
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_and_modes_stay_and_other_names_are_noticed() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (_dir, base) = folder(&["secret"]);
        let root = base.join("tree");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("real"), "one").unwrap();
        fs::write(root.join("b"), "one").unwrap();
        let mode = fs::Permissions::from_mode(0o750);
        fs::set_permissions(root.join("real"), mode).unwrap();
        symlink("real", root.join("link")).unwrap();
        symlink("../secret", root.join("out")).unwrap();
        // A tab has it under the other name, whichever is changed.
        for (path, tab) in [("real", "link"), ("link", "real")] {
            let why = commit(
                &root,
                &[change("b"), change(path)],
                &["b".into(), tab.into()],
            );
            let (path, tab) = (path.to_owned(), tab.to_owned());
            assert_eq!(why.unwrap_err().why, Why::Alias { path, tab });
        }
        let twice = commit(&root, &[change("link"), change("real")], &[]);
        assert!(matches!(twice.unwrap_err().why, Why::Other(_)));
        let out = commit(&root, &[change("b"), change("out")], &[]);
        assert!(matches!(out.unwrap_err().why, Why::Other(_)));
        assert_eq!(all(&root, &["real", "b", "out"]), ["one", "one", "one"]);
        commit(&root, &[change("link")], &["link".into()]).unwrap();
        let link = fs::symlink_metadata(root.join("link")).unwrap();
        assert!(link.is_symlink());
        let mode = fs::metadata(root.join("real")).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o750);
        assert_eq!(all(&root, &["real"]), ["two"]);
    }
}
