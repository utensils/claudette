//! What `remove_or_reclaim_worktree` must not lose, beyond what git checks.

use super::super::worktree_reclaim::{
    KeptWhy, Survivor, WorktreeRemoval, remove_or_reclaim_worktree, surviving_worktree,
};
use super::*;

struct Fx {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: String,
    wt: PathBuf,
}

async fn git(dir: &Path, args: &[&str]) -> String {
    let global = [
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=Test",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "tag.gpgsign=false",
        "-c",
        "protocol.file.allow=always",
    ];
    run_git(&dir.to_string_lossy(), &[&global, args].concat())
        .await
        .unwrap()
}

impl Fx {
    /// A repository that ignores `.claude/`, `target/` and `.env`, and its
    /// worktree on `feature`.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]).await;
        std::fs::write(repo.join(".gitignore"), ".claude/\ntarget/\n.env\n").unwrap();
        std::fs::write(repo.join("config.toml"), "committed\n").unwrap();
        git(&repo, &["add", "."]).await;
        git(&repo, &["commit", "-m", "initial"]).await;
        let wt = root.join("wt");
        git(&repo, &["worktree", "add", "-b", "feature", "../wt"]).await;
        Self {
            _dir: dir,
            root,
            repo: repo.to_string_lossy().into_owned(),
            wt,
        }
    }

    async fn remove(&self) -> WorktreeRemoval {
        remove_or_reclaim_worktree(&self.repo, &self.wt.to_string_lossy()).await
    }

    /// Give `feature` a submodule, checked out in the worktree.
    async fn with_submodule(&self) -> PathBuf {
        let origin = self.root.join("origin");
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-b", "main"]).await;
        std::fs::write(origin.join("lib.txt"), "lib\n").unwrap();
        git(&origin, &["add", "."]).await;
        git(&origin, &["commit", "-m", "lib"]).await;
        let url = origin.to_string_lossy().into_owned();
        git(&self.wt, &["submodule", "add", &url, "vendor/lib"]).await;
        git(&self.wt, &["commit", "-m", "submodule"]).await;
        self.wt.join("vendor/lib")
    }
}

