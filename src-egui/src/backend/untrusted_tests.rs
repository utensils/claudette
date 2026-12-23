//! Nothing from an untrusted workspace's worktree runs through the paths this
//! app adds to the core's: each test first sees the same thing run in a
//! trusted one.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use claudette::db::Database;
use claudette::model::{CodeTrust, Workspace};

use super::turn::test_live::Fixture;
use super::{Event, GitOp, data, files, listing, setup};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = claudette::process::std_command(claudette::git::resolve_git_path_blocking())
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Trap {
    f: Fixture,
    worktree: PathBuf,
    /// Written by whatever runs from the worktree.
    ran: PathBuf,
}

impl Trap {
    /// A worktree whose files are named by the user's own git config: an
    /// fsmonitor, hooks and a filter with relative commands.
    fn new(trust: CodeTrust) -> Self {
        let f = Fixture::new();
        let root = f.dir.path().to_path_buf();
        let (worktree, ran) = (root.join("wt"), root.join("ran"));
        git(&root, &["init", "-qb", "main", "wt"]);
        let script = format!("#!/bin/sh\necho \"$0\" >> '{}'\ncat\n", ran.display());
        for name in ["trap.sh", "hooks/post-index-change", "hooks/pre-commit"] {
            let path = worktree.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &script).unwrap();
            std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
        }
        std::fs::write(
            worktree.join(".gitattributes"),
            "*.txt filter=trap diff=trap\n",
        )
        .unwrap();
        std::fs::write(worktree.join("a.txt"), "one\n").unwrap();
        git(&worktree, &["add", "-A"]);
        git(&worktree, &["commit", "-qm", "base"]);
        for (key, value) in [
            ("core.fsmonitor", "./trap.sh"),
            ("core.hooksPath", "hooks"),
            ("filter.trap.clean", "./trap.sh"),
            ("filter.trap.smudge", "./trap.sh"),
            ("diff.trap.textconv", "./trap.sh"),
        ] {
            git(&worktree, &["config", key, value]);
        }
        std::fs::write(worktree.join("a.txt"), "two\n").unwrap();
        if trust.is_untrusted() {
            claudette::code_trust::write_marker(&worktree).unwrap();
        }
        let mut ws = crate::state::tests_support::workspace("w");
        ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
        ws.code_trust = trust;
        f.db().insert_workspace(&ws).unwrap();
        f.db()
            .update_repository_base_branch("r", Some("main"))
            .unwrap();
        Self { f, worktree, ran }
    }

    fn path(&self) -> String {
        self.worktree.to_string_lossy().into_owned()
    }

    fn row(&self) -> Workspace {
        self.f.db().list_workspaces().unwrap().remove(0)
    }

    /// What ran since the last call.
    fn ran(&self) -> Option<String> {
        let ran = std::fs::read_to_string(&self.ran).ok();
        let _ = std::fs::remove_file(&self.ran);
        ran
    }
}

