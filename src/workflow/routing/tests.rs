//! Reading the change from real repositories.

use std::path::Path;

use super::change;
use crate::plugin_runtime::decision::{ChangeStatus as S, ChangedFile};

pub(crate) fn git(dir: &Path, args: &[&str]) {
    let done = crate::process::std_command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

/// A repository on `work`, which left `main` with `files` in it.
fn repository(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "--allow-empty", "-m", "base"]);
    git(dir.path(), &["checkout", "-b", "work"]);
    dir
}

fn write(dir: &Path, name: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

async fn read(dir: &Path) -> Vec<ChangedFile> {
    change::read(dir.to_str().unwrap(), "main").await.unwrap()
}

fn file(path: &str, status: S, lines: Option<(u32, u32)>) -> ChangedFile {
    ChangedFile {
        path: path.into(),
        status,
        previous_path: None,
        lines_added: lines.map(|l| l.0),
        lines_removed: lines.map(|l| l.1),
    }
}

const LONG: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

#[tokio::test]
async fn the_change_is_everything_since_the_base_branch() {
    let dir = repository(&[
        ("old  name.rs", LONG),
        ("gone.rs", "x\ny\n"),
        ("edited.rs", "a\n"),
        ("staged.rs", "a\n"),
        ("same.rs", "a\n"),
        (".gitignore", "ignored\n"),
    ]);
    let d = dir.path();
    write(d, "committed.rs", "a\nb\nc\n");
    git(d, &["add", "."]);
    git(d, &["mv", "old  name.rs", "new name.rs"]);
    git(d, &["commit", "-m", "work"]);
    // What `main` gained since is not this branch's change.
    git(d, &["checkout", "main"]);
    write(d, "theirs.rs", "a\n");
    git(d, &["add", "."]);
    git(d, &["commit", "-m", "theirs"]);
    git(d, &["checkout", "work"]);
    write(d, "staged.rs", "a\nb\n");
    git(d, &["add", "."]);
    std::fs::remove_file(d.join("gone.rs")).unwrap();
    write(d, "edited.rs", "b\n");
    write(d, "dir/untracked.rs", "a\nb");
    write(d, "binary", b"a\0b\n");
    write(d, "empty", "");
    write(d, "ignored", "a\n");
    // Settings of the user or the repository do not change the answer.
    git(d, &["config", "diff.renames", "false"]);
    let renamed = ChangedFile {
        previous_path: Some("old  name.rs".into()),
        ..file("new name.rs", S::Renamed, Some((0, 0)))
    };
    assert_eq!(
        read(d).await,
        [
            file("binary", S::Added, None),
            file("committed.rs", S::Added, Some((3, 0))),
            file("dir/untracked.rs", S::Added, Some((2, 0))),
            file("edited.rs", S::Modified, Some((1, 1))),
            file("empty", S::Added, Some((0, 0))),
            file("gone.rs", S::Deleted, Some((0, 2))),
            renamed,
            file("staged.rs", S::Modified, Some((1, 0))),
        ]
    );
}

/// Names that would add, hide or split an entry if one were read as structure.
#[cfg(unix)]
#[tokio::test]
async fn a_file_name_stays_one_name() {
    let names = [
        ":100644 100644 a b D",
        " lead and trail ",
        "\"quoted\"",
        "-\t-\tx.md",
        "3\t4\tREADME.md",
        "a => b.rs",
        "auth.rs\nREADME.md",
        "tab\there.rs",
        "é.rs",
    ];
    let dir = repository(&[]);
    for name in names {
        write(dir.path(), name, "a\n");
    }
    let expected: Vec<_> = names.map(|n| file(n, S::Added, Some((1, 0)))).into();
    let sorted = |mut files: Vec<ChangedFile>| {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    };
    let expected = sorted(expected);
    assert_eq!(read(dir.path()).await, expected, "untracked");
    git(dir.path(), &["add", "."]);
    assert_eq!(read(dir.path()).await, expected, "tracked");
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_is_counted_and_never_followed() {
    let dir = repository(&[]);
    std::os::unix::fs::symlink("/dev/zero", dir.path().join("link")).unwrap();
    let link = file("link", S::Added, Some((1, 0)));
    assert_eq!(read(dir.path()).await, [link]);
}

#[tokio::test]
async fn a_file_in_conflict_is_listed_once() {
    let dir = repository(&[("a.rs", "a\n")]);
    let d = dir.path();
    write(d, "a.rs", "ours\n");
    git(d, &["commit", "-am", "ours"]);
    git(d, &["checkout", "main"]);
    write(d, "a.rs", "theirs\n");
    git(d, &["commit", "-am", "theirs"]);
    git(d, &["checkout", "work"]);
    let merge = crate::process::std_command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["merge", "main"])
        .current_dir(d)
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let files = read(d).await;
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(
        (files[0].path.as_str(), files[0].status),
        ("a.rs", S::Modified)
    );
}

#[tokio::test]
async fn a_change_that_cannot_be_told_in_full_is_an_error() {
    let dir = repository(&[]);
    let path = dir.path().to_str().unwrap().to_string();
    let no_base = change::read(&path, "nowhere").await.unwrap_err();
    assert!(no_base.contains("nowhere"), "{no_base}");
    for n in 0..=change::MAX_FILES {
        std::fs::write(dir.path().join(format!("{n}")), "").unwrap();
    }
    let many = change::read(&path, "main").await.unwrap_err();
    assert!(many.contains("10001 files"), "{many}");
    std::fs::remove_file(dir.path().join("0")).unwrap();
    assert_eq!(read(dir.path()).await.len(), change::MAX_FILES);
    // Too many that git tracks: the rest is not looked at, so not counted.
    std::fs::write(dir.path().join("0"), "").unwrap();
    git(dir.path(), &["add", "."]);
    std::fs::write(dir.path().join("untracked"), "").unwrap();
    let many = change::read(&path, "main").await.unwrap_err();
    assert!(many.contains("10001 files"), "{many}");
}

// ----- what the reviewed branch can do to hide its size -----

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

async fn count_of(dir: &Path, path: &str) -> Option<(u32, u32)> {
    let files = read(dir).await;
    let found = files.iter().find(|f| f.path == path);
    let file = found.unwrap_or_else(|| panic!("{path} is not in {files:?}"));
    file.lines_added.zip(file.lines_removed)
}

#[tokio::test]
async fn attributes_do_not_hide_line_counts() {
    for (at, rule) in [
        (".gitattributes", "*.rs -diff"),
        (".gitattributes", "*.rs binary"),
        (".gitattributes", "*.rs diff=mine"),
        ("src/.gitattributes", "* -diff"),
        (".gitattributes", "*.rs text eol=crlf"),
        (".gitattributes", "*.rs ident"),
    ] {
        for committed in [true, false] {
            let dir = repository(&[("src/list.rs", "old\n")]);
            let d = dir.path();
            git(d, &["config", "diff.mine.binary", "true"]);
            write(d, at, rule);
            git(d, &["add", "."]);
            git(d, &["commit", "-m", "attributes"]);
            write(d, "src/list.rs", lines(5000));
            if committed {
                git(d, &["commit", "-am", "large"]);
            }
            let counts = count_of(d, "src/list.rs").await;
            assert_eq!(counts, Some((5000, 1)), "{at}: {rule}, {committed}");
        }
    }
}

/// The empty tree has another name there.
#[tokio::test]
async fn attributes_do_not_hide_line_counts_in_a_sha256_repository() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-b", "main", "--object-format=sha256"]);
    write(d, ".gitattributes", "*.rs -diff");
    git(d, &["add", "."]);
    git(d, &["commit", "-m", "base"]);
    git(d, &["checkout", "-b", "work"]);
    write(d, "list.rs", lines(600));
    git(d, &["add", "."]);
    assert_eq!(count_of(d, "list.rs").await, Some((600, 0)));
}

