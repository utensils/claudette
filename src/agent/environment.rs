use std::ffi::{OsStr, OsString};
use std::path::Path;

use tokio::process::Command;

use crate::env_provider::ResolvedEnv;

const CLAUDE_CODE_TEAMMATE_COMMAND: &str = "CLAUDE_CODE_TEAMMATE_COMMAND";

/// Point Claude Code agent-team teammate launches back at the current
/// Claudette executable. Claude Code invokes this command with its teammate
/// identity flags (`--agent-id`, `--agent-name`, `--team-name`); the app
/// binary recognizes that argv shape and redirects the teammate into a
/// Claudette workspace/session instead of spawning another Claude Code process.
pub(crate) fn apply_teammate_command_override(cmd: &mut Command, enabled: bool) {
    if enabled && let Ok(exe) = std::env::current_exe() {
        cmd.env(CLAUDE_CODE_TEAMMATE_COMMAND, exe);
        if let Some(path) = APP_INFO.get() {
            cmd.env(APP_INFO_ENV, path);
        }
    }
}

/// Names the discovery file of the window that started an agent, so a
/// teammate launch reaches that window and no other.
pub const APP_INFO_ENV: &str = "CLAUDETTE_APP_INFO";

static APP_INFO: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Call once this process serves the CLI on `path`.
pub fn set_app_info(path: std::path::PathBuf) {
    let _ = APP_INFO.set(path);
}

const CLAUDE_CODE_ARTIFACT: &str = "CLAUDE_CODE_ARTIFACT";

/// Opt Claude Code into its artifact tools (`Artifact`, `ArtifactComments`,
/// `ArtifactData` and the `claude-artifacts` MCP server).
///
/// Claude Code turns these off by default for SDK/headless entrypoints
/// (`claude -p`), which is how Claudette runs every agent. The CLI logs
/// `Artifacts MCP server not added: artifact_tool_off (sdk_default_off)` and
/// the agent tells the user it cannot publish an HTML artifact. Setting
/// `CLAUDE_CODE_ARTIFACT=1` restores the interactive default.
///
/// A value the user already chose wins: one set on the command (workspace
/// env providers, the captured shell env) or inherited from Claudette's own
/// process, so `CLAUDE_CODE_ARTIFACT=0` still turns the tools off. The CLI
/// ignores the opt-in for third-party providers, so custom backends are
/// unaffected.
///
/// `opt_in` is false only when the user turned Claude artifacts off in
/// Settings → Agents → Documents (and documents are enabled); Claudette then
/// leaves the variable alone, so a value the user set themselves still wins.
pub(crate) fn apply_artifact_opt_in(cmd: &mut Command, opt_in: bool) {
    let inherited = std::env::var_os(CLAUDE_CODE_ARTIFACT);
    apply_artifact_mode_with(cmd, inherited.as_deref(), opt_in);
}

fn apply_artifact_mode_with(cmd: &mut Command, inherited: Option<&OsStr>, opt_in: bool) {
    if opt_in {
        apply_artifact_opt_in_with(cmd, inherited);
    }
}

fn apply_artifact_opt_in_with(cmd: &mut Command, inherited: Option<&OsStr>) {
    let set_on_command = cmd
        .as_std()
        .get_envs()
        .any(|(key, _)| key == OsStr::new(CLAUDE_CODE_ARTIFACT));
    if !set_on_command && inherited.is_none() {
        cmd.env(CLAUDE_CODE_ARTIFACT, "1");
    }
}

/// Point Claude Code's hook commands back at the per-session bridge. Every
/// process the agent spawns (Bash tools included) inherits this env, so it
/// carries only the hook credential. The full token reaches the MCP server
/// through its own `--mcp-config` env block; strip any inherited copy here.
pub(crate) fn apply_hook_bridge_env(cmd: &mut Command, bridge: Option<&super::AgentHookBridge>) {
    use crate::agent_mcp::server::{ENV_HOOK_TOKEN, ENV_SOCKET_ADDR, ENV_TOKEN};

    cmd.env_remove(ENV_TOKEN);
    let Some(bridge) = bridge else {
        return;
    };
    cmd.env(ENV_SOCKET_ADDR, &bridge.socket_addr);
    cmd.env(ENV_HOOK_TOKEN, &bridge.hook_token);
}

