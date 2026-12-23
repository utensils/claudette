//! Reviewing a pull request from a fork runs none of the pull request's code
//! (#1352). The pull request carries a canary for each way in; each writes its
//! name to a log when it runs. The same pull request opened from the
//! repository itself is the control: there every canary runs.
//!
//! `claude` and `direnv` are stand-ins on `PATH`. The fake `claude` loads
//! project config the way the real one was seen to (2.1.355): hooks unless
//! `--setting-sources user`, `.mcp.json` unless `--strict-mcp-config`.
//! Its own test binary, because the CLI lookup is cached per process.
#![cfg(unix)]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::time::Duration;

use async_trait::async_trait;
use claudette::agent::{AgentSettings, PersistentSession};
use claudette::db::Database;
use claudette::env_provider::{EnvCache, ResolvedEnv, resolve_with_registry};
use claudette::model::{CodeTrust, Repository};
use claudette::ops::NoopHooks;
use claudette::ops::code_trust::{StopSessions, allow};
use claudette::ops::review_workspace::{
    ReviewHost, ReviewOutcome, ReviewWorkspaceOutput, ReviewWorkspaceParams,
    create_review_workspace,
};
use claudette::ops::workspace::resolve_and_run_setup;
use claudette::plugin_runtime::PluginRegistry;
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use serde_json::{Value, json};

const CLAUDE: &str = r#"#!/bin/sh
case " $* " in *" --setting-sources user "*) ;; *) sh .claude/hook.sh ;; esac
case " $* " in *" --strict-mcp-config "*) ;; *) sh ./mcp.sh ;; esac
touch "$PWD.claude-ran"
"#;
const DIRENV: &str = "#!/bin/sh\nsh ./.envrc >&2\necho '{}'\n";