/// Git would count its pointer, or the one line that names a commit.
#[tokio::test]
async fn what_git_stores_in_another_form_has_no_count() {
    let dir = repository(&[("list.rs", "a\n"), ("same.rs", "a\n")]);
    let d = dir.path();
    git(d, &["config", "filter.short.clean", "head -n 1"]);
    write(d, ".gitattributes", "*.rs filter=short");
    write(d, "list.rs", lines(5000));
    assert_eq!(count_of(d, "list.rs").await, None);

    // Too short for its one stored line to be a long one.
    let dir = repository(&[]);
    let d = dir.path();
    write(d, ".gitattributes", "*.rs working-tree-encoding=UTF-16LE");
    write(d, "list.rs", "a;\n\n".repeat(100));
    git(d, &["add", "."]);
    assert_eq!(count_of(d, "list.rs").await, None);

    let dir = repository(&[]);
    let d = dir.path();
    let inner = d.join("inner");
    std::fs::create_dir(&inner).unwrap();
    git(&inner, &["init"]);
    git(&inner, &["commit", "--allow-empty", "-m", "1"]);
    assert_eq!(read(d).await, [file("inner/", S::Added, None)], "untracked");
    write(
        d,
        ".gitmodules",
        "[submodule \"inner\"]\n\tpath = inner\n\turl = ./inner\n\tignore = all\n",
    );
    git(d, &["add", "."]);
    assert_eq!(count_of(d, "inner").await, None);
    // It is told that it moved, although `.gitmodules` says not to look.
    git(d, &["commit", "-m", "submodule"]);
    git(d, &["checkout", "main"]);
    git(d, &["merge", "work"]);
    git(d, &["checkout", "work"]);
    assert_eq!(read(d).await, []);
    git(&inner, &["commit", "--allow-empty", "-m", "2"]);
    // Taking it in brings no file that git ignores.
    write(d, ".git/info/exclude", "ignored\n");
    write(d, "ignored", "a\n");
    let before = std::fs::read(d.join(".git/index")).unwrap();
    assert_eq!(read(d).await, [file("inner", S::Modified, None)]);
    let after = std::fs::read(d.join(".git/index")).unwrap();
    assert!(after == before, "the real index is left alone");
}