/// Apply workspace provider env to Claude Code without letting provider PATH
/// output break the CLI wrapper itself. Providers keep precedence, but the
/// app's enriched PATH is appended so `/usr/bin/env bash` and other system
/// shims still resolve when a provider emits a narrow PATH.
pub(crate) fn apply_resolved_env_to_command(cmd: &mut Command, env: &ResolvedEnv) {
    env.apply(cmd);
    cmd.env("PATH", agent_path(env.vars.get("PATH")));
}

pub(crate) struct AgentCommand {
    pub command: Command,
    pub invocation_program: OsString,
    pub invocation_args: Vec<String>,
}

/// Build the process used for an agent harness.
///
/// For regular env-provider output we apply the merged provider map
/// directly. For `env-nix-devshell`, however, the command itself must be
/// started by `nix develop --command …`, matching the integrated
/// terminal's process model. That keeps Nix devshell agents independent
/// from `env-direnv` and avoids importing the user's shell/profile
/// environment into the agent process.
pub(crate) async fn build_agent_command(
    program: &OsStr,
    args: &[String],
    working_dir: &Path,
    resolved_env: Option<&ResolvedEnv>,
) -> AgentCommand {
    // Some control-plane sessions do not resolve workspace providers first.
    // Keep the command builder as the final readiness gate so every harness
    // receives the enriched PATH even when launched immediately at startup.
    // Workspace resolution records an explicit disabled source, allowing
    // users who opted out of shell-env forwarding to skip the probe entirely.
    if !resolved_env.is_some_and(shell_env_is_disabled) {
        crate::env::wait_for_shell_env_probe().await;
    }

    let trust = crate::code_trust::for_spawn(working_dir, resolved_env);
    // `nix develop` evaluates the worktree's flake.
    let wrapped_argv = resolved_env.filter(|_| trust.is_trusted()).and_then(|env| {
        crate::env_provider::nix_develop_command_wrap(working_dir, env, program, args)
    });

    let (mut command, invocation_program, invocation_args, wrapped_in_nix_develop) =
        match wrapped_argv {
            Some(argv) => {
                let mut cmd = crate::process::command(&argv[0]);
                cmd.args(&argv[1..]);
                let invocation_program = argv[0].clone();
                let invocation_args = argv[1..]
                    .iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect();
                (cmd, invocation_program, invocation_args, true)
            }
            None => {
                let mut cmd = crate::process::command(program);
                cmd.args(args);
                (cmd, program.to_os_string(), args.to_vec(), false)
            }
        };

    command
        .current_dir(working_dir)
        .env("PATH", crate::env::enriched_path());

    if !wrapped_in_nix_develop && let Some(env) = resolved_env {
        apply_resolved_env_to_command(&mut command, env);
    }
    crate::code_trust::git_guard::guard_command_env(&mut command, working_dir).await;

    AgentCommand {
        command,
        invocation_program,
        invocation_args,
    }
}

fn shell_env_is_disabled(env: &ResolvedEnv) -> bool {
    env.sources.iter().any(|source| {
        source.plugin_name == "shell-env" && source.error.as_deref() == Some("disabled")
    })
}

fn agent_path(provider_path: Option<&Option<String>>) -> OsString {
    // A provider that unsets PATH (`Some(None)`) or emits none at all
    // (`None`) leaves the agent on the app's enriched PATH; an emitted
    // value is merged with that base via the shared helper so the agent
    // and the integrated terminal resolve PATH identically (issue #915).
    match provider_path {
        Some(Some(provider_path)) => crate::env::merge_path_with_enriched(provider_path),
        _ => crate::env::enriched_path(),
    }
}

#[cfg(test)]
mod tests {
    use super::{agent_path, build_agent_command, shell_env_is_disabled};
    use crate::env_provider::{ResolvedEnv, ResolvedSource};
    use std::ffi::OsStr;
    use std::time::SystemTime;

    #[test]
    fn agent_path_appends_base_entries_to_provider_path() {
        let base = crate::env::enriched_path();
        let base_first = std::env::split_paths(&base).next().unwrap();
        let provider = std::env::join_paths(["/custom/bin"]).unwrap();
        let merged = agent_path(Some(&Some(provider.to_string_lossy().to_string())));
        let merged_paths = std::env::split_paths(&merged).collect::<Vec<_>>();

        assert_eq!(
            merged_paths.first().unwrap(),
            &std::path::PathBuf::from("/custom/bin")
        );
        assert!(
            merged_paths.iter().any(|path| path == &base_first),
            "merged PATH must retain enriched base entries; merged={merged:?}, base={base:?}"
        );
    }

