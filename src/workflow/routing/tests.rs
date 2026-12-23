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
}