#[tokio::test]
async fn a_worktree_with_another_one_in_an_ignored_directory_is_kept() {
    let fx = Fx::new().await;
    let inner = fx.wt.join(".claude/worktrees/inner");
    let inner_arg = ".claude/worktrees/inner";
    git(&fx.wt, &["worktree", "add", "-b", "inner", inner_arg]).await;
    std::fs::write(inner.join("notes.txt"), "work\n").unwrap();
    std::fs::write(fx.wt.join(".env"), "x\n").unwrap();

    let removal = fx.remove().await;

    let WorktreeRemoval::Kept(KeptWhy::NestedWorktree(path)) = removal else {
        panic!("{removal:?}");
    };
    assert!(path.ends_with("inner"), "{path}");
    assert!(inner.join("notes.txt").exists());
    assert!(!fx.wt.join(".env").exists(), "other ignored files go");

    // Gone, it is in nobody's way.
    std::fs::remove_dir_all(&inner).unwrap();
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

#[tokio::test]
async fn an_edit_git_was_told_to_overlook_is_kept() {
    for mark in ["--skip-worktree", "--assume-unchanged"] {
        let fx = Fx::new().await;
        let file = fx.wt.join("config.toml");
        git(&fx.wt, &["update-index", mark, "config.toml"]).await;
        std::fs::write(&file, "local secret\n").unwrap();
        assert_eq!(git(&fx.wt, &["status", "--porcelain"]).await, "", "{mark}");

        let removal = fx.remove().await;

        assert_eq!(
            removal,
            WorktreeRemoval::Kept(KeptWhy::UncommittedFiles),
            "{mark}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "local secret\n");
        let marked = git(&fx.wt, &["ls-files", "-v", "config.toml"]).await;
        assert!(!marked.starts_with('H'), "the mark is the user's: {marked}");
    }
}

/// The mark alone is no edit, and in a sparse checkout most files have it.
#[tokio::test]
async fn overlooked_files_without_edits_do_not_keep_a_worktree() {
    let fx = Fx::new().await;
    git(&fx.wt, &["update-index", "--skip-worktree", "config.toml"]).await;
    git(&fx.wt, &["update-index", "--skip-worktree", ".gitignore"]).await;
    std::fs::remove_file(fx.wt.join(".gitignore")).unwrap();
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
    assert!(!fx.wt.exists());
}

#[tokio::test]
async fn commits_on_no_branch_keep_the_worktree() {
    let fx = Fx::new().await;
    git(&fx.wt, &["checkout", "--detach"]).await;
    git(&fx.wt, &["commit", "--allow-empty", "-m", "loose"]).await;
    let commit = git(&fx.wt, &["rev-parse", "HEAD"]).await;

    assert_eq!(
        fx.remove().await,
        WorktreeRemoval::Kept(KeptWhy::UnsavedCommits)
    );
    assert_eq!(git(&fx.wt, &["rev-parse", "HEAD"]).await, commit);

    git(&fx.wt, &["tag", "saved"]).await;
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

#[tokio::test]
async fn a_worktree_with_clean_submodules_is_removed() {
    let fx = Fx::new().await;
    fx.with_submodule().await;
    assert!(has_submodules(&fx.wt.to_string_lossy()).await);
    let refused = super::super::remove_worktree(&fx.repo, &fx.wt.to_string_lossy(), false).await;
    assert!(
        refused.is_err(),
        "git removes these now: drop the special case"
    );

    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
    assert!(!fx.wt.exists());
}

#[tokio::test]
async fn work_in_a_submodule_keeps_the_worktree() {
    let fx = Fx::new().await;
    let sub = fx.with_submodule().await;
    std::fs::write(sub.join("lib.txt"), "edited\n").unwrap();
    git(&sub, &["update-index", "--assume-unchanged", "lib.txt"]).await;
    let files = WorktreeRemoval::Kept(KeptWhy::UncommittedFiles);
    assert_eq!(fx.remove().await, files, "an overlooked edit");

    git(&sub, &["update-index", "--no-assume-unchanged", "lib.txt"]).await;
    git(&sub, &["stash"]).await;
    let commits = WorktreeRemoval::Kept(KeptWhy::UnsavedCommits);
    assert_eq!(fx.remove().await, commits, "a stash");
    git(&sub, &["stash", "drop"]).await;

    // Committed in the submodule and in the worktree, but pushed nowhere:
    // the submodule's repository would go with the worktree.
    git(&sub, &["commit", "--allow-empty", "-m", "local"]).await;
    git(&fx.wt, &["commit", "-am", "bump"]).await;
    assert_eq!(fx.remove().await, commits, "an unpushed commit");
    assert!(sub.join("lib.txt").exists());

    git(&sub, &["push", "origin", "HEAD:refs/heads/topic"]).await;
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

/// The branch without the submodule is checked out and its directory is gone,
/// but git still has its repository, which names that directory.
#[tokio::test]
async fn a_worktree_that_had_a_submodule_is_removed() {
    let fx = Fx::new().await;
    let sub = fx.with_submodule().await;
    git(&sub, &["commit", "--allow-empty", "-m", "local"]).await;
    let local = git(&sub, &["rev-parse", "HEAD"]).await;
    git(&sub, &["checkout", "--detach", "HEAD~1"]).await;
    git(&fx.wt, &["checkout", "-b", "without", "main"]).await;
    std::fs::remove_dir_all(fx.wt.join("vendor")).unwrap();
    let commits = WorktreeRemoval::Kept(KeptWhy::UnsavedCommits);
    assert_eq!(fx.remove().await, commits, "its branch still has {local}");

    let modules = modules_dir(&fx.wt.to_string_lossy()).await.unwrap();
    let here = ["--git-dir=.", "--work-tree=."];
    let delete = ["update-ref", "-d", "refs/heads/main"];
    let module = modules.join("vendor/lib");
    git(&module, &[&here[..], &delete].concat()).await;
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
    assert!(!fx.wt.exists());
}

/// As in a shallow submodule: the pinned commit was fetched by its id, and no
/// remote-tracking branch has it.
#[tokio::test]
async fn a_submodule_commit_is_saved_only_if_it_came_from_the_remote() {
    let fx = Fx::new().await;
    let sub = fx.with_submodule().await;
    let origin = fx.root.join("origin");
    git(&origin, &["commit", "--allow-empty", "-m", "pinned"]).await;
    let pinned = git(&origin, &["rev-parse", "HEAD"]).await;
    git(&origin, &["reset", "--hard", "HEAD~1"]).await;
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    )
    .await;
    git(&sub, &["fetch", "origin", &pinned]).await;
    git(&sub, &["checkout", "--detach", &pinned]).await;
    git(&fx.wt, &["commit", "-am", "pin"]).await;

    // Committed here, and "fetched" from here.
    git(&sub, &["commit", "--allow-empty", "-m", "local"]).await;
    git(&fx.wt, &["commit", "-am", "bump"]).await;
    let commits = WorktreeRemoval::Kept(KeptWhy::UnsavedCommits);
    assert_eq!(fx.remove().await, commits, "on top of a fetched one");
    git(&sub, &["fetch", ".", "HEAD"]).await;
    assert_eq!(fx.remove().await, commits, "fetched from itself");

    git(&sub, &["fetch", "origin", &pinned]).await;
    git(&sub, &["checkout", "--detach", &pinned]).await;
    git(&fx.wt, &["commit", "-am", "pin again"]).await;
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

#[test]
fn fetch_head_urls_compare_with_the_remotes() {
    let id = "a".repeat(40);
    for (remote, written) in [
        ("https://me:pw@host/x/lib.git", "https://host/x/lib"),
        ("git@host:x/lib.git/", "host:x/lib"),
        ("/srv/a@b/lib", "/srv/a@b/lib"),
    ] {
        let remotes = [comparable_url(remote)];
        for line in [
            format!("{id}\t\t'{id}' of {written}\n"),
            format!("{id}\tnot-for-merge\tbranch 'a of b' of {written}\n"),
            format!("{id}\t\t{written}\n"),
        ] {
            assert_eq!(fetched_from(&line, &remotes), [id.as_str()], "{line}");
        }
        let other = format!("{id}\t\tbranch 'main' of .\n");
        assert!(fetched_from(&other, &remotes).is_empty());
    }
}

/// A second submodule, `vendor/other`, that is in the index but was never
/// checked out here.
async fn uninitialised_submodule(fx: &Fx) -> PathBuf {
    let id = git(&fx.root.join("origin"), &["rev-parse", "HEAD"]).await;
    let entry = format!("160000,{id},vendor/other");
    git(&fx.wt, &["update-index", "--add", "--cacheinfo", &entry]).await;
    git(&fx.wt, &["commit", "-m", "other"]).await;
    let dir = fx.wt.join("vendor/other");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `git status` says nothing about it, and `git submodule foreach` skips it.
#[tokio::test]
async fn files_where_a_submodule_is_not_checked_out_keep_the_worktree() {
    for another_is in [true, false] {
        let fx = Fx::new().await;
        fx.with_submodule().await;
        let dir = uninitialised_submodule(&fx).await;
        if !another_is {
            git(&fx.wt, &["submodule", "deinit", "--force", "vendor/lib"]).await;
            let modules = modules_dir(&fx.wt.to_string_lossy()).await.unwrap();
            std::fs::remove_dir_all(modules).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "work").unwrap();
        assert_eq!(git(&fx.wt, &["status", "--porcelain"]).await, "");

        let files = WorktreeRemoval::Kept(KeptWhy::UncommittedFiles);
        assert_eq!(fx.remove().await, files, "another is: {another_is}");
        assert!(dir.join("notes.txt").exists());

        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        assert_eq!(fx.remove().await, WorktreeRemoval::Removed, "empty");
    }
}

/// Both a clone and a worktree of the submodule itself, which the outer
/// `git clean` never sees. One level further down as well.
#[tokio::test]
async fn work_in_an_ignored_directory_of_a_submodule_keeps_the_worktree() {
    for deep in [false, true] {
        for linked in [false, true] {
            let fx = Fx::new().await;
            let mut sub = fx.with_submodule().await;
            if deep {
                let url = fx.root.join("origin").to_string_lossy().into_owned();
                git(&sub, &["submodule", "add", &url, "deeper"]).await;
                git(&sub, &["commit", "-m", "deeper"]).await;
                git(&sub, &["push", "origin", "HEAD:refs/heads/topic"]).await;
                git(&fx.wt, &["commit", "-am", "bump"]).await;
                sub = sub.join("deeper");
            }
            let ignore = git(&sub, &["rev-parse", "--git-path", "info/exclude"]).await;
            let ignore = sub.join(ignore);
            std::fs::create_dir_all(ignore.parent().unwrap()).unwrap();
            std::fs::write(ignore, "cache/\n").unwrap();
            let inner = sub.join("cache/wt");
            let inner_arg = inner.to_string_lossy().into_owned();
            if linked {
                git(&sub, &["worktree", "add", "--detach", &inner_arg]).await;
            } else {
                git(&fx.root, &["clone", "origin", &inner_arg]).await;
            }
            std::fs::write(inner.join("notes.txt"), "work").unwrap();
            assert_eq!(git(&fx.wt, &["status", "--porcelain"]).await, "");

            let removal = fx.remove().await;

            let case = format!("deep: {deep}, linked: {linked}");
            assert!(matches!(removal, WorktreeRemoval::Kept(_)), "{case}");
            assert!(inner.join("notes.txt").exists(), "{case}");
            if !linked {
                std::fs::remove_file(inner.join("notes.txt")).unwrap();
                assert_eq!(fx.remove().await, WorktreeRemoval::Removed, "{case}");
            }
        }
    }
}

/// Removing the submodule's repository would break it, and it may have the
/// only reference to a commit.
#[tokio::test]
async fn a_submodules_worktree_elsewhere_keeps_the_worktree() {
    let fx = Fx::new().await;
    let sub = fx.with_submodule().await;
    let elsewhere = fx.root.join("elsewhere");
    let arg = elsewhere.to_string_lossy().into_owned();
    git(&sub, &["worktree", "add", "--detach", &arg]).await;
    git(&elsewhere, &["commit", "--allow-empty", "-m", "loose"]).await;

    let commits = WorktreeRemoval::Kept(KeptWhy::UnsavedCommits);
    assert_eq!(fx.remove().await, commits);
    git(&elsewhere, &["log", "-1"]).await;

    git(&sub, &["worktree", "remove", "--force", &arg]).await;
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

/// The worktree is removed by force only if each submodule's directory was
/// accounted for.
#[tokio::test]
async fn a_submodule_that_cannot_be_accounted_for_keeps_the_worktree() {
    let keeps = async |fx: &Fx, what: &str| {
        let removal = fx.remove().await;
        assert!(
            matches!(removal, WorktreeRemoval::Kept(_)),
            "{what}: {removal:?}"
        );
        assert!(fx.wt.join("config.toml").exists(), "{what}");
    };

    let fx = Fx::new().await;
    let sub = fx.with_submodule().await;
    std::fs::write(sub.join(".git"), "gitdir: /nowhere\n").unwrap();
    keeps(&fx, "its repository is not found").await;
    std::fs::remove_file(sub.join(".git")).unwrap();
    keeps(&fx, "it has no repository").await;
    std::fs::remove_dir_all(&sub).unwrap();
    std::fs::write(&sub, "work").unwrap();
    keeps(&fx, "a file is in its place").await;

    // Git has a repository for it that is not one.
    let fx = Fx::new().await;
    fx.with_submodule().await;
    let modules = modules_dir(&fx.wt.to_string_lossy()).await.unwrap();
    std::fs::write(modules.join("vendor/stray"), "x").unwrap();
    keeps(&fx, "something else is among the repositories").await;
}

/// Its files are elsewhere, so nothing here says what became of them.
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_in_a_submodules_place_keeps_the_worktree() {
    for parent in [false, true] {
        let fx = Fx::new().await;
        fx.with_submodule().await;
        let place = fx.wt.join(if parent { "vendor" } else { "vendor/lib" });
        let moved = fx.root.join("moved");
        std::fs::rename(&place, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &place).unwrap();
        let at = submodule_at(&fx.wt.to_string_lossy(), "vendor/lib").await;
        assert!(matches!(at, Ok(Submodule::Unaccounted)), "parent: {parent}");
        let removal = fx.remove().await;
        assert!(matches!(removal, WorktreeRemoval::Kept(_)), "{removal:?}");
    }
}

/// Of all errors, only one in an ignored repository lets the rest be cleaned.
#[tokio::test]
async fn an_ignored_clone_that_cannot_be_checked_keeps_the_worktree() {
    let fx = Fx::new().await;
    fx.with_submodule().await;
    std::fs::write(fx.wt.join(".gitignore"), "cache/\n").unwrap();
    git(&fx.wt, &["add", ".gitignore"]).await;
    git(&fx.wt, &["commit", "-m", "ignore"]).await;
    let clone = fx.wt.join("cache/clone");
    let arg = clone.to_string_lossy().into_owned();
    git(&fx.root, &["clone", "origin", &arg]).await;
    std::fs::write(clone.join(".git/index"), "garbage").unwrap();

    let nested = WorktreeRemoval::Kept(KeptWhy::NestedWorktree(arg));
    assert_eq!(fx.remove().await, nested);
    assert!(clone.join(".git").exists());
}

/// Taken out of the index but still on disk, and ignored.
#[tokio::test]
async fn work_in_a_submodule_that_was_dropped_keeps_the_worktree() {
    let fx = Fx::new().await;
    let sub = fx.with_submodule().await;
    git(&fx.wt, &["rm", "--cached", "vendor/lib"]).await;
    std::fs::write(fx.wt.join(".gitignore"), "vendor/\n").unwrap();
    git(&fx.wt, &["commit", "-am", "drop it"]).await;
    std::fs::write(sub.join("notes.txt"), "work").unwrap();
    assert_eq!(git(&fx.wt, &["status", "--porcelain"]).await, "");

    let removal = fx.remove().await;
    let nested = sub.to_string_lossy().into_owned();
    let nested = WorktreeRemoval::Kept(KeptWhy::NestedWorktree(nested));
    assert_eq!(removal, nested);
    std::fs::remove_file(sub.join("notes.txt")).unwrap();
    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

/// `git worktree remove` deletes ignored directories, clones and all.
#[tokio::test]
async fn an_ignored_clone_keeps_the_worktree_only_for_unsaved_work() {
    let fx = Fx::new().await;
    let origin = fx.root.join("origin");
    git(&fx.root, &["clone", &fx.repo, "origin"]).await;
    let target = fx.wt.join("target");
    std::fs::create_dir(&target).unwrap();
    git(&target, &["clone", &origin.to_string_lossy(), "dep"]).await;
    let dep = target.join("dep");
    std::fs::write(target.join("big.o"), "x").unwrap();

    // One in the clone's own ignored directory counts too.
    std::fs::create_dir(dep.join("target")).unwrap();
    git(&dep.join("target"), &["init", "-b", "main", "own project"]).await;
    let own = dep.join("target/own project");
    git(&own, &["commit", "--allow-empty", "-m", "work"]).await;
    let nested = |path: &Path| {
        let path = path.to_string_lossy().into_owned();
        WorktreeRemoval::Kept(KeptWhy::NestedWorktree(path))
    };
    assert_eq!(fx.remove().await, nested(&own), "a commit without a remote");
    assert!(own.join(".git").exists());
    assert!(!target.join("big.o").exists());
    std::fs::remove_dir_all(&own).unwrap();

    std::fs::write(dep.join("notes.txt"), "work").unwrap();
    assert_eq!(fx.remove().await, nested(&dep), "an untracked file");
    std::fs::remove_file(dep.join("notes.txt")).unwrap();

    assert_eq!(fx.remove().await, WorktreeRemoval::Removed);
}

#[tokio::test]
async fn a_locked_worktree_is_left_as_it_is() {
    let fx = Fx::new().await;
    fx.with_submodule().await;
    std::fs::write(fx.wt.join(".env"), "x\n").unwrap();
    git(&fx.wt, &["worktree", "lock", "."]).await;

    let removal = fx.remove().await;

    let WorktreeRemoval::Kept(KeptWhy::NotRemoved(why)) = &removal else {
        panic!("{removal:?}");
    };
    assert!(why.contains("locked"), "{why}");
    assert!(fx.wt.join(".env").exists());
}

/// Git drops its record of the worktree even if it can't delete all files.
#[cfg(unix)]
#[tokio::test]
async fn the_rest_of_a_partial_removal_is_not_a_kept_worktree() {
    use std::os::unix::fs::PermissionsExt;

    let fx = Fx::new().await;
    let stuck = fx.wt.join("target");
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("big.o"), "x").unwrap();
    let mode = |m| std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let removal = fx.remove().await;
    let left = stuck.join("big.o").exists();
    mode(0o755);
    if !left {
        return; // root ignores the permissions
    }

    assert!(
        matches!(removal, WorktreeRemoval::Leftover(_)),
        "{removal:?}"
    );
    let survivor = surviving_worktree(&fx.repo, &fx.wt, "feature").await;
    assert!(matches!(survivor, Survivor::Stray(_)));
}

#[tokio::test]
async fn a_worktree_left_in_a_rebase_says_how_to_go_on() {
    let fx = Fx::new().await;
    std::fs::write(fx.wt.join("config.toml"), "theirs\n").unwrap();
    git(&fx.wt, &["commit", "-am", "theirs"]).await;
    let repo = PathBuf::from(&fx.repo);
    std::fs::write(repo.join("config.toml"), "ours\n").unwrap();
    git(&repo, &["commit", "-am", "ours"]).await;
    let rebase = [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@e",
        "-c",
        "commit.gpgsign=false",
        "rebase",
        "main",
    ];
    run_git(&fx.wt.to_string_lossy(), &rebase)
        .await
        .unwrap_err();

    let removal = fx.remove().await;
    assert_eq!(removal, WorktreeRemoval::Kept(KeptWhy::UncommittedFiles));
    let Survivor::NotOurs(why) = surviving_worktree(&fx.repo, &fx.wt, "feature").await else {
        panic!("taken for the branch's worktree");
    };
    assert!(why.contains("git rebase --abort"), "{why}");

    git(&fx.wt, &["rebase", "--abort"]).await;
    let survivor = surviving_worktree(&fx.repo, &fx.wt, "feature").await;
    assert!(matches!(survivor, Survivor::Ours(_)));
}