    #[test]
    fn agent_path_ignores_provider_path_removal() {
        assert_eq!(agent_path(Some(&None)), crate::env::enriched_path());
    }

    #[test]
    fn disabled_shell_env_source_skips_readiness_gate() {
        let resolved = ResolvedEnv {
            vars: Default::default(),
            sources: vec![ResolvedSource {
                plugin_name: "shell-env".to_string(),
                detected: false,
                vars_contributed: 0,
                cached: false,
                evaluated_at: SystemTime::now(),
                error: Some("disabled".to_string()),
            }],
        };

        assert!(shell_env_is_disabled(&resolved));
    }

    #[test]
    fn teammate_command_env_var_name_matches_claude_code() {
        assert_eq!(
            super::CLAUDE_CODE_TEAMMATE_COMMAND,
            "CLAUDE_CODE_TEAMMATE_COMMAND"
        );
    }

    fn artifact_env(cmd: &tokio::process::Command) -> Option<Option<std::ffi::OsString>> {
        cmd.as_std()
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("CLAUDE_CODE_ARTIFACT"))
            .map(|(_, value)| value.map(|v| v.to_os_string()))
    }

    #[test]
    fn artifact_opt_in_enables_when_unset() {
        let mut cmd = crate::process::command("claude");
        super::apply_artifact_opt_in_with(&mut cmd, None);
        assert_eq!(artifact_env(&cmd), Some(Some("1".into())));
    }

    #[test]
    fn artifact_opt_in_keeps_value_set_on_command() {
        let mut cmd = crate::process::command("claude");
        cmd.env("CLAUDE_CODE_ARTIFACT", "0");
        super::apply_artifact_opt_in_with(&mut cmd, None);
        assert_eq!(artifact_env(&cmd), Some(Some("0".into())));
    }

    #[test]
    fn artifact_opt_in_keeps_explicit_removal_on_command() {
        let mut cmd = crate::process::command("claude");
        cmd.env_remove("CLAUDE_CODE_ARTIFACT");
        super::apply_artifact_opt_in_with(&mut cmd, None);
        assert_eq!(artifact_env(&cmd), Some(None));
    }

    #[test]
    fn artifact_opt_in_keeps_inherited_value() {
        let mut cmd = crate::process::command("claude");
        super::apply_artifact_opt_in_with(&mut cmd, Some(OsStr::new("0")));
        assert_eq!(artifact_env(&cmd), None);
    }

    #[test]
    fn artifact_mode_on_sets_the_opt_in_when_unset() {
        // prefer_documents, agent_chooses and documents-off all reach here.
        let mut cmd = crate::process::command("claude");
        super::apply_artifact_mode_with(&mut cmd, None, true);
        assert_eq!(artifact_env(&cmd), Some(Some("1".into())));
    }

    #[test]
    fn artifact_mode_off_leaves_the_variable_unset() {
        let mut cmd = crate::process::command("claude");
        super::apply_artifact_mode_with(&mut cmd, None, false);
        assert_eq!(artifact_env(&cmd), None);
    }

    #[test]
    fn artifact_mode_off_still_lets_an_explicit_value_win() {
        let mut cmd = crate::process::command("claude");
        cmd.env("CLAUDE_CODE_ARTIFACT", "1");
        super::apply_artifact_mode_with(&mut cmd, None, false);
        assert_eq!(artifact_env(&cmd), Some(Some("1".into())));
    }

    #[test]
    fn artifact_env_var_name_matches_claude_code() {
        assert_eq!(super::CLAUDE_CODE_ARTIFACT, "CLAUDE_CODE_ARTIFACT");
    }

    #[tokio::test]
    async fn agent_command_does_not_wrap_for_direnv_only() {
        let resolved = ResolvedEnv {
            vars: Default::default(),
            sources: vec![ResolvedSource {
                plugin_name: "env-direnv".to_string(),
                detected: true,
                vars_contributed: 0,
                cached: false,
                evaluated_at: SystemTime::now(),
                error: None,
            }],
        };

        let built = build_agent_command(
            OsStr::new("claude"),
            &["--print".to_string()],
            std::path::Path::new("/tmp"),
            Some(&resolved),
        )
        .await;

        assert_eq!(built.invocation_program, OsStr::new("claude"));
        assert_eq!(built.invocation_args, ["--print"]);
    }
}

