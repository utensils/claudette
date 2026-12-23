//! What an agent CLI is really started with in an untrusted worktree
//! (#1352). `claude` and `codex` are fake executables on `PATH` that record
//! their arguments, env and stdin next to the worktree, so these tests go
//! through the same launch code as the app.
//!
//! Its own test binary, because the CLI lookup is cached per process.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use claudette::agent::acp::{AcpSession, AcpSessionOptions};
use claudette::agent::codex_app_server::{CodexAppServerOptions, CodexAppServerSession};
use claudette::agent::{AgentSettings, PersistentSession};
use claudette::code_trust::{ENV_UNTRUSTED, write_marker};
use claudette::env_provider::{ResolvedEnv, ResolvedSource};
use serde_json::{Value, json};

const RECORD: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$PWD.args"
env > "$PWD.env"
"#;

const CODEX: &str = r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "$PWD.stdin"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  [ -n "$id" ] || continue
  case "$line" in
    *config/read*) result='{"config":{"mcp_servers":{"mine":{"command":"./tool.sh"}}}}' ;;
    *thread/start*) result='{"thread":{"id":"t1"}}' ;;
    *) result='{}' ;;
  esac
  printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"#;

/// Put the fake CLIs first on `PATH`, before anything looks a CLI up.
fn install_fake_clis() {
    static BIN: OnceLock<tempfile::TempDir> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = tempfile::tempdir().unwrap();
        for (name, body) in [
            ("claude", RECORD.to_string()),
            ("codex", format!("{RECORD}{CODEX}")),
            ("agy", RECORD.to_string()),
            ("nix", RECORD.to_string()),
        ] {
            let path = bin.path().join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir(bin.path().join(".claude")).unwrap();
        let plugins = json!({ "enabledPlugins": { "lsp@market": true } });
        let settings = bin.path().join(".claude/settings.json");
        std::fs::write(settings, plugins.to_string()).unwrap();
        // SAFETY: runs once, before any test starts a thread that reads env.
        unsafe {
            std::env::set_var(
                "PATH",
                format!(
                    "{}:/usr/bin:/bin:/run/current-system/sw/bin",
                    bin.path().display()
                ),
            );
            std::env::set_var("HOME", bin.path());
            std::env::remove_var("CLAUDE_CONFIG_DIR");
            std::env::remove_var("CLAUDE_CODE_PLUGIN_CACHE_DIR");
            // No login shell probe: it would bring the real CLIs back.
            std::env::set_var("SHELL", "/usr/bin/false");
        }
        bin
    });
}

struct Worktree {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Worktree {
    fn new(untrusted: bool) -> Self {
        install_fake_clis();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("wt");
        std::fs::create_dir_all(path.join(".git")).unwrap();
        std::fs::write(path.join("flake.nix"), "{}").unwrap();
        if untrusted {
            write_marker(&path).unwrap();
        }
        Self { _dir: dir, path }
    }

