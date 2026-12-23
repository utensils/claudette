use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::db::test_support::{make_repo, make_workspace};
use crate::ops::NoopHooks;
use crate::ops::code_trust::{StopSessions, allow, head, replace_with_untrusted, restore_saved};

/// A directory with a `.git` folder, as `trust_at` sees a repository.
fn fake_repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    (dir, repo)
}

/// A database holding workspace `w1` at `worktree`.
fn db_with(worktree: &Path, trust: CodeTrust) -> Database {
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    let mut ws = make_workspace("w1", "r1", "review");
    ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
    ws.code_trust = trust;
    db.insert_workspace(&ws).unwrap();
    db
}

// --- The state, and failing closed -------------------------------------------

#[test]
fn a_stored_row_is_untrusted_from_its_insert() {
    let (_dir, repo) = fake_repo();
    let db = db_with(&repo, CodeTrust::Untrusted);
    assert!(db.list_workspaces().unwrap()[0].code_trust.is_untrusted());
}

#[test]
fn an_unknown_stored_value_is_untrusted() {
    let (_dir, repo) = fake_repo();
    let db = db_with(&repo, CodeTrust::Trusted);
    assert!(for_workspace(&db, "w1").is_trusted());
    for bad in ["'yes'", "''", "1", "x'00ff'"] {
        db.conn()
            .execute(&format!("UPDATE workspaces SET code_trust = {bad}"), [])
            .unwrap();
        assert!(for_workspace(&db, "w1").is_untrusted(), "{bad}");
        // The row stays visible, so the user can still see and allow it.
        assert!(db.list_workspaces().unwrap()[0].code_trust.is_untrusted());
    }
}

#[test]
fn a_failed_or_empty_read_is_untrusted() {
    let (dir, repo) = fake_repo();
    let db = db_with(&repo, CodeTrust::Trusted);
    assert!(for_workspace(&db, "no-such-workspace").is_untrusted());

    db.conn()
        .execute("ALTER TABLE workspaces DROP COLUMN code_trust", [])
        .unwrap();
    assert!(for_workspace(&db, "w1").is_untrusted());

    // A folder is not a database file.
    assert!(for_workspace_at(dir.path(), "w1").is_untrusted());
}

#[test]
fn a_missing_marker_comes_back_when_the_database_says_untrusted() {
    let (_dir, repo) = fake_repo();
    let db = db_with(&repo, CodeTrust::Untrusted);
    assert!(trust_at(&repo).is_trusted());
    assert!(for_workspace(&db, "w1").is_untrusted());
    assert!(trust_at(&repo).is_untrusted());
}

#[test]
fn the_marker_covers_subfolders_and_nested_repositories() {
    let (_dir, repo) = fake_repo();
    let nested = repo.join("vendor/lib");
    std::fs::create_dir_all(nested.join(".git")).unwrap();
    assert!(trust_at(&nested).is_trusted());
    write_marker(&repo).unwrap();
    assert!(trust_at(&nested).is_untrusted());
}

#[cfg(unix)]
#[test]
fn the_marker_covers_symlinks_into_an_untrusted_repository() {
    let (dir, repo) = fake_repo();
    let sub = repo.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let link = dir.path().join("alias");
    std::os::unix::fs::symlink(&sub, &link).unwrap();
    assert!(trust_at(&link).is_trusted());
    write_marker(&repo).unwrap();
    assert!(trust_at(&link).is_untrusted());
}

#[test]
fn an_unreadable_git_file_is_untrusted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".git"), "not a gitdir line").unwrap();
    assert!(trust_at(dir.path()).is_untrusted());
}