/// What a process spawned by the agent (a Bash tool, a script) can do with the
/// bridge env it inherits.
#[cfg(test)]
mod hook_bridge_scope_tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::apply_hook_bridge_env;
    use crate::agent::AgentHookBridge;
    use crate::agent_mcp::bridge::{McpBridgeSession, Sink};
    use crate::agent_mcp::protocol::{BridgePayload, BridgeRequest, BridgeResponse};
    use crate::agent_mcp::server::{ENV_HOOK_TOKEN, ENV_SOCKET_ADDR, ENV_TOKEN, send_to_bridge};

    struct CountingSink(AtomicU32);

    impl Sink for CountingSink {
        fn handle(
            &self,
            _payload: BridgePayload,
        ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
            Box::pin(async move {
                self.0.fetch_add(1, Ordering::SeqCst);
                BridgeResponse::message("ok")
            })
        }
    }

    /// The env a child of the agent inherits from the helper.
    fn inherited_env(bridge: &AgentHookBridge) -> Vec<(String, String)> {
        let mut cmd = crate::process::command("true");
        apply_hook_bridge_env(&mut cmd, Some(bridge));
        cmd.as_std()
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect()
    }

    #[test]
    fn agent_env_carries_only_the_hook_credential() {
        let bridge = AgentHookBridge {
            command: "hook".into(),
            socket_addr: "s.sock".into(),
            hook_token: "hook-cred".into(),
            mcp_server_token: "full-token".into(),
        };
        let env = inherited_env(&bridge);
        assert!(env.iter().all(|(_, v)| v != "full-token"), "{env:?}");
        assert!(env.iter().all(|(k, _)| k != ENV_TOKEN));
        assert!(env.contains(&(ENV_HOOK_TOKEN.into(), "hook-cred".into())));
    }

    #[test]
    fn agent_env_drops_an_inherited_full_token() {
        for bridge in [
            None,
            Some(AgentHookBridge {
                command: "hook".into(),
                socket_addr: "s.sock".into(),
                hook_token: "hook-cred".into(),
                mcp_server_token: "full-token".into(),
            }),
        ] {
            let mut cmd = crate::process::command("true");
            cmd.env(ENV_TOKEN, "outer-full-token");
            apply_hook_bridge_env(&mut cmd, bridge.as_ref());
            assert!(
                cmd.as_std()
                    .get_envs()
                    .any(|(k, v)| k == ENV_TOKEN && v.is_none())
            );
        }
    }

    /// The hook command reads back exactly what the agent env provides.
    #[tokio::test]
    async fn hook_command_reads_the_agent_env_and_delivers_hook_events() {
        let sink = Arc::new(CountingSink(AtomicU32::new(0)));
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let bridge = AgentHookBridge::new("hook".into(), session.handle());
        let env = inherited_env(&bridge);
        let (socket, token) = crate::agent_mcp::hook::bridge_credentials(|name| {
            env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
        })
        .expect("hook finds its credentials");
        assert_eq!(token, session.handle().hook_token);

        let req = BridgeRequest {
            token,
            payload: BridgePayload::HookEvent {
                input: serde_json::json!({"hook_event_name": "SubagentStart", "agent_id": "a"}),
            },
        };
        assert!(send_to_bridge(&socket, &req).await.unwrap().ok);
        assert_eq!(sink.0.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn inherited_env_cannot_send_non_hook_payloads() {
        let sink = Arc::new(CountingSink(AtomicU32::new(0)));
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        let bridge = AgentHookBridge::new("hook".into(), session.handle());
        let env = inherited_env(&bridge);
        let socket = env
            .iter()
            .find(|(k, _)| k == ENV_SOCKET_ADDR)
            .map(|(_, v)| v.clone())
            .expect("socket env");

        // Try every inherited value as a credential.
        for (name, value) in &env {
            let req = BridgeRequest {
                token: value.clone(),
                payload: BridgePayload::ScheduleWakeup {
                    delay_seconds: Some(60),
                    fire_at: None,
                    prompt: "injected".into(),
                    reason: None,
                },
            };
            let resp = send_to_bridge(&socket, &req).await.unwrap();
            assert!(!resp.ok, "{name} from the agent env scheduled a wakeup");
        }
        assert_eq!(sink.0.load(Ordering::SeqCst), 0);
    }
}