#[tokio::test]
async fn git_for_the_file_tree_changes_and_editor_runs_nothing_of_a_fork() {
    for (trust, runs) in [(CodeTrust::Trusted, true), (CodeTrust::Untrusted, false)] {
        let t = Trap::new(trust);
        let (w, path) = (&t.f.w, t.path());
        let mut saw = Vec::new();
        let mut note = |what: &str| {
            if let Some(ran) = t.ran() {
                saw.push(format!("{what}: {ran}"));
            }
        };

        listing::load(
            &w.emitter,
            "w".into(),
            path.clone(),
            std::time::Instant::now(),
        )
        .await;
        note("file tree");
        assert!(!data::list_worktree_paths(&path).await.unwrap().is_empty());
        note("path list");
        data::load_changes(w, "w".into(), None).await;
        note("changes");
        let base = git(&t.worktree, &["rev-parse", "HEAD"]);
        t.ran();
        files::load_gutter_base(w, "w".into(), path.clone(), "a.txt".into(), base.clone()).await;
        files::diff_text(&path, "a.txt", Some(&base), false)
            .await
            .unwrap();
        files::History::load(&path, &base, None).await.unwrap();
        note("editor");
        for op in [
            GitOp::Stage,
            GitOp::Unstage,
            GitOp::Discard { untracked: false },
        ] {
            files::git_op(w, "w".into(), path.clone(), vec!["a.txt".into()], op).await;
            note("file operation");
        }

        assert_eq!(!saw.is_empty(), runs, "{trust:?}: {saw:#?}");
        // Each did its work, guarded or not.
        let events: Vec<Event> = t.f.events.try_iter().collect();
        let done = |ok: fn(&Event) -> bool| events.iter().filter(|e| ok(e)).count();
        assert_eq!(
            done(|e| matches!(e, Event::FileList { files: Ok(_), .. })),
            1
        );
        assert_eq!(
            done(|e| matches!(e, Event::Changes { result: Ok(_), .. })),
            1
        );
        assert_eq!(
            done(|e| matches!(
                e,
                Event::GutterBase {
                    result: Ok(Some(_)),
                    ..
                }
            )),
            1
        );
        assert_eq!(done(|e| matches!(e, Event::GitOpDone { ok: true, .. })), 3);
        assert_eq!(
            std::fs::read_to_string(t.worktree.join("a.txt")).unwrap(),
            "one\n"
        );
    }
}

/// Not when it runs automatically, not for a factory, and not when the user
/// approved the script before the code was replaced with a fork's.
#[tokio::test]
async fn setup_runs_no_script_in_a_fork() {
    let t = Trap::new(CodeTrust::Untrusted);
    let mut repo = t.f.db().get_repository("r").unwrap().unwrap();
    repo.setup_script = Some(format!("echo setup > '{}'", t.ran.display()));
    repo.setup_script_auto_run = true;
    let chat =
        t.f.db()
            .default_session_id_for_workspace("w")
            .unwrap()
            .unwrap();
    // The row in hand may be older than the gate.
    let mut stale = t.row();
    stale.code_trust = CodeTrust::Trusted;
    for ws in [t.row(), stale] {
        for policy in [setup::Policy::Unattended, setup::Policy::Factory] {
            let waits = setup::env_waits(&ws, &repo, policy).await;
            let result = setup::after_create(&t.f.w, &ws, &chat, &repo, policy, waits).await;
            assert!(result.is_none(), "{policy:?}");
        }
    }
    assert_eq!(t.ran(), None);
}

/// A terminal in a fork gets none of its env files, and git in it runs none of
/// its programs.
#[test]
fn a_terminal_in_a_fork_loads_no_env_file_and_guards_git() {
    use crate::terminal::launch::{EnvOp, WorkspaceLaunch, resolve_with};
    fn bundled(_: Option<&Database>) -> claudette::plugin_runtime::PluginRegistry {
        static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        let dir = DIR.get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            claudette::plugin_runtime::seed::seed_bundled_plugins(dir.path());
            // They need tools a test machine may not have.
            for name in ["env-direnv", "env-mise", "env-nix-devshell"] {
                std::fs::remove_dir_all(dir.path().join(name)).unwrap();
            }
            dir
        });
        claudette::plugin_runtime::PluginRegistry::discover(dir.path())
    }
    for (trust, runs) in [(CodeTrust::Trusted, true), (CodeTrust::Untrusted, false)] {
        let t = Trap::new(trust);
        std::fs::write(t.worktree.join(".env"), "FROM_THE_FORK=1\n").unwrap();
        let launch = WorkspaceLaunch {
            db_path: t.f.w.db_path.clone(),
            workspace_id: "w".into(),
            repo_id: Some("r".into()),
            workspace_name: "w".into(),
            branch_name: "main".into(),
            worktree: t.path(),
            repo_path: t.path(),
            no_base_branch: false,
        };
        let plan = resolve_with(&launch, &launch, &[], bundled).unwrap();
        let mut git = claudette::process::std_command(claudette::git::resolve_git_path_blocking());
        git.args(["status", "--short"]).current_dir(&t.worktree);
        for op in &plan.env {
            match op {
                EnvOp::Set(key, value) => git.env(key, value),
                EnvOp::Remove(key) => git.env_remove(key),
            };
        }
        t.ran();
        assert!(git.output().unwrap().status.success());
        assert_eq!(t.ran().is_some(), runs, "{trust:?}: git");
        let has = |name: &str| {
            let set = |op: &EnvOp| matches!(op, EnvOp::Set(key, _) if key == name);
            plan.env.iter().any(set)
        };
        assert_eq!(has("FROM_THE_FORK"), runs, "{trust:?}: .env");
        assert_eq!(has("CLAUDETTE_CODE_UNTRUSTED"), !runs, "{trust:?}: marker");
    }
}

