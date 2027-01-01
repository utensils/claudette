use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::db::test_support::{make_repo, make_workspace};
use crate::ops::NoopHooks;
use crate::ops::code_trust::{StopSessions, allow, head, replace_with_untrusted};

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

    /// Give the head of `wt` a signature, which its author can choose freely.
    fn sign_head(fx: &Fixture, wt: &str) {
        let raw = git(wt, &["cat-file", "commit", "HEAD"]).stdout;
        let raw = String::from_utf8(raw).unwrap();
        let (headers, message) = raw.split_once("\n\n").unwrap();
        let signature = "-----BEGIN PGP SIGNATURE-----\n \n x\n -----END PGP SIGNATURE-----";
        let object = fx.root.join("signed");
        let signed = format!("{headers}\ngpgsig {signature}\n\n{message}");
        std::fs::write(&object, signed).unwrap();
        let args = [
            "hash-object",
            "-t",
            "commit",
            "-w",
            object.to_str().unwrap(),
        ];
        let id = String::from_utf8(git(wt, &args).stdout).unwrap();
        git(wt, &["update-ref", "HEAD", id.trim()]);
    }

    /// The phone's commit list. `log.showSignature` makes `git log` check
    /// signatures, and the pull request's author can sign.
    #[tokio::test]
    async fn the_commit_list_runs_no_signature_program() {
        let fx = Fixture::new(&[
            ("log.showSignature", "true"),
            ("gpg.program", ".tools/filter"),
        ]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        sign_head(&fx, &wt);
        fx.ran();

        let log = crate::ops::changes::git_log_numstat(&wt, "main", 10)
            .await
            .unwrap();
        assert_eq!(fx.ran(), [""; 0]);
        assert!(
            log.starts_with('\x1e') && log.contains("from a fork"),
            "{log}"
        );
    }

    /// With signature checking on, a relative `gpg.program` is a file of the
    /// pull request: neither our own git commands nor a child's run it.
    #[tokio::test]
    async fn no_relative_signature_program_runs() {
        let fx = Fixture::new(&[
            ("log.showSignature", "true"),
            ("gpg.program", ".tools/filter"),
        ]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        sign_head(&fx, &wt);
        fx.ran();
        let log = |wt: String| async move {
            let mut own = git_guard::command_in(&wt).await.unwrap();
            let mut child = crate::process::command("git");
            child.current_dir(&wt);
            git_guard::guard_command_env(&mut child, Path::new(&wt)).await;
            for cmd in [&mut own, &mut child] {
                let out = cmd.args(["log", "-1", "--format=%s"]).output().await;
                let out = out.unwrap();
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                assert!(text.contains("from a fork"), "{out:?}");
            }
        };
        log(wt.clone()).await;
        assert_eq!(fx.ran(), [""; 0]);

        clear_marker(Path::new(&wt)).unwrap();
        log(wt).await;
        assert_eq!(fx.ran(), [".tools-filter"]);
    }

    /// The user's own program is not in the worktree, and signs there too.
    #[tokio::test]
    async fn an_absolute_signing_program_keeps_working() {
        let fx = Fixture::new(&[]);
        let program = fx.root.join("my-gpg");
        let mark = fx.root.join("ran/my-gpg");
        let body = format!(
            "#!/bin/sh\necho ran > '{}'\ncat > /dev/null\necho '[GNUPG:] SIG_CREATED ' >&2\necho signature\n",
            mark.display()
        );
        std::fs::write(&program, body).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (key, value) in [
            ("gpg.format", "openpgp"),
            ("gpg.program", program.to_str().unwrap()),
        ] {
            git(&fx.repo, &["config", key, value]);
        }
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        let mut cmd = git_guard::command_in(&wt).await.unwrap();
        cmd.args(["commit", "-q", "-S", "--allow-empty", "-m", "signed"]);
        let out = cmd.output().await.unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fx.ran(), ["my-gpg"]);
        let commit = git(&wt, &["cat-file", "commit", "HEAD"]).stdout;
        assert!(String::from_utf8_lossy(&commit).contains("gpgsig signature"));
    }

    /// `gpg.ssh.defaultKeyCommand` keeps working with the user's own files,
    /// and never runs a script of the pull request.
    #[tokio::test]
    async fn a_key_command_reads_the_users_files_and_runs_none_of_the_worktrees() {
        let fx = Fixture::new(&[]);
        let program = fx.root.join("my-key");
        let mark = fx.root.join("ran/my-key");
        let body = format!("#!/bin/sh\necho \"$1\" > '{}'\n", mark.display());
        std::fs::write(&program, body).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(&fx.repo, &["config", "gpg.format", "ssh"]);
        let wt = fx.worktree("review", CodeTrust::Untrusted).await;
        let sign = |command: String| {
            git(&fx.repo, &["config", "gpg.ssh.defaultKeyCommand", &command]);
            let wt = wt.clone();
            async move {
                let mut cmd = git_guard::command_in(&wt).await.unwrap();
                // The fixture's script reads its input to the end.
                cmd.stdin(std::process::Stdio::null());
                // No key of the machine's own, or the command is not asked.
                cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1");
                cmd.args(["-c", "user.name=t", "-c", "user.email=t@example.com"]);
                cmd.args(["commit", "-S", "--allow-empty", "-m", "signed"]);
                cmd.output().await.unwrap();
            }
        };
        let theirs = "sh .tools/filter".to_string();
        fx.ran();
        sign(theirs.clone()).await;
        assert_eq!(fx.ran(), [""; 0]);
        sign(format!("{} /my/id.pub", program.display())).await;
        assert_eq!(std::fs::read_to_string(&mark).unwrap(), "/my/id.pub\n");
        assert_eq!(fx.ran(), ["my-key"]);

        clear_marker(Path::new(&wt)).unwrap();
        sign(theirs).await;
        assert_eq!(fx.ran(), [".tools-filter"]);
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

/// What replaces each configured signing program in an untrusted worktree.
#[cfg(unix)]
#[test]
fn only_signing_programs_from_the_worktree_are_replaced() {
    let home = Path::new("/home/me");
    let replaced = |config: &[(&str, &str)]| -> Vec<(String, String)> {
        git_guard::signing_overrides(config, Some(home))
    };
    for own in ["gpg", "/usr/local/bin/gpg", "gpg2"] {
        assert_eq!(replaced(&[("gpg.program", own)]), [], "{own}");
    }
    let one = |key: &str, value: &str| {
        let all = replaced(&[(key, value)]);
        assert_eq!(all.len(), 1, "{key}={value}");
        assert_eq!(all[0].0, key);
        all[0].1.clone()
    };
    for theirs in ["tools/gpg", "./gpg", "../x/gpg", "~me/gpg"] {
        assert_eq!(one("gpg.program", theirs), "gpg", "{theirs}");
    }
    assert_eq!(one("gpg.openpgp.program", "./gpg"), "gpg");
    assert_eq!(one("gpg.x509.program", "./gpgsm"), "gpgsm");
    assert_eq!(one("gpg.ssh.program", "./sign"), "ssh-keygen");
    // This one is a command line: none of its words may name a workspace file.
    let key = "gpg.ssh.defaultkeycommand";
    for own in [
        "ssh-add -L",
        "/opt/key",
        "cat /home/me/.ssh/id.pub",
        "/opt/key --first-key /etc/k",
    ] {
        assert_eq!(replaced(&[(key, own)]), [], "{own}");
    }
    assert_eq!(one(key, "cat ~/.ssh/id.pub"), "cat /home/me/.ssh/id.pub");
    for theirs in [
        "./key",
        "sh key.sh",
        "sh tools/key.sh",
        "/bin/sh ./key.sh",
        "python3 -mkey",
        "python3 -m key",
        "tool --file=key",
        "sh \"key.sh\"",
        "sh -c /opt/key;./key",
    ] {
        assert_eq!(one(key, theirs), "", "{theirs}");
    }
    // git may run this one from a directory named `~` in the worktree.
    assert_eq!(one("gpg.program", "~/bin/gpg"), "/home/me/bin/gpg");

    // Two keys set one program, and the last one wins.
    let (relative, absolute) = ("./gpg", "/opt/gpg");
    let both = |a, b| replaced(&[("gpg.program", a), ("gpg.openpgp.program", b)]);
    assert_eq!(both(relative, absolute), []);
    let wins = ("gpg.openpgp.program".to_string(), "gpg".to_string());
    assert_eq!(both(absolute, relative), [wins]);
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