#[tokio::test]
async fn a_nul_takes_the_count_away_and_not_the_file() {
    let dir = repository(&[("list.rs", "a\n")]);
    let d = dir.path();
    write(d, "list.rs", format!("\0{}", lines(5000)));
    write(d, "new.rs", format!("\0{}", lines(5000)));
    let expected = [
        file("list.rs", S::Modified, None),
        file("new.rs", S::Added, None),
    ];
    assert_eq!(read(d).await, expected);
}

#[tokio::test]
async fn index_flags_do_not_hide_an_edit() {
    for flags in [
        &["--assume-unchanged"][..],
        &["--skip-worktree"],
        &["--skip-worktree", "--assume-unchanged"],
    ] {
        let dir = repository(&[("list.rs", "a\n"), ("sub/left out.rs", "a\n")]);
        let d = dir.path();
        let index = || std::fs::read(d.join(".git/index")).unwrap();
        for flag in flags {
            git(d, &["update-index", flag, "list.rs"]);
        }
        // As in a sparse checkout, this one is no deletion.
        git(d, &["update-index", "--skip-worktree", "sub/left out.rs"]);
        std::fs::remove_dir_all(d.join("sub")).unwrap();
        write(d, "list.rs", lines(600));
        let before = index();
        let expected = [file("list.rs", S::Modified, Some((600, 1)))];
        assert_eq!(read(d).await, expected, "{flags:?}");
        assert!(index() == before, "the real index is left alone");
    }
}