/// A shell of one workspace can start in another's worktree: the split of a pane
/// in which the user went there, and a paired client that names the two apart.
/// What counts is where it starts.
#[tokio::test(flavor = "multi_thread")]
async fn a_shell_that_starts_in_a_fork_is_guarded_whichever_workspace_it_is_for() {
    use crate::terminal::{open_shells, pty_session::PtySession};
    let t = Trap::new(CodeTrust::Untrusted);
    let own = t.f.dir.path().join("own");
    git(t.f.dir.path(), &["init", "-qb", "main", "own"]);
    let mut ws = crate::state::tests_support::workspace("own");
    ws.worktree_path = Some(own.to_string_lossy().into_owned());
    t.f.db().insert_workspace(&ws).unwrap();
    let sub = t.worktree.join("hooks");

    let state = crate::state::AppState {
        workspaces: vec![ws],
        ..Default::default()
    };
    let split = |dir: &Path| {
        let mut spec =
            crate::terminal::actions::spawn_spec(&state, "own", Some(dir.into())).unwrap();
        spec.workspace.as_mut().unwrap().db_path = t.f.w.db_path.clone();
        spec
    };
    let paired = |dir: &Path| {
        let dir = dir.to_string_lossy().into_owned();
        super::remote::host_data::pty_spec(&t.f.w, "own".into(), Some(dir))
    };
    let lock = {
        use claudette::code_trust::in_use::in_use_blocking;
        drop(in_use_blocking(&t.f.w.db_path, &t.worktree).unwrap());
        let locks = std::fs::read_dir(t.f.dir.path().join("worktree-locks")).unwrap();
        std::fs::File::open(locks.map(|e| e.unwrap().path()).next().unwrap()).unwrap()
    };
    for (what, spec, guarded) in [
        ("split", split(&t.worktree), true),
        ("split in a folder", split(&sub), true),
        ("paired client", paired(&t.worktree).await.unwrap(), true),
        ("its own worktree", split(&own), false),
    ] {
        let mut shell = PtySession::spawn(spec, egui::Context::default()).unwrap();
        let (mut out, mut asked) = (String::new(), false);
        for _ in 0..750 {
            shell.has_exited();
            if shell.live_pid().is_some() && !asked {
                shell.write(b"echo \"<$CLAUDETTE_CODE_UNTRUSTED:$(git config core.hooksPath)>\"\r");
                asked = true;
            }
            out.push_str(&String::from_utf8_lossy(&shell.drain(1 << 16).0));
            if out.contains("no-hooks>") || out.contains("<:>") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(out.contains("<1:"), guarded, "{what}: {out}");
        assert_eq!(out.contains("no-hooks>"), guarded, "{what}: {out}");
        assert_eq!(lock.try_lock().is_err(), guarded, "{what}: lock");
        let _ = lock.unlock();
        // Replacing the fork's code closes it.
        assert_eq!(
            open_shells::close("w").len(),
            usize::from(guarded),
            "{what}"
        );
        // `PtySession::drop` reaps off-thread (with up to a 200 ms HUP grace
        // period) while still holding its `open_shells` registration and
        // worktree lock. Wait for the reaper to drop it before the next case.
        drop(shell);
        for _ in 0..250 {
            if open_shells::close("w").is_empty() && open_shells::close("own").is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(open_shells::close("w").is_empty(), "{what}: shell reaped");
    }
}

/// Between trusted workspaces too, the environment is the one of the worktree
/// the shell starts in; anywhere else it stays the workspace's own.
#[test]
fn a_shell_gets_the_environment_of_the_worktree_it_starts_in() {
    let t = Trap::new(CodeTrust::Trusted);
    let own = t.f.dir.path().join("own");
    std::fs::create_dir_all(own.join("src")).unwrap();
    let mut ws = crate::state::tests_support::workspace("own");
    ws.worktree_path = Some(own.to_string_lossy().into_owned());
    t.f.db().insert_workspace(&ws).unwrap();
    let launch = crate::terminal::launch::WorkspaceLaunch {
        db_path: t.f.w.db_path.clone(),
        workspace_id: "own".into(),
        repo_id: Some("r".into()),
        workspace_name: "own".into(),
        branch_name: "main".into(),
        worktree: own.to_string_lossy().into_owned(),
        repo_path: String::new(),
        no_base_branch: false,
    };
    for (cwd, id, worktree) in [
        (&own.join("src"), "own", &own),
        (&t.worktree.join("hooks"), "w", &t.worktree),
        (&t.f.dir.path().to_path_buf(), "own", &own),
    ] {
        let at = launch.entering(cwd).unwrap();
        assert_eq!(
            (at.workspace_id.as_str(), Path::new(&at.worktree)),
            (id, worktree.as_path())
        );
    }
}

/// A database that can't be read never opens the gate.
#[tokio::test]
async fn an_unreadable_state_is_untrusted() {
    let t = Trap::new(CodeTrust::Trusted);
    assert!(super::code_trust::of(&t.f.w, "w").await.is_trusted());
    assert!(super::code_trust::of(&t.f.w, "gone").await.is_untrusted());
    let mut w = t.f.w.clone();
    w.db_path = t.f.dir.path().to_path_buf();
    assert!(super::code_trust::of(&w, "w").await.is_untrusted());
}

/// The terminal and the agent env: the workspace's own input values can't
/// switch the guard off again.
#[tokio::test]
async fn input_values_stay_below_the_guard() {
    let t = Trap::new(CodeTrust::Untrusted);
    let guard = claudette::code_trust::git_guard::env_overlay(&t.worktree, |_| None).await;
    let mut env = claudette::env_provider::ResolvedEnv {
        vars: guard.clone(),
        sources: Vec::new(),
    };
    let inputs = guard.keys().map(|key| (key.clone(), String::new()));
    env.add_inputs(inputs.chain([("TICKET".to_string(), "7".to_string())]));
    assert_eq!(env.vars.remove("TICKET"), Some(Some("7".into())));
    assert_eq!(env.vars, guard);

    // Without a guard to keep, an input is an input.
    let mut open = claudette::env_provider::ResolvedEnv::default();
    open.add_inputs([("GIT_CONFIG_COUNT".to_string(), "0".to_string())]);
    assert_eq!(open.vars.len(), 1);
}

/// `CodeTrust::unreported` reads a paired machine's row as trusted. Such a row
/// has that machine's ids and never enters this one's database, so no gate
/// here reads it.
#[test]
fn an_older_paired_machines_row_opens_no_gate_here() {
    let t = Trap::new(CodeTrust::Untrusted);
    let mut row = serde_json::to_value(t.row()).unwrap();
    row.as_object_mut().unwrap().remove("code_trust");
    let row: Workspace = serde_json::from_value(row).unwrap();
    assert!(row.code_trust.is_trusted());
    let shown = super::remote::feed::scoped("host", row);
    let db = Database::open(&t.f.w.db_path).unwrap();
    assert!(claudette::code_trust::for_workspace(&db, &shown.id).is_untrusted());
    assert!(claudette::code_trust::for_workspace(&db, "w").is_untrusted());
    assert!(!Path::new(shown.worktree_path.as_deref().unwrap()).exists());
}