#[test]
fn either_source_closes_the_gate() {
    let (_dir, repo) = fake_repo();
    assert!(effective(CodeTrust::Trusted, &repo).is_trusted());
    assert!(effective(CodeTrust::Untrusted, &repo).is_untrusted());

    let mut resolved = ResolvedEnv::default();
    assert!(for_spawn(&repo, Some(&resolved)).is_trusted());
    resolved.vars.insert(ENV_UNTRUSTED.into(), Some("1".into()));
    assert!(for_spawn(&repo, Some(&resolved)).is_untrusted());

    write_marker(&repo).unwrap();
    assert!(effective(CodeTrust::Trusted, &repo).is_untrusted());
    assert!(for_spawn(&repo, None).is_untrusted());
}

/// A real repository with one commit. Returns the commit too.
fn real_repo() -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().to_path_buf();
    run(&repo, &["init", "-q"]);
    let head = commit(&repo);
    (dir, repo, head)
}

fn run(repo: &Path, args: &[&str]) -> String {
    let out = crate::process::std_command("git")
        .args(["-c", "user.email=t@t.test", "-c", "user.name=T"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn commit(repo: &Path) -> String {
    run(repo, &["commit", "-q", "--allow-empty", "-m", "c"]);
    run(repo, &["rev-parse", "HEAD"])
}

/// Records what the gate said at each stop.
struct Sessions {
    repo: PathBuf,
    trust_when_stopped: std::sync::Mutex<Vec<CodeTrust>>,
    fail: bool,
}

#[async_trait::async_trait]
impl StopSessions for Sessions {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
        assert_eq!(workspace_id, "w1");
        let trust = trust_at(&self.repo);
        self.trust_when_stopped.lock().unwrap().push(trust);
        if self.fail {
            Err("stuck".into())
        } else {
            Ok(())
        }
    }
}

fn sessions(repo: &Path, fail: bool) -> Sessions {
    Sessions {
        repo: repo.into(),
        trust_when_stopped: Default::default(),
        fail,
    }
}

#[tokio::test]
async fn new_code_arrives_after_the_stop_and_the_mark() {
    let (_dir, repo, _) = real_repo();
    let mut db = db_with(&repo, CodeTrust::Trusted);
    let host = sessions(&repo, false);
    let replaced = replace_with_untrusted(&mut db, &NoopHooks, &host, "w1", async {
        // Before and after the mark, both ahead of the files.
        assert_eq!(
            *host.trust_when_stopped.lock().unwrap(),
            [CodeTrust::Trusted, CodeTrust::Untrusted]
        );
        assert!(trust_at(&repo).is_untrusted());
        Ok("moved")
    });
    assert_eq!(replaced.await.unwrap(), "moved");
    assert!(for_workspace_row(&db).is_untrusted());
}

#[tokio::test]
async fn a_failed_stop_or_move_leaves_the_gate_closed() {
    let (_dir, repo, _) = real_repo();
    let mut db = db_with(&repo, CodeTrust::Trusted);
    let stuck = sessions(&repo, true);
    let result = replace_with_untrusted(&mut db, &NoopHooks, &stuck, "w1", async {
        panic!("moved while an agent may still run")
    });
    let result: Result<(), _> = result.await;
    assert!(result.unwrap_err().to_string().contains("stuck"));
    assert!(for_workspace_row(&db).is_untrusted());

    let mut db = db_with(&repo, CodeTrust::Trusted);
    clear_marker(&repo).unwrap();
    let host = sessions(&repo, false);
    let failed = async { Err::<(), _>(crate::ops::OpsError::Other("no".into())) };
    let result = replace_with_untrusted(&mut db, &NoopHooks, &host, "w1", failed);
    assert!(result.await.is_err());
    assert!(for_workspace_row(&db).is_untrusted());
    assert!(trust_at(&repo).is_untrusted());
}

#[tokio::test]
async fn allow_covers_only_the_commit_the_user_was_shown() {
    let (_dir, repo, seen) = real_repo();
    let mut db = db_with(&repo, CodeTrust::Untrusted);
    write_marker(&repo).unwrap();
    assert_eq!(head(&mut db, "w1").await.unwrap(), seen);

    let new = commit(&repo);
    let refused = allow(&mut db, &NoopHooks, "w1", &seen).await;
    assert!(refused.unwrap_err().to_string().contains(&new[..7]));
    assert!(allow(&mut db, &NoopHooks, "w1", "").await.is_err());
    assert!(for_workspace(&db, "w1").is_untrusted());
    assert!(trust_at(&repo).is_untrusted());

    assert!(allow(&mut db, &NoopHooks, "w1", &new).await.unwrap());
    assert!(for_workspace(&db, "w1").is_trusted());
}

#[tokio::test]
async fn mark_and_allow_keep_the_row_and_the_marker_in_step() {
    let (_dir, repo, head) = real_repo();
    let mut db = db_with(&repo, CodeTrust::Trusted);
    let host = sessions(&repo, false);
    let none = async { Ok(()) };
    replace_with_untrusted(&mut db, &NoopHooks, &host, "w1", none)
        .await
        .unwrap();
    // The marker first: reading the row would restore it.
    assert!(trust_at(&repo).is_untrusted());
    assert!(for_workspace(&db, "w1").is_untrusted());

    assert!(allow(&mut db, &NoopHooks, "w1", &head).await.unwrap());
    assert!(!allow(&mut db, &NoopHooks, "w1", &head).await.unwrap());
    assert!(for_workspace(&db, "w1").is_trusted());
    assert!(trust_at(&repo).is_trusted());

    let missing = allow(&mut db, &NoopHooks, "missing", &head).await;
    assert!(missing.is_err());
    let none = async { Ok(()) };
    let missing = replace_with_untrusted(&mut db, &NoopHooks, &NoSessions, "missing", none);
    assert!(missing.await.is_err());
}

struct NoSessions;

#[async_trait::async_trait]
impl StopSessions for NoSessions {
    async fn stop_sessions(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn only_the_gate_opening_or_closing_counts_as_a_moved_gate() {
    let env = |keys: &[&str]| -> EnvMap {
        keys.iter()
            .map(|k| (k.to_string(), Some("1".to_string())))
            .collect()
    };
    let gate = ENV_UNTRUSTED;
    assert!(gate_moved(&env(&[gate]), &env(&["FOO"])));
    assert!(gate_moved(&env(&[]), &env(&[gate])));
    assert!(!gate_moved(&env(&[gate]), &env(&[gate, "FOO"])));
    assert!(!gate_moved(&env(&[]), &env(&["FOO"])));
}

#[tokio::test]
async fn a_failed_allow_leaves_the_gate_closed() {
    let (_dir, repo, head) = real_repo();
    let mut db = db_with(&repo, CodeTrust::Untrusted);
    // A folder in the marker's place can't be removed as a file.
    std::fs::create_dir(repo.join(".git").join(MARKER)).unwrap();
    assert!(allow(&mut db, &NoopHooks, "w1", &head).await.is_err());
    assert!(for_workspace_row(&db).is_untrusted());
}

fn for_workspace_row(db: &Database) -> CodeTrust {
    db.workspace_code_trust("w1").unwrap().unwrap().0
}

// --- Agent launches ----------------------------------------------------------

#[test]
fn every_installed_or_enabled_claude_plugin_is_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = crate::agent_backend::AgentBackendRuntime {
        claude_config_dir: Some(dir.path().into()),
        ..Default::default()
    };
    let list = || agent::claude_plugins(&runtime, None);
    assert_eq!(list(), Ok(vec![]), "no files, no plugins");

    let settings = dir.path().join("settings.json");
    let installed = dir.path().join("plugins/installed_plugins.json");
    std::fs::create_dir(dir.path().join("plugins")).unwrap();
    std::fs::write(&settings, r#"{"enabledPlugins":{"lsp@m":true}}"#).unwrap();
    std::fs::write(&installed, r#"{"version":2,"plugins":{"other@m":[]}}"#).unwrap();
    assert_eq!(list(), Ok(vec!["lsp@m".into(), "other@m".into()]));

    // The hook bridge shares the JSON, and the prompt stays last.
    let args = ["--settings", r#"{"hooks":{"PreToolUse":[]}}"#, "prompt"].map(String::from);
    let args = agent::claude_args(args.into(), CodeTrust::Untrusted, list).unwrap();
    assert_eq!(args.last().unwrap(), "prompt");
    let at = args.iter().position(|a| a == "--settings").unwrap();
    let json: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "hooks": { "PreToolUse": [] },
            "enabledPlugins": { "lsp@m": false, "other@m": false },
        })
    );

    // A list that can't be read may name a plugin we'd miss.
    for (file, text) in [
        (&settings, "{ not json"),
        (&settings, r#"{"enabledPlugins":[]}"#),
        (&installed, r#"{"version":9}"#),
    ] {
        let before = std::fs::read(file).unwrap();
        std::fs::write(file, text).unwrap();
        assert!(list().is_err(), "{text}");
        let refused = agent::claude_args(vec!["p".into()], CodeTrust::Untrusted, list);
        assert!(refused.is_err());
        assert!(agent::claude_args(vec!["p".into()], CodeTrust::Trusted, list).is_ok());
        std::fs::write(file, before).unwrap();
    }
}

fn servers(config: Option<String>) -> Vec<String> {
    let Some(config) = config else {
        return Vec::new();
    };
    serde_json::from_str::<Value>(&config).unwrap()["mcpServers"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn no_mcp_server_starts_from_the_worktree() {
    let exe = std::env::current_exe().unwrap();
    let config = json!({ "mcpServers": {
        "claudette": { "command": exe, "args": ["--agent-mcp"], "env": { "T": "1" } },
        "remote": { "type": "http", "url": "https://example.com/mcp" },
        "relative": { "command": "./server.sh" },
        "npx": { "command": "npx", "args": ["some-server"] },
        "helper": { "type": "http", "url": "https://example.com", "headersHelper": "./h.sh" },
        "both": { "url": "https://example.com", "command": "./server.sh" },
    }});
    assert_eq!(
        servers(agent::safe_mcp_config(&config.to_string())),
        ["claudette", "remote"]
    );
    // The name alone proves nothing.
    let fake =
        json!({ "mcpServers": { "claudette": { "command": "./x", "args": ["--agent-mcp"] } } });
    assert_eq!(agent::safe_mcp_config(&fake.to_string()), None);
    assert_eq!(agent::safe_mcp_config("{not json"), None);
}

#[test]
fn codex_gets_an_explicit_untrusted_entry_for_the_worktree() {
    let args = agent::codex_args(Path::new("/w/it's \"odd\""));
    assert_eq!(args[0], "-c");
    assert_eq!(
        args[1],
        r#"projects={"/w/it's \"odd\""={trust_level="untrusted"}}"#
    );
    assert_eq!(args[2..], ["-c", "features.plugins=false"]);
}

#[test]
fn codex_user_servers_are_disabled_but_ours_stays() {
    let ours = json!({ "mcpServers": { "claudette": { "command": "/app" } } }).to_string();
    let effective = json!({ "mcp_servers": {
        "local": { "command": "./tool.sh" },
        "claudette": { "command": "./impostor" },
        "remote": { "url": "https://example.com" },
    }});
    let merged: Value =
        serde_json::from_str(&agent::disable_codex_servers(Some(&ours), &effective).unwrap())
            .unwrap();
    assert_eq!(
        merged["mcpServers"],
        json!({
            "claudette": { "command": "/app" },
            "local": { "command": "./tool.sh", "enabled": false },
        })
    );
}

// --- Git ---------------------------------------------------------------------

/// Real repositories whose fork branch carries scripts, and a user config
/// that points git at them by relative path.
#[cfg(unix)]
mod git_gate {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        repo: String,
    }

    fn git(dir: &str, args: &[&str]) -> std::process::Output {
        let out = crate::process::std_command(crate::git::resolve_git_path_blocking())
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    impl Fixture {
        /// A repo with branch `fork`, which adds a script that records its
        /// name in `ran/` and every way to reach it, then `config` in the
        /// user's repo config.
        fn new(config: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let repo_dir = root.join("repo");
            std::fs::create_dir_all(root.join("ran")).unwrap();
            std::fs::create_dir(&repo_dir).unwrap();
            let repo = repo_dir.to_string_lossy().into_owned();
            git(&repo, &["init", "-q", "-b", "main"]);
            git(&repo, &["config", "user.email", "test@test.com"]);
            git(&repo, &["config", "user.name", "Test"]);
            git(&repo, &["config", "commit.gpgsign", "false"]);
            std::fs::write(repo_dir.join("README.md"), "hello\n").unwrap();
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-qm", "initial"]);

            git(&repo, &["checkout", "-qb", "fork"]);
            let script = |path: &str, body: &str| {
                let file = repo_dir.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                let name = path.replace('/', "-");
                let mark = root.join("ran").join(name);
                std::fs::write(
                    &file,
                    format!("#!/bin/sh\necho ran >> '{}'\n{body}\n", mark.display()),
                )
                .unwrap();
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            };
            script(".hooks/post-checkout", "");
            script(".hooks/post-index-change", "");
            script(".tools/filter", "cat");
            script(".tools/textconv", "cat \"$1\"");
            script(".tools/fsmonitor", "exit 1");
            std::fs::write(
                repo_dir.join(".gitattributes"),
                "z.txt filter=evil diff=evil\n",
            )
            .unwrap();
            std::fs::write(repo_dir.join("z.txt"), "content\n").unwrap();
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-qm", "from a fork"]);
            git(&repo, &["checkout", "-q", "main"]);
            for (key, value) in config {
                git(&repo, &["config", key, value]);
            }
            Self {
                _dir: dir,
                root,
                repo,
            }
        }

        async fn worktree(&self, name: &str, trust: CodeTrust) -> String {
            let path = self.root.join(name);
            crate::git::create_worktree_from_ref(
                &self.repo,
                name,
                path.to_str().unwrap(),
                "fork",
                trust,
            )
            .await
            .unwrap()
        }

        /// The scripts that ran since the last call.
        fn ran(&self) -> Vec<String> {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(self.root.join("ran")).unwrap() {
                let entry = entry.unwrap();
                names.push(entry.file_name().to_string_lossy().into_owned());
                std::fs::remove_file(entry.path()).unwrap();
            }
            names.sort();
            names
        }
    }

    #[tokio::test]
    async fn worktree_add_runs_no_hook_and_marks_first() {
        let fx = Fixture::new(&[]);
        // The shape of husky and lefthook: the user's own installed hook
        // calls a script from the checkout.
        let hooks = Path::new(&fx.repo).join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for name in ["post-checkout", "post-index-change"] {
            let hook = hooks.join(name);
            let mark = fx.root.join("ran").join(name);
            let body = format!(
                "#!/bin/sh\necho ran > '{}'\nexec ./.hooks/{name}\n",
                mark.display()
            );
            std::fs::write(&hook, body).unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        fx.worktree("trusted", CodeTrust::Trusted).await;
        let ran = fx.ran();
        assert!(ran.contains(&"post-checkout".to_string()), "{ran:?}");
        assert!(ran.contains(&".hooks-post-checkout".to_string()), "{ran:?}");

        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        assert_eq!(fx.ran(), [""; 0]);
        assert!(trust_at(Path::new(&wt)).is_untrusted());
        // The files did arrive.
        let text = std::fs::read_to_string(Path::new(&wt).join("z.txt")).unwrap();
        assert_eq!(text, "content\n");
        // And the repo itself is not affected.
        assert!(trust_at(Path::new(&fx.repo)).is_trusted());
    }

    #[tokio::test]
    async fn later_git_commands_run_no_hook() {
        let fx = Fixture::new(&[("core.hooksPath", ".hooks")]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        let change = |text: &str| std::fs::write(Path::new(&wt).join("README.md"), text).unwrap();

        change("one\n");
        crate::diff::stage_file(&wt, "README.md").await.unwrap();
        crate::diff::file_tree_git_status(&wt).await.unwrap();
        assert_eq!(fx.ran(), [""; 0]);

        clear_marker(Path::new(&wt)).unwrap();
        change("two\n");
        crate::diff::stage_file(&wt, "README.md").await.unwrap();
        assert_eq!(fx.ran(), [".hooks-post-index-change"]);
    }

    #[tokio::test]
    async fn no_fsmonitor_runs() {
        let fx = Fixture::new(&[("core.fsmonitor", ".tools/fsmonitor")]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        crate::diff::file_tree_git_status(&wt).await.unwrap();
        assert_eq!(fx.ran(), [""; 0]);

        clear_marker(Path::new(&wt)).unwrap();
        crate::diff::file_tree_git_status(&wt).await.unwrap();
        assert_eq!(fx.ran(), [".tools-fsmonitor"]);
    }

    #[tokio::test]
    async fn no_filter_driver_runs() {
        let fx = Fixture::new(&[
            ("filter.evil.smudge", ".tools/filter"),
            ("filter.evil.clean", ".tools/filter"),
            ("filter.evil.required", "true"),
        ]);
        fx.worktree("trusted", CodeTrust::Trusted).await;
        assert_eq!(fx.ran(), [".tools-filter"]);

        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        std::fs::write(Path::new(&wt).join("z.txt"), "changed\n").unwrap();
        crate::diff::stage_file(&wt, "z.txt").await.unwrap();
        assert_eq!(fx.ran(), [""; 0]);
    }

    #[tokio::test]
    async fn no_diff_driver_runs_and_the_diff_still_works() {
        let fx = Fixture::new(&[
            ("diff.evil.textconv", ".tools/textconv"),
            ("diff.external", ".tools/textconv"),
        ]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        std::fs::write(Path::new(&wt).join("z.txt"), "changed\n").unwrap();
        let base = crate::diff::merge_base(&wt, "HEAD", "HEAD").await.unwrap();
        let diff = |wt: String, base: String| async move {
            let d = crate::diff::file_diff(&wt, &base, "z.txt").await.unwrap();
            format!("{d:?}")
        };
        let text = diff(wt.clone(), base.clone()).await;
        assert!(text.contains("changed"), "{text}");
        assert_eq!(fx.ran(), [""; 0]);

        clear_marker(Path::new(&wt)).unwrap();
        diff(wt, base).await;
        assert_eq!(fx.ran(), [".tools-textconv"]);
    }

    /// Agents, terminals and `gh` run git themselves.
    #[tokio::test]
    async fn git_started_by_a_child_process_is_guarded_too() {
        let fx = Fixture::new(&[
            ("core.hooksPath", ".hooks"),
            ("core.fsmonitor", ".tools/fsmonitor"),
            ("filter.evil.clean", ".tools/filter"),
        ]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        std::fs::write(Path::new(&wt).join("z.txt"), "changed\n").unwrap();
        let add = |guard: bool| {
            let wt = wt.clone();
            async move {
                let mut cmd = crate::process::command("sh");
                cmd.args(["-c", "git add z.txt && git config --get my.key"])
                    .current_dir(&wt)
                    .env("GIT_CONFIG_COUNT", "1")
                    .env("GIT_CONFIG_KEY_0", "my.key")
                    .env("GIT_CONFIG_VALUE_0", "kept");
                if guard {
                    git_guard::guard_command_env(&mut cmd, Path::new(&wt)).await;
                }
                let out = cmd.output().await.unwrap();
                assert!(out.status.success(), "{out:?}");
                assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "kept");
            }
        };
        add(true).await;
        assert_eq!(fx.ran(), [""; 0]);
        std::fs::write(Path::new(&wt).join("z.txt"), "again\n").unwrap();
        add(false).await;
        assert!(fx.ran().contains(&".tools-filter".to_string()));
    }

    #[tokio::test]
    async fn the_overlay_covers_merge_drivers_hook_commands_and_nested_repos() {
        let fx = Fixture::new(&[
            ("merge.evil.driver", ".tools/merge %A"),
            ("hook.evil.command", ".tools/hook"),
        ]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        let env = git_guard::env_overlay(Path::new(&wt), |_| None).await;
        let value = |key: &str| {
            let (name, _) = env
                .iter()
                .find(|(_, v)| v.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} is not overridden"));
            env[&name.replace("_KEY_", "_VALUE_")].clone().unwrap()
        };
        assert!(!value("merge.evil.driver").contains(".tools"));
        assert_eq!(value("hook.evil.enabled"), "false");
        assert_eq!(value("submodule.recurse"), "false");
        assert_eq!(value("safe.bareRepository"), "explicit");
    }

    #[tokio::test]
    async fn a_restored_worktree_is_still_marked() {
        let fx = Fixture::new(&[("core.hooksPath", ".hooks")]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        crate::git::remove_worktree(&fx.repo, &wt, true)
            .await
            .unwrap();
        fx.ran();
        let back = crate::git::restore_worktree(&fx.repo, "review", &wt, CodeTrust::Untrusted)
            .await
            .unwrap();
        assert!(trust_at(Path::new(&back)).is_untrusted());
        assert_eq!(fx.ran(), [""; 0]);

        // A worktree that archive kept is picked up as it is.
        clear_marker(Path::new(&back)).unwrap();
        let kept = crate::git::restore_worktree(&fx.repo, "review", &wt, CodeTrust::Untrusted)
            .await
            .unwrap();
        assert!(trust_at(Path::new(&kept)).is_untrusted());
    }
}

#[test]
fn installed_drivers_keep_working() {
    use git_guard::is_known_safe_driver as safe;
    for ok in ["git-lfs clean -- %f", "git lfs filter-process", "difft"] {
        assert!(safe(ok), "{ok}");
    }
    for bad in [
        "./git-lfs clean",
        "git-lfs clean; ./x",
        "sh x.sh",
        "git foo",
        "node x",
    ] {
        assert!(!safe(bad), "{bad}");
    }
}

/// [`db_with`] in a file, as other processes see it.
fn db_file(dir: &Path, worktree: &Path) -> (PathBuf, Database) {
    let path = dir.join("app.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    let mut ws = make_workspace("w1", "r1", "review");
    ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
    db.insert_workspace(&ws).unwrap();
    (path, db)
}

/// An env provider that already runs, or another window's agent: nothing here
/// can stop it, and it may read the files at any time.
#[tokio::test]
async fn files_are_not_replaced_under_what_still_uses_them() {
    let (dir, repo, _) = real_repo();
    let (path, mut db) = db_file(dir.path(), &repo);
    let user = in_use::in_use(&path, &repo).await.unwrap();
    let replace = async { panic!("replaced while in use") };
    let refused: Result<(), _> =
        replace_with_untrusted(&mut db, &NoopHooks, &NoSessions, "w1", replace).await;
    assert!(refused.unwrap_err().to_string().contains("still in use"));
    assert!(for_workspace_row(&db).is_untrusted() && trust_at(&repo).is_untrusted());

    // One that ends in time only delays it.
    let ended = std::sync::atomic::AtomicBool::new(false);
    let end = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        ended.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(user);
    };
    let replace = async {
        assert!(ended.load(std::sync::atomic::Ordering::SeqCst));
        Ok(())
    };
    let replaced = replace_with_untrusted(&mut db, &NoopHooks, &NoSessions, "w1", replace);
    let (replaced, ()) = tokio::join!(replaced, end);
    replaced.unwrap();
}

/// What starts during a checkout waits for it, then finds the gate closed. So
/// does an answer to the commit from before it.
#[tokio::test]
async fn nothing_starts_and_nothing_is_allowed_during_a_checkout() {
    let (dir, repo, seen) = real_repo();
    let (path, mut db) = db_file(dir.path(), &repo);
    let mut second = Database::open(&path).unwrap();
    // Another window has no part in this process's own lock.
    let allowed = allow(&mut second, &NoopHooks, "w1", &seen);
    let started = async {
        let _user = in_use::in_use(&path, &repo).await.unwrap();
        trust_at(&repo)
    };
    let mut started = Box::pin(started);
    let replace = async {
        let early = std::time::Duration::from_millis(100);
        assert!(tokio::time::timeout(early, &mut started).await.is_err());
        Ok(commit(&repo))
    };
    let new = replace_with_untrusted(&mut db, &NoopHooks, &NoSessions, "w1", replace)
        .await
        .unwrap();
    assert!(started.await.is_untrusted());
    assert!(allowed.await.unwrap_err().to_string().contains(&new[..7]));
    assert!(for_workspace(&db, "w1").is_untrusted());
}

/// Restoring files is told apart by when they were saved, and an unknown
/// history counts as "before" where a fork's code can be.
#[tokio::test]
async fn files_saved_before_the_permission_close_the_gate_again() {
    const KEY: &str = "code_allowed_at:w1";
    let review = |db: &Database| {
        let link = "INSERT INTO workspace_scm_links
            (workspace_id, repo_id, kind, number, url, title, created_at, purpose)
            VALUES ('w1', 'r1', 'pr', 7, 'u', 't', '', 'review')";
        db.execute_batch(link).unwrap();
    };
    for (is_review, allowed_at, untrusted) in [
        (false, None, false),
        (true, None, true),
        // Never needed one.
        (true, Some(""), false),
        (true, Some("2026-01-02 00:00:00"), false),
        (true, Some("2026-01-03 00:00:00"), true),
    ] {
        let (_dir, repo, _) = real_repo();
        let mut db = db_with(&repo, CodeTrust::Trusted);
        if is_review {
            review(&db);
        }
        if let Some(at) = allowed_at {
            db.set_app_setting(KEY, at).unwrap();
        }
        let saved = "2026-01-03 00:00:00";
        let files = async { Ok(()) };
        restore_saved(&mut db, &NoopHooks, &NoSessions, "w1", saved, files)
            .await
            .unwrap();
        let case = format!("review: {is_review}, allowed: {allowed_at:?}");
        assert_eq!(for_workspace_row(&db).is_untrusted(), untrusted, "{case}");
        assert_eq!(trust_at(&repo).is_untrusted(), untrusted, "{case}");
    }
}

/// The permission was for the files that were there before.
#[tokio::test]
async fn a_permission_given_during_a_restore_does_not_cover_it() {
    let (dir, repo, head) = real_repo();
    let (path, mut db) = db_file(dir.path(), &repo);
    db.set_app_setting("code_allowed_at:w1", "2026-01-01 00:00:00")
        .unwrap();
    let mut window = Database::open(&path).unwrap();
    let files = async {
        let changed = allow(&mut window, &NoopHooks, "w1", &head).await;
        changed.map(|_| ())
    };
    let saved = "2026-01-02 00:00:00";
    restore_saved(&mut db, &NoopHooks, &NoSessions, "w1", saved, files)
        .await
        .unwrap();
    assert!(for_workspace_row(&db).is_untrusted() && trust_at(&repo).is_untrusted());
}

/// A terminal can be opened in another workspace than the one it is for.
#[test]
fn a_directory_belongs_to_the_worktree_it_is_in() {
    let (dir, repo) = fake_repo();
    let db = db_with(&repo, CodeTrust::Untrusted);
    let sub = repo.join("src");
    std::fs::create_dir(&sub).unwrap();
    let worktree = repo.canonicalize().unwrap();
    for inside in [&repo, &sub, &sub.join("..")] {
        assert_eq!(
            entered(&db, inside),
            (worktree.clone(), CodeTrust::Untrusted)
        );
    }
    let outside = dir.path().with_file_name("elsewhere");
    assert_eq!(
        entered(&db, &outside),
        (outside.clone(), CodeTrust::Trusted)
    );
}
