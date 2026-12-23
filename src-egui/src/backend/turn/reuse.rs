//! Decide whether to reuse a process before committing the user's prompt.
//! An idle turn can still have active Bash jobs that own the old process.

use super::{Session, Signature, Worker, env_drift::Stamp, rt};

const COMMAND: &str = "A background command is still running. Wait for it to finish or stop it in the Claudette terminal";
const AGENT: &str =
    "A background agent or workflow is still running. Wait for it to finish or stop it";

fn check_deferred_restart(
    old: &Signature,
    next: &Signature,
    tools_changed: bool,
    plugins_changed: bool,
) -> Result<(), String> {
    // Cosmetic/model preferences can wait, but never hand a new prompt
    // to a different provider or a process with stale access or tools.
    if plugins_changed {
        return Err(format!("{COMMAND} before reloading changed plugins."));
    }
    if old.harness != next.harness
        || old.runtime_hash != next.runtime_hash
        || old.permission_level != next.permission_level
        || old.plan_mode != next.plan_mode
        || old.additional_dirs != next.additional_dirs
        || old.chrome != next.chrome
        || old.extra_claude_flags != next.extra_claude_flags
        || tools_changed
    {
        return Err(format!(
            "{COMMAND} before switching provider or access settings."
        ));
    }
    Ok(())
}

pub(super) async fn prepare(
    w: &Worker,
    chat_session_id: &str,
    next: &Signature,
    allowed_tools: &[String],
    env: Option<&Stamp>,
) -> Result<Option<Session>, String> {
    let mut sessions = w.runtime.sessions.lock().await;
    let Some(live) = sessions.get(chat_session_id) else {
        return Ok(None);
    };
    if live.remote.exited() {
        sessions.remove(chat_session_id);
        drop(sessions);
        let stale_ids = w.runtime.drain_pending(chat_session_id);
        crate::backend::mcp_bridge::resolved(w, chat_session_id, stale_ids);
        return Ok(None);
    }
    let tools_changed = live.allowed_tools != allowed_tools;
    // Environment drift alone waits for background work and Remote Control
    // without refusing the send: the checks below only guard the rest.
    let restart = live.mcp_config_dirty
        || tools_changed
        || env.is_some_and(|env| *env != live.env)
        || rt::drifted(&live.sig, live.exited_plan, next);
    // A moved untrusted-code gate waits for nothing.
    let gate_moved = env.is_some_and(|env| live.env.gate_moved(env));
    // Keep the CLI and its live link for cosmetic changes. Never inherit
    // stale access, provider credentials or MCP tools across a send.
    let bridge = restart && !gate_moved && live.remote.active();
    if bridge {
        check_deferred_restart(&live.sig,next,tools_changed,live.mcp_config_dirty)
            .map_err(|_|"Turn off Claude Remote Control before changing provider, plugins or access settings.".to_owned())?;
    }
    let agents = live.progress.busy();
    let defer = restart
        && !gate_moved
        && !bridge
        && (agents
            || w.runtime
                .shell_tasks
                .running(chat_session_id, live.session.pid())
                .await);
    if defer {
        check_deferred_restart(&live.sig, next, tools_changed, live.mcp_config_dirty).map_err(
            |e| {
                if agents { e.replace(COMMAND, AGENT) } else { e }
            },
        )?;
    }
    if !restart || defer || bridge {
        return Ok(Some((
            live.session.clone(),
            live.session_id.clone(),
            live.progress.clone(),
        )));
    }
    let old = sessions.remove(chat_session_id);
    drop(sessions);
    let stale_ids = w.runtime.drain_pending(chat_session_id);
    crate::backend::mcp_bridge::resolved(w, chat_session_id, stale_ids);
    if let Some(old) = old {
        let _ = claudette::agent::stop_agent_graceful(old.session.pid()).await;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use claudette::env_provider::ResolvedEnv;

    use super::{Stamp, check_deferred_restart, prepare};
    use crate::backend::turn::test_live::Fixture;
    use crate::backend::turn::{AgentSettings, TurnOptions, signature};

    /// The process still has the config, hooks and MCP servers of the other
    /// side of the gate, so neither a running background agent nor Claude
    /// Remote Control keeps it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_moved_code_gate_restarts_a_busy_agent_and_an_ordinary_change_waits() {
        let env = |key: &str| {
            let mut env = ResolvedEnv::default();
            env.vars.insert(key.to_string(), Some("1".to_string()));
            Stamp::of(&env)
        };
        let gate = claudette::code_trust::ENV_UNTRUSTED;
        for (key, agents, remote, restarts) in [
            ("OTHER", true, false, false),
            ("OTHER", false, true, false),
            ("OTHER", false, false, true),
            (gate, true, false, true),
            (gate, false, true, true),
            (gate, true, true, true),
        ] {
            let f = Fixture::new();
            let chat = f.workspace("w");
            let mut child = claudette::process::std_command("sleep")
                .arg("60")
                .spawn()
                .unwrap();
            let _agent = f.live("w", &chat, "full", child.id()).await;
            let sig = {
                let sessions = f.w.runtime.sessions.lock().await;
                sessions[&chat].progress.set_busy_for_test(agents);
                if remote {
                    sessions[&chat].remote.start(1, true).unwrap();
                }
                sessions[&chat].sig.clone()
            };
            let tools = claudette::permissions::tools_for_level("full");
            let kept = prepare(&f.w, &chat, &sig, &tools, Some(&env(key))).await;
            assert_eq!(kept.unwrap().is_none(), restarts, "{key}");
            let mut stopped = false;
            for _ in 0..if restarts { 100 } else { 1 } {
                stopped = child.try_wait().unwrap().is_some();
                if stopped {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            let _ = child.kill();
            assert_eq!(stopped, restarts, "{key}");
        }
    }

    #[test]
    fn running_job_blocks_changed_tools_plugins_and_permissions_but_can_defer_effort() {
        let old = signature(&AgentSettings::default(), &TurnOptions::default(), "full");
        let mut next = old.clone();
        next.effort = Some("high".into());
        assert!(check_deferred_restart(&old, &next, false, false).is_ok());
        assert!(
            check_deferred_restart(&old, &next, false, true)
                .unwrap_err()
                .contains("plugins")
        );
        assert!(check_deferred_restart(&old, &next, true, false).is_err());
        next.chrome = true;
        assert!(check_deferred_restart(&old, &next, false, false).is_err());
        next.chrome = false;
        next.harness = claudette::agent_backend::AgentBackendRuntimeHarness::CodexAppServer;
        assert!(check_deferred_restart(&old, &next, false, false).is_err());
        next.harness = old.harness;
        next.permission_level = "readonly".into();
        assert!(check_deferred_restart(&old, &next, false, false).is_err());
    }
}
