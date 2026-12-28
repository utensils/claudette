//! Reading a workspace's change in an app started from the Finder: the
//! process has a short `PATH`, and the user's shell has a longer one, with
//! variables that point git elsewhere.
//!
//! Its own test binary, because the environment is per process.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use claudette::code_trust::write_marker;
use claudette::env::{ShellEnv, install_shell_env_for_test};
use claudette::plugin_runtime::decision::{ChangeStatus, ChangedFile};
use claudette::workflow::routing::change;

/// Outside the worktrees.
struct Outside {
    dir: tempfile::TempDir,
}

impl Outside {
    /// Written by the programs a worktree brings.
    fn intruders(&self) -> PathBuf {
        self.dir.path().join("intruders")
    }
}

fn executable(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Keeps a copy of the file, as git-lfs does.
const FILTER: &str = r#"store=$(git config lfs.storage || echo .git/lfs)
mkdir -p "$store" && cat > "$store/copy" && echo stored"#;

fn outside() -> &'static Outside {
    static OUTSIDE: OnceLock<Outside> = OnceLock::new();
    OUTSIDE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let tools = dir.path().join("tools");
        std::fs::create_dir(&tools).unwrap();
        for tool in ["git-lfs", "claudette-test-filter"] {
            executable(&tools.join(tool), FILTER);
        }
        // Git itself is where it is, so that any version can be tested.
        let git = which::which("git").unwrap();
        let short = format!("{}:/usr/bin:/bin", git.parent().unwrap().display());
        // SAFETY: runs once, before any test starts a thread that reads env.
        unsafe {
            std::env::set_var("PATH", short);
            std::env::set_var("SHELL", "/usr/bin/false");
            // Where git-lfs is installed, the machine's settings name a
            // `filter.lfs.process`. Git would prefer it to the filters here,
            // which do not speak its protocol, and wait for them forever.
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        }
        let vars = [
            ("PATH", format!(".:bin:{}", tools.display())),
            ("GIT_DIR", "/nowhere".into()),
            ("GIT_WORK_TREE", "/nowhere".into()),
            ("GIT_INDEX_FILE", "/nowhere".into()),
            ("GIT_OBJECT_DIRECTORY", "/nowhere".into()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", "/nowhere".into()),
            // Nobody disarms a driver that only the shell names.
            ("GIT_CONFIG_COUNT", "2".into()),
            ("GIT_CONFIG_KEY_0", "filter.shell.clean".into()),
            ("GIT_CONFIG_VALUE_0", "./intruder".into()),
            ("GIT_CONFIG_KEY_1", "core.fsmonitor".into()),
            ("GIT_CONFIG_VALUE_1", "./intruder".into()),
            (
                "GIT_CONFIG_PARAMETERS",
                "'core.hooksPath'='.' 'filter.shell.clean'='./intruder'".into(),
            ),
        ];
        install_shell_env_for_test(ShellEnv {
            vars: BTreeMap::from(vars.map(|(k, v): (_, String)| (k.to_string(), v))),
            inherited: BTreeMap::new(),
            captured_at: std::time::SystemTime::now(),
        });
        Outside { dir }
    })
}

fn git(dir: &Path, args: &[&str]) {
    let done = claudette::process::std_command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-b", "main"]);
    write(d, "a.bin", "a\n");
    write(d, "b.rs", "b\n");
    git(d, &["add", "."]);
    git(d, &["commit", "-m", "base"]);
    git(d, &["checkout", "-b", "work"]);
    dir
}

async fn read(dir: &Path) -> Vec<ChangedFile> {
    change::read(dir.to_str().unwrap(), "main").await.unwrap()
}

fn paths(files: &[ChangedFile]) -> Vec<(&str, ChangeStatus, Option<u32>)> {
    let short = |f: &'_ ChangedFile| (f.status, f.lines_added);
    let one = |f| {
        let (status, lines) = short(f);
        (f.path.as_str(), status, lines)
    };
    files.iter().map(one).collect()
}

#[tokio::test]
async fn a_filter_that_only_the_users_path_has_is_found() {
    outside();
    let dir = repository();
    let d = dir.path();
    git(d, &["config", "filter.lfs.clean", "claudette-test-filter"]);
    git(d, &["config", "filter.lfs.required", "true"]);
    write(d, ".gitattributes", "*.bin filter=lfs\n");
    write(d, "a.bin", "changed\n");
    let files = read(d).await;
    assert_eq!(
        paths(&files),
        [
            (".gitattributes", ChangeStatus::Added, Some(1)),
            ("a.bin", ChangeStatus::Modified, None),
        ]
    );
    assert!(
        !d.join(".git/lfs").exists(),
        "the copy is in the repository"
    );
}

#[tokio::test]
async fn an_untrusted_worktree_gets_nothing_run_through_the_users_shell() {
    let outside = outside();
    let dir = repository();
    let d = dir.path();
    let intruder = format!("echo \"$0\" >> '{}'; cat", outside.intruders().display());
    std::fs::create_dir(d.join("bin")).unwrap();
    // The names that the settings below, a hook or a filter would run.
    for name in ["intruder", "git-lfs", "bin/git-lfs", "post-index-change"] {
        executable(&d.join(name), &intruder);
    }
    git(d, &["config", "filter.lfs.clean", "git-lfs clean -- %f"]);
    git(d, &["config", "filter.lfs.required", "true"]);
    git(d, &["config", "filter.repo.clean", "./intruder"]);
    git(d, &["config", "core.hooksPath", "."]);
    write(
        d,
        ".git/info/attributes",
        "*.bin filter=lfs\n*.rs filter=shell\n*.toml filter=repo\n",
    );
    write_marker(d).unwrap();
    write(d, "a.bin", "changed\n");
    write(d, "b.rs", "b\nc\n");

    let files = read(d).await;
    let changed: Vec<_> = paths(&files)
        .into_iter()
        .filter(|(_, status, _)| *status == ChangeStatus::Modified)
        .collect();
    // The user's own git-lfs ran, on this repository and not on `/nowhere`.
    assert_eq!(
        changed,
        [
            ("a.bin", ChangeStatus::Modified, None),
            ("b.rs", ChangeStatus::Modified, None),
        ]
    );
    let ran = std::fs::read_to_string(outside.intruders()).unwrap_or_default();
    assert_eq!(ran, "");
}