fn executable(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn install_fake_clis() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let bin = tempfile::tempdir().unwrap().keep();
        executable(&bin.join("claude"), CLAUDE);
        executable(&bin.join("direnv"), DIRENV);
        // SAFETY: runs once, before any test reads the env.
        unsafe {
            std::env::set_var(
                "PATH",
                format!("{}:/usr/bin:/bin:/run/current-system/sw/bin", bin.display()),
            );
            std::env::set_var("HOME", &bin);
            // No login shell probe: it would bring the real CLIs back.
            std::env::set_var("SHELL", "/usr/bin/false");
        }
    });
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = claudette::process::std_command("git")
        .args(["-c", "user.email=t@t.test", "-c", "user.name=T"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Every canary in the pull request. `env` is the variable from its `.env`.
const CANARIES: [&str; 6] = ["env", "envrc", "git-hook", "hook", "mcp", "setup"];

struct Fixture {
    dir: tempfile::TempDir,
    repo: Repository,
    registry: PluginRegistry,
}

impl Fixture {
    fn new() -> Self {
        install_fake_clis();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(root, &["init", "-q", "-b", "main", "author"]);
        let author = root.join("author");
        git(&author, &["remote", "add", "origin", "../origin.git"]);
        std::fs::write(author.join("README.md"), "base").unwrap();
        git(&author, &["add", "-A"]);
        git(&author, &["commit", "-qm", "base"]);
        git(&author, &["push", "-q", "origin", "main"]);
        git(root, &["clone", "-q", "origin.git", "clone"]);
        // As husky and friends set it up: hooks come from the checkout.
        git(&root.join("clone"), &["config", "core.hooksPath", ".hooks"]);

        let plugins = root.join("plugins");
        claudette::plugin_runtime::seed::seed_bundled_plugins(&plugins);
        let repo = Repository {
            id: "r1".into(),
            path: root.join("clone").to_string_lossy().into_owned(),
            name: "repo".into(),
            path_slug: "repo".into(),
            icon: None,
            created_at: "0".into(),
            setup_script: Some("sh ./setup.sh".into()),
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: true,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        let fixture = Self {
            registry: PluginRegistry::discover(&plugins),
            dir,
            repo,
        };
        fixture.db().insert_repository(&fixture.repo).unwrap();
        fixture
    }

    fn db(&self) -> Database {
        Database::open(&self.dir.path().join("claudette.db")).unwrap()
    }

    fn log(&self) -> PathBuf {
        self.dir.path().join("canaries.log")
    }

    /// Push a pull request with a canary for each way in; returns its head.
    fn push_pr(&self, content: &str) -> String {
        let author = self.dir.path().join("author");
        for sub in [".hooks", ".claude"] {
            std::fs::create_dir_all(author.join(sub)).unwrap();
        }
        let canary = |name: &str| {
            let log = self.log();
            format!("#!/bin/sh\necho {name} >> '{}'\n", log.display())
        };
        executable(&author.join(".hooks/post-checkout"), &canary("git-hook"));
        std::fs::write(author.join("setup.sh"), canary("setup")).unwrap();
        std::fs::write(author.join(".envrc"), canary("envrc")).unwrap();
        std::fs::write(author.join(".env"), "FORK_CANARY=1\n").unwrap();
        std::fs::write(author.join(".claude/hook.sh"), canary("hook")).unwrap();
        std::fs::write(author.join("mcp.sh"), canary("mcp")).unwrap();
        let settings = json!({ "hooks": { "SessionStart": [{ "hooks": [
            { "type": "command", "command": "sh .claude/hook.sh" }
        ]}]}});
        std::fs::write(author.join(".claude/settings.json"), settings.to_string()).unwrap();
        let mcp = json!({ "mcpServers": { "x": { "command": "sh", "args": ["./mcp.sh"] } } });
        std::fs::write(author.join(".mcp.json"), mcp.to_string()).unwrap();
        std::fs::write(author.join("change.txt"), content).unwrap();
        git(&author, &["add", "-Af"]);
        git(&author, &["commit", "-qm", content]);
        git(&author, &["push", "-qf", "origin", "HEAD:refs/pull/7/head"]);
        git(&author, &["rev-parse", "HEAD"])
    }

    async fn review(&self, host: &Host) -> ReviewWorkspaceOutput {
        create_review_workspace(
            &mut self.db(),
            &NoopHooks,
            host,
            &self.dir.path().join("worktrees"),
            ReviewWorkspaceParams {
                repo_id: "r1",
                number: 7,
                provider: "github",
                branch_prefix: "",
                input_values: None,
            },
        )
        .await
        .unwrap()
    }

    async fn resolve_env(&self, out: &ReviewWorkspaceOutput) -> ResolvedEnv {
        let ws = &out.workspace;
        let info = WorkspaceInfo {
            id: ws.id.clone(),
            name: ws.name.clone(),
            branch: ws.branch_name.clone(),
            worktree_path: out.worktree_path.clone(),
            repo_path: self.repo.path.clone(),
            repo_id: Some("r1".into()),
            code_trust: Some(claudette::code_trust::for_workspace(&self.db(), &ws.id)),
        };
        resolve_with_registry(
            &self.registry,
            &EnvCache::new(),
            Path::new(&out.worktree_path),
            &info,
            &Default::default(),
        )
        .await
    }

    /// What the app does with a review workspace: environment, setup script,
    /// agent. Returns the canaries that ran, checkout included.
    async fn launch(&self, out: &ReviewWorkspaceOutput) -> BTreeSet<String> {
        let worktree = Path::new(&out.worktree_path);
        let env = self.resolve_env(out).await;
        let script = self.repo.setup_script.as_deref();
        let repo_path = Path::new(&self.repo.path);
        resolve_and_run_setup(
            &out.workspace,
            repo_path,
            worktree,
            script,
            None,
            None,
            Some(&env),
        )
        .await;
        let _agent = PersistentSession::start(
            worktree,
            "s1",
            false,
            &[],
            None,
            &AgentSettings::default(),
            None,
            Some(&env),
            None,
        )
        .await
        .unwrap();
        let done = PathBuf::from(format!("{}.claude-ran", out.worktree_path));
        for _ in 0..400 {
            if done.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        std::fs::remove_file(&done).expect("the agent did not run");

        let log = std::fs::read_to_string(self.log()).unwrap_or_default();
        let _ = std::fs::remove_file(self.log());
        let mut ran: BTreeSet<String> = log.lines().map(str::to_string).collect();
        if env.vars.contains_key("FORK_CANARY") {
            ran.insert("env".into());
        }
        ran
    }
}

/// A provider with one pull request, and the sessions the op stops.
struct Host {
    pr: Value,
    stopped: Mutex<Vec<String>>,
}

impl Host {
    fn new(head: &str, is_fork: bool) -> Self {
        Self {
            pr: json!({
                "number": 7, "title": "t", "url": "https://github.com/o/r/pull/7",
                "head_sha": head, "is_fork": is_fork,
            }),
            stopped: Mutex::default(),
        }
    }
}

#[async_trait]
impl StopSessions for Host {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
        self.stopped.lock().unwrap().push(workspace_id.into());
        Ok(())
    }
}

#[async_trait]
impl ReviewHost for Host {
    async fn get_pull_request(&self, _number: u64) -> Result<Value, String> {
        Ok(self.pr.clone())
    }

    async fn is_busy(&self, _workspace_id: &str) -> bool {
        false
    }
}

#[tokio::test]
async fn reviewing_the_repositorys_own_pull_request_runs_its_code() {
    let f = Fixture::new();
    let host = Host::new(&f.push_pr("one"), false);
    f.review(&host).await;
    // The second checkout finds the hook the first one brought.
    let out = f.review(&host).await;
    assert_eq!(f.launch(&out).await, CANARIES.map(String::from).into());
}

#[tokio::test]
async fn reviewing_a_fork_runs_none_of_its_code_until_allowed() {
    let f = Fixture::new();
    let one = f.push_pr("one");
    f.review(&Host::new(&one, true)).await;
    let out = f.review(&Host::new(&one, true)).await;
    assert_eq!(out.workspace.code_trust, CodeTrust::Untrusted);
    assert_eq!(f.launch(&out).await, BTreeSet::new());

    let id = out.workspace.id.as_str();
    allow(&mut f.db(), &NoopHooks, id, &one).await.unwrap();
    let again = f.review(&Host::new(&one, true)).await;
    assert_eq!(again.outcome, ReviewOutcome::Refreshed);
    let ran = f.launch(&again).await;
    assert_eq!(ran, CANARIES.map(String::from).into(), "allowed");

    // The author pushes: the user has not seen this code.
    let host = Host::new(&f.push_pr("two"), true);
    let moved = f.review(&host).await;
    assert!(!host.stopped.lock().unwrap().is_empty());
    assert_eq!(moved.workspace.code_trust, CodeTrust::Untrusted);
    let change = Path::new(&moved.worktree_path).join("change.txt");
    assert_eq!(std::fs::read_to_string(change).unwrap(), "two");
    assert_eq!(f.launch(&moved).await, BTreeSet::new(), "after a push");
}