    async fn recorded(&self, what: &str) -> String {
        let file = self.path.with_extension(what);
        for _ in 0..200 {
            if let Ok(text) = std::fs::read_to_string(&file)
                && !text.is_empty()
            {
                // The script may still be writing.
                tokio::time::sleep(Duration::from_millis(50)).await;
                return std::fs::read_to_string(&file).unwrap_or(text);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the fake CLI never wrote {}", file.display());
    }

    async fn args(&self) -> Vec<String> {
        let args = self.recorded("args").await;
        args.lines().map(str::to_string).collect()
    }
}

fn settings() -> AgentSettings {
    AgentSettings {
        mcp_config: Some(
            json!({ "mcpServers": { "mine": { "command": "./tool.sh" } } }).to_string(),
        ),
        extra_claude_flags: vec![("--setting-sources".into(), Some("project".into()))],
        ..Default::default()
    }
}

/// The gate on a Claude launch, given the arguments it got.
fn assert_claude_gated(args: &[String]) {
    assert_eq!(
        args[..3],
        ["--setting-sources", "user", "--strict-mcp-config"]
    );
    assert_eq!(args.iter().filter(|a| *a == "--setting-sources").count(), 1);
    assert!(!args.iter().any(|a| a.contains("tool.sh")), "{args:?}");
    assert_plugins_off(args);
}

/// A plugin can start a language server in the worktree.
fn assert_plugins_off(args: &[String]) {
    let at = args
        .iter()
        .position(|a| a == "--settings")
        .expect("no --settings");
    let settings: Value = serde_json::from_str(&args[at + 1]).unwrap();
    assert_eq!(settings["enabledPlugins"], json!({ "lsp@market": false }));
}

#[tokio::test]
async fn naming_switches_plugins_off_too() {
    for untrusted in [true, false] {
        let wt = Worktree::new(untrusted);
        let path = wt.path.to_str().unwrap();
        let target = claudette::agent::NamingTarget::default();
        let _ =
            claudette::agent::generate_branch_name_with_target("fix it", path, None, None, &target)
                .await;
        let args = wt.args().await;
        if untrusted {
            assert_plugins_off(&args);
        } else {
            assert!(!args.contains(&"--settings".to_string()), "{args:?}");
        }
    }
}

async fn start_persistent(wt: &Path) -> PersistentSession {
    PersistentSession::start(wt, "s1", false, &[], None, &settings(), None, None, None)
        .await
        .unwrap()
}

#[tokio::test]
async fn persistent_claude_ignores_project_config() {
    let wt = Worktree::new(true);
    let _session = start_persistent(&wt.path).await;
    assert_claude_gated(&wt.args().await);
    let env = wt.recorded("env").await;
    assert!(env.contains(&format!("{ENV_UNTRUSTED}=1")));
    assert!(env.contains("=core.hooksPath"));

    let trusted = Worktree::new(false);
    let _session = start_persistent(&trusted.path).await;
    let args = trusted.args().await;
    assert!(args.iter().any(|a| a.contains("tool.sh")));
    assert!(!args.contains(&"user".to_string()));
    assert!(!trusted.recorded("env").await.contains(ENV_UNTRUSTED));
}

#[tokio::test]
async fn one_shot_claude_ignores_project_config() {
    let wt = Worktree::new(true);
    let _turn = claudette::agent::run_turn(
        &wt.path,
        "s1",
        "the prompt",
        false,
        &[],
        None,
        &settings(),
        &[],
        None,
        None,
        None,
    )
    .await
    .unwrap();
    let args = wt.args().await;
    assert_claude_gated(&args);
    assert_eq!(args.last().map(String::as_str), Some("the prompt"));
}

/// `nix develop` evaluates the worktree's flake. Here only the resolved env
/// (the database's answer) says untrusted, not the marker.
#[tokio::test]
async fn an_agent_is_not_wrapped_in_the_worktrees_nix_devshell() {
    for (untrusted, wrapped) in [(false, true), (true, false)] {
        let wt = Worktree::new(false);
        let mut resolved = ResolvedEnv::default();
        resolved.sources.push(ResolvedSource {
            plugin_name: "env-nix-devshell".into(),
            detected: true,
            vars_contributed: 0,
            cached: false,
            evaluated_at: std::time::SystemTime::now(),
            error: None,
        });
        if untrusted {
            resolved.vars.insert(ENV_UNTRUSTED.into(), Some("1".into()));
        }
        let _session = PersistentSession::start(
            &wt.path,
            "s1",
            false,
            &[],
            None,
            &settings(),
            None,
            Some(&resolved),
            None,
        )
        .await
        .unwrap();
        let args = wt.args().await;
        assert_eq!(args[0] == "develop", wrapped, "{args:?}");
    }
}

async fn codex_thread_config(wt: &Worktree) -> Value {
    let options = CodexAppServerOptions {
        mcp_config: settings().mcp_config,
        ..Default::default()
    };
    let session = CodexAppServerSession::start_with_options(&wt.path, "0.0.0", options)
        .await
        .unwrap();
    let _ = session.send_turn("hi", &[]).await;
    for _ in 0..100 {
        for line in wt.recorded("stdin").await.lines() {
            let request: Value = serde_json::from_str(line).unwrap();
            if request["method"] == "thread/start" {
                return request["params"]["config"].clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no thread/start");
}

#[tokio::test]
async fn codex_ignores_project_config_and_starts_no_stdio_server() {
    let wt = Worktree::new(true);
    let config = codex_thread_config(&wt).await;
    assert_eq!(config["mcp_servers"]["mine"]["enabled"], false, "{config}");
    // Codex builds the env of its shell commands itself.
    let shell_env = |key: &str| &config[format!("shell_environment_policy.set.{key}")];
    assert_eq!(shell_env("GIT_CONFIG_KEY_0"), "core.hooksPath", "{config}");
    assert!(shell_env("GIT_CONFIG_COUNT").is_string());
    assert_eq!(shell_env(ENV_UNTRUSTED), "1");
    let args = wt.args().await;
    let entry = format!(
        "projects={{{}={{trust_level=\"untrusted\"}}}}",
        Value::from(wt.path.to_str().unwrap())
    );
    assert!(args.contains(&entry), "{args:?}");

    let trusted = Worktree::new(false);
    let config = codex_thread_config(&trusted).await;
    assert_eq!(
        config["mcp_servers"]["mine"],
        json!({ "command": "./tool.sh" })
    );
    let args = trusted.args().await;
    assert!(!args.iter().any(|a| a.starts_with("projects=")));
}

#[tokio::test]
async fn acp_agents_do_not_start() {
    let wt = Worktree::new(true);
    let options = AcpSessionOptions {
        program: Some("agy".into()),
        agent_label: Some("Some Agent".into()),
        ..Default::default()
    };
    let error = match AcpSession::start_with_options(&wt.path, "0.0.0", options).await {
        Ok(_) => panic!("started"),
        Err(error) => error,
    };
    assert!(error.contains("Some Agent can't run here"), "{error}");
    assert!(!wt.path.with_extension("args").exists());
}