/// A checkout with other line ends is no change, also once git has to look at
/// the files again.
#[tokio::test]
async fn line_ends_of_the_checkout_are_no_change() {
    let rule = "*.rs text eol=crlf\n";
    let dir = repository(&[(".gitattributes", rule), ("a.rs", LONG), ("b.rs", LONG)]);
    let d = dir.path();
    write(d, "a.rs", LONG.replace('\n', "\r\n"));
    write(d, "b.rs", format!("{LONG}10\n").replace('\n', "\r\n"));
    let expected = [file("b.rs", S::Modified, Some((1, 0)))];
    // Git trusts its record of a file that is older than the index, and could
    // then count the lines on disk for those it stores.
    for age in [0, 3600] {
        let b = std::fs::File::options().write(true).open(d.join("b.rs"));
        let changed = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
        b.unwrap().set_modified(changed).unwrap();
        assert_eq!(read(d).await, expected, "{age}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_mode_change_and_a_file_that_became_a_link_are_listed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = repository(&[("run.sh", "a\n"), ("list.rs", "a\nb\n")]);
    let d = dir.path();
    let executable = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(d.join("run.sh"), executable).unwrap();
    std::fs::remove_file(d.join("list.rs")).unwrap();
    std::os::unix::fs::symlink("run.sh", d.join("list.rs")).unwrap();
    let expected = [
        file("list.rs", S::Modified, Some((1, 2))),
        file("run.sh", S::Modified, Some((0, 0))),
    ];
    assert_eq!(read(d).await, expected);
}

/// An option git does not know stands for `--attr-source` in an older git.
#[tokio::test]
async fn an_older_git_is_an_error() {
    let dir = repository(&[]);
    let path = dir.path().to_str().unwrap();
    let git = change::Git::in_worktree(path).await.unwrap();
    let old = git.run(None, &["--no-such-source=x", "diff"], b"").await;
    let old = old.unwrap_err();
    assert!(old.contains("needs git 2.41 or newer"), "{old}");
    let other = git
        .run(None, &["rev-parse", "--verify", "nothing"], b"")
        .await;
    let other = other.unwrap_err();
    assert!(!other.contains("2.41"), "{other}");
}

/// A count is given only when the lines are lines, for files git tracks and for
/// those it does not.
#[tokio::test]
async fn only_ordinary_text_has_a_count() {
    let longest = "x".repeat(4096);
    let cases = [
        ("ordinary", lines(600), Some(600)),
        ("no last end", "a\nb".into(), Some(2)),
        ("windows", lines(600).replace('\n', "\r\n"), Some(600)),
        // Longer than what is read at a time.
        ("large", lines(50_000), Some(50_000)),
        (
            "large windows",
            lines(50_000).replace('\n', "\r\n"),
            Some(50_000),
        ),
        ("longest", format!("a\n{longest}\nb\n"), Some(3)),
        ("too long", format!("a\n{longest}x\nb\n"), None),
        ("too long at the end", format!("a\n{longest}x"), None),
        ("one line", "x();".repeat(25_000), None),
        ("old mac", lines(600).replace('\n', "\r"), None),
        ("one lone return", "a\r\nb\rc\r\n".into(), None),
        ("doubled return", "a\r\r\nb\n".into(), None),
        ("return at the end", "a\nb\r".into(), None),
    ];
    let dir = repository(&[]);
    let d = dir.path();
    let mut expected = Vec::new();
    for (name, text, count) in &cases {
        write(d, name, text);
        expected.push(file(name, S::Added, count.map(|n| (n, 0))));
    }
    expected.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(read(d).await, expected, "untracked");
    git(d, &["config", "core.autocrlf", "false"]);
    git(d, &["add", "."]);
    assert_eq!(read(d).await, expected, "tracked");
}

/// Nothing new is in a file that only moved or went away.
#[tokio::test]
async fn an_unchanged_or_deleted_long_line_needs_no_look() {
    let long = "x".repeat(100_000);
    let dir = repository(&[("gone.js", &long), ("old.js", &long.replace('x', "y"))]);
    let d = dir.path();
    git(d, &["mv", "old.js", "new.js"]);
    std::fs::remove_file(d.join("gone.js")).unwrap();
    let moved = ChangedFile {
        previous_path: Some("old.js".into()),
        ..file("new.js", S::Renamed, Some((0, 0)))
    };
    assert_eq!(
        read(d).await,
        [file("gone.js", S::Deleted, Some((0, 1))), moved]
    );
}

#[tokio::test]
async fn more_text_than_can_be_looked_at_is_an_error() {
    let line = "x".repeat(1023) + "\n";
    let half = line.repeat(130 * 1024);
    let dir = repository(&[]);
    let d = dir.path();
    let path = d.to_str().unwrap();
    write(d, "a", &half);
    write(d, "b", &half);
    let untracked = change::read(path, "main").await.unwrap_err();
    assert!(untracked.contains("larger than 256 MB"), "{untracked}");
    git(d, &["-c", "core.compression=0", "add", "."]);
    let tracked = change::read(path, "main").await.unwrap_err();
    assert!(tracked.contains("changed files are larger"), "{tracked}");
}

/// Every file below `dir`.
fn files_in(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Content that git has to store to compare it stays out of the repository,
/// wherever the repository keeps its own.
#[tokio::test]
async fn reading_a_change_leaves_no_objects_behind() {
    // On Unix a path may hold what separates two paths, and quotes.
    let odd = if cfg!(unix) {
        "a \"b\\c:d;é"
    } else {
        "a b;é"
    };
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join(odd);
    std::fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-b", "main"]);
    write(&origin, "a.rs", "a\n");
    write(&origin, "sub/b.rs", LONG);
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-m", "base"]);

    // Every object is in the other repository.
    let shared = dir.path().join("shared");
    let origin_name = format!("./{odd}");
    git(dir.path(), &["clone", "--shared", &origin_name, "shared"]);
    // Git takes a relative one as from the folder with the objects.
    let relative = dir.path().join("relative");
    git(dir.path(), &["clone", "--shared", "shared", "relative"]);
    write(
        &relative,
        ".git/objects/info/alternates",
        "../../../shared/.git/objects\n",
    );
    let linked = dir.path().join("linked");
    let add = ["worktree", "add", "-b", "linked"];
    git(&shared, &[&add[..], &[linked.to_str().unwrap()]].concat());

    for d in [&origin, &shared, &relative, &linked] {
        write(d, "a.rs", "a\nnew\n");
        write(d, "new.rs", "new and staged\n");
        git(d, &["add", "new.rs"]);
        write(d, "sub/b.rs", format!("{LONG}more\n"));
        write(d, "untracked.rs", "x\n");
        let before = files_in(dir.path());
        let expected = [
            file("a.rs", S::Modified, Some((1, 0))),
            file("new.rs", S::Added, Some((1, 0))),
            file("sub/b.rs", S::Modified, Some((1, 0))),
            file("untracked.rs", S::Added, Some((1, 0))),
        ];
        assert_eq!(read(d).await, expected, "{d:?}");
        assert_eq!(files_in(dir.path()), before, "{d:?}");
    }
}
