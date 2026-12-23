//! Claude Code's per-chat Remote Control. The process watcher handles
//! bridge status only. All transcript traffic goes through TurnOwnership.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use claudette::agent::{AgentEvent, AgentSession, StreamEvent};
use claudette::agent_backend::AgentBackendRuntimeHarness as Harness;
use claudette::model::{ChatRole, SessionStatus, WorkspaceStatus};

use super::{Event, TurnOptions, TurnOwnerGuard, Worker, migration, rt, with_db};
use crate::backend::Emitter;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Mode {
    #[default]
    Disabled,
    Armed,
    Pending,
    Starting,
    Ready,
    Live,
    Retrying,
    Error,
    Stopping,
}

#[derive(Clone, Default)]
pub(crate) struct Status {
    pub request: u64,
    pub mode: Mode,
    pub url: Option<String>,
    pub detail: Option<String>,
    /// Retain the power button after a failed disable or bridge error.
    pub connected_process: bool,
}

// Both the connect URL and CLI error messages can contain credentials.
impl std::fmt::Debug for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteControl")
            .field("request", &self.request)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl Status {
    pub fn new(request: u64, mode: Mode) -> Self {
        Self {
            request,
            mode,
            ..Self::default()
        }
    }

    fn emit(&self, emitter: &Emitter, chat: &str) {
        emitter.emit(Event::ClaudeRemote {
            chat: chat.to_owned(),
            status: self.clone(),
        });
    }
}

fn link(payload: &serde_json::Value) -> Option<String> {
    ["connect_url", "session_url"].iter().find_map(|key| {
        let raw = payload.get(key)?.as_str()?.trim();
        let url = reqwest::Url::parse(raw).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || raw.chars().any(char::is_control)
            || url
                .query_pairs()
                .any(|(k, v)| matches!(k.as_ref(), "bridge" | "environment") && v.trim().is_empty())
        {
            return None;
        }
        Some(raw.to_owned())
    })
}

/// Shared only with the existing per-process broadcast reader. Disposing a
/// process terminates its status stream even if the chat id gets reused.
#[derive(Default, Clone)]
pub(in crate::backend) struct Bridge {
    state: Arc<Mutex<Control>>,
    config: Option<PathBuf>,
}

#[derive(Default)]
struct Control {
    status: Status,
    pending: bool,
    exited: bool,
}

impl Bridge {
    pub(super) fn new(config: Option<PathBuf>) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub(super) fn active(&self) -> bool {
        let inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        !inner.exited && (inner.pending || inner.status.connected_process)
    }

    pub(super) fn exited(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).exited
    }

    pub(super) fn start(&self, request: u64, enable: bool) -> Result<(), String> {
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if inner.exited {
            return Err("Claude process exited".into());
        }
        if inner.pending {
            return Err("Remote Control is already changing".into());
        }
        inner.pending = true;
        if enable {
            inner.status = Status::new(request, Mode::Starting);
        } else {
            inner.status.request = request;
        }
        Ok(())
    }

    pub(in crate::backend) fn observe(&self, emitter: &Emitter, chat: &str, event: &AgentEvent) {
        let AgentEvent::Stream(StreamEvent::System {
            subtype,
            state,
            detail,
            ..
        }) = event
        else {
            return;
        };
        if subtype != "bridge_state" {
            return;
        }
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if inner.exited || (!inner.status.connected_process && !inner.pending) {
            return;
        }
        let status = &mut inner.status;
        status.mode = match state.as_deref() {
            Some("connected") => Mode::Live,
            Some("reconnecting" | "retrying") => Mode::Retrying,
            Some("error" | "failed") => Mode::Error,
            Some("ready" | "listening" | "initialized") => Mode::Ready,
            _ => status.mode,
        };
        status.detail = detail.clone();
        // The CLI may publish its first state before the control response.
        if !inner.pending {
            inner.status.emit(emitter, chat);
        }
    }

    fn complete(
        &self,
        emitter: &Emitter,
        chat: &str,
        enable: bool,
        response: Result<Option<String>, String>,
    ) -> bool {
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        inner.pending = false;
        if inner.exited {
            return false;
        }
        let status = &mut inner.status;
        match response {
            Ok(url) if enable => {
                if status.mode == Mode::Starting {
                    status.mode = Mode::Ready;
                }
                status.url = url;
                status.connected_process = true;
            }
            Ok(_) => *status = Status::new(status.request, Mode::Disabled),
            Err(error) => {
                status.mode = Mode::Error;
                // A timeout is not an acknowledgement of shutdown.
                status.connected_process |=
                    error.starts_with("Timed out waiting for Claude Remote Control");
                status.detail = Some(error);
            }
        }
        status.emit(emitter, chat);
        status.connected_process
    }

    pub(in crate::backend) fn close(&self, emitter: &Emitter, chat: &str) {
        let mut inner = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.exited && (inner.pending || inner.status.connected_process) {
            Status::new(inner.status.request, Mode::Disabled).emit(emitter, chat);
        }
        inner.exited = true;
        inner.status = Status::default();
    }
}

struct Target {
    workspace: String,
    path: String,
    title: String,
    first_turn: bool,
}

async fn target(w: &Worker, chat: &str) -> Result<Target, String> {
    let id = chat.to_owned();
    with_db(w, move |db| {
        let session = db
            .get_chat_session(&id)
            .map_err(|e| e.to_string())?
            .filter(|s| s.status == SessionStatus::Active)
            .ok_or("Chat is no longer active")?;
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|ws| {
                ws.id == session.workspace_id
                    && ws.status == WorkspaceStatus::Active
                    && !ws.sleeping
            })
            .ok_or("Open an active workspace to start Claude Remote Control")?;
        let path = ws
            .worktree_path
            .filter(|p| std::path::Path::new(p).is_dir())
            .ok_or("Workspace has no worktree")?;
        let name = session.name.trim();
        let first_turn = session.turn_count == 0;
        let title = if !name.is_empty() && name != "New chat" || first_turn {
            name.to_owned()
        } else {
            db.list_chat_messages_for_session(&id)
                .unwrap_or_default()
                .into_iter()
                .find(|m| m.role == ChatRole::User && !m.content.trim().is_empty())
                .map(|m| {
                    m.content
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(75)
                        .collect()
                })
                .unwrap_or(ws.name)
        };
        Ok(Target {
            workspace: ws.id,
            path,
            title,
            first_turn,
        })
    })
    .await
}

struct Process {
    session: Arc<AgentSession>,
    sid: String,
    bridge: Bridge,
}

async fn current(w: &Worker, chat: &str) -> Option<Process> {
    let mut sessions = w.runtime.sessions.lock().await;
    let live = sessions.get(chat)?;
    if live.remote.exited() {
        // Do not signal an exited process whose pid may already be reused.
        sessions.remove(chat);
        return None;
    }
    Some(Process {
        session: live.session.clone(),
        sid: live.session_id.clone(),
        bridge: live.remote.clone(),
    })
}

async fn resume(
    w: &Worker,
    chat: &str,
    ws: &str,
    options: &TurnOptions,
) -> Result<Option<Process>, String> {
    let mut ctx = super::prepare(w, ws, chat, options, false, true).await?;
    if ctx.backend.effective_harness() != Harness::ClaudeCode {
        return Err("Remote Control requires Claude Code".into());
    }
    claudette::env::wait_for_shell_env_probe().await;
    let settings = super::settings_for(w, &ctx, chat, options).await?;
    let owner = migration::Owner::new(settings.backend_runtime.harness, settings.chrome_enabled);
    migration::prepare(w, &mut ctx, chat, owner, false).await?;
    // A provider transfer needs a real prompt for the history prelude.
    let Some(expected) = ctx.saved_session_id.as_deref() else {
        return Ok(None);
    };
    let sig = super::signature(&settings, options, &ctx.effective_permission_level);
    let tools = claudette::permissions::tools_for_level(&ctx.effective_permission_level);
    let env = super::resolve_workspace_env(w, &ctx).await;
    let (_, sid, _) = super::spawn_session(w, &ctx, chat, settings, sig, &tools, &env).await?;
    if sid != expected {
        super::close_session(w, chat.to_owned()).await;
        return Err(
            "Claude could not resume this conversation. Send a message and try again.".into(),
        );
    }
    migration::register(w, &ctx, chat, &sid, owner).await;
    current(w, chat)
        .await
        .ok_or_else(|| "Claude process exited".into())
        .map(Some)
}

async fn prepare(
    w: &Worker,
    chat: &str,
    request: u64,
    options: &TurnOptions,
) -> Result<Option<Process>, String> {
    let target = target(w, chat).await?;
    let turn_id = super::next_turn_id();
    // A Finished event can reach the UI just before the old owner releases
    // its slot. Wait briefly for that commit without holding a session lock.
    let mut attempts = 0;
    while !w
        .runtime
        .try_reserve_turn(&target.workspace, chat, turn_id, rt::TurnKind::Hosted)?
    {
        if attempts >= 10 {
            return Err("Wait for the current turn to finish".into());
        }
        attempts += 1;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let _guard = TurnOwnerGuard {
        worker: w,
        chat_session_id: chat.into(),
        turn_id,
    };
    let process = match current(w, chat).await {
        Some(p) => p,
        None if target.first_turn => return Ok(None),
        None => match resume(w, chat, &target.workspace, options).await? {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    if !matches!(process.session.as_ref(), AgentSession::ClaudeCode(_)) {
        return Err("Remote Control requires Claude Code".into());
    }
    if !target.first_turn {
        let sid = process.sid.clone();
        let account = process.bridge.config.clone();
        let _ = crate::backend::blocking(move || {
            let result = match account {
                Some(dir) => claudette::agent::persist_claude_custom_title_in(
                    &dir,
                    &target.path,
                    &sid,
                    &target.title,
                ),
                None => {
                    claudette::agent::persist_claude_custom_title(&target.path, &sid, &target.title)
                }
            };
            if result.is_err() {
                tracing::warn!(target:"claudette::egui","Could not pin the Claude session title");
            }
        })
        .await;
    }
    process.bridge.start(request, true)?;
    Ok(Some(process))
}

pub(in crate::backend) async fn set(
    w: &Worker,
    chat: String,
    request: u64,
    options: Option<Box<TurnOptions>>,
) {
    let enabled = options.is_some();
    let target = match options {
        Some(options) => prepare(w, &chat, request, &options).await,
        None => match current(w, &chat).await.filter(|p| p.bridge.active()) {
            Some(p) => p.bridge.start(request, false).map(|()| Some(p)),
            None => Ok(None),
        },
    };
    let process = match target {
        Ok(Some(p)) => p,
        Ok(None) => {
            Status::new(request, if enabled { Mode::Armed } else { Mode::Disabled })
                .emit(&w.emitter, &chat);
            return;
        }
        Err(error) => {
            let mut status = Status::new(request, Mode::Error);
            status.detail = Some(error);
            status.emit(&w.emitter, &chat);
            return;
        }
    };
    let AgentSession::ClaudeCode(cli) = process.session.as_ref() else {
        unreachable!("checked Claude harness")
    };
    if enabled {
        cli.route_remote_turns(true);
    }
    let result = cli
        .set_remote_control(enabled)
        .await
        .map(|r| r.response.as_ref().and_then(link));
    let keep = process.bridge.complete(&w.emitter, &chat, enabled, result);
    cli.route_remote_turns(keep);
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent::parse_stream_line;

    #[test]
    fn remote_control_prefers_valid_connect_urls_without_logging_credentials() {
        let mut payload = serde_json::json!({"connect_url":" https://example.test/connect?bridge=secret ","session_url":"https://example.test/session"});
        let status = Status {
            url: link(&payload),
            detail: Some("bad secret".into()),
            ..Status::default()
        };
        assert_eq!(
            status.url.as_deref(),
            Some("https://example.test/connect?bridge=secret")
        );
        assert!(!format!("{status:?}").contains("secret"));
        for url in [
            "https://example.test/?bridge=",
            "https://example.test/?environment=&a=b",
            "file:///tmp/fake",
            "javascript:alert(1)",
            "http://user@example.test/",
            "bad",
        ] {
            payload["connect_url"] = url.into();
            assert_eq!(
                link(&payload).as_deref(),
                Some("https://example.test/session")
            );
        }
        payload["session_url"] = "file:///tmp/other".into();
        assert_eq!(link(&payload), None);
    }

    #[test]
    fn remote_control_observes_early_connect_and_recovers_after_disable_failure() {
        let (emitter, events) = Emitter::test_pair();
        let bridge = Bridge::default();
        let send = |state: &str| {
            let line = serde_json::json!({"type":"system","subtype":"bridge_state","state":state})
                .to_string();
            bridge.observe(
                &emitter,
                "chat",
                &AgentEvent::Stream(parse_stream_line(&line).unwrap()),
            );
        };
        let next = || match events.try_recv().unwrap() {
            Event::ClaudeRemote { chat, status } => {
                assert_eq!(chat, "chat");
                status
            }
            _ => panic!("unexpected event"),
        };
        send("connected");
        assert!(events.try_recv().is_err());
        bridge.start(3, true).unwrap();
        assert!(bridge.active());
        send("connected");
        assert!(events.try_recv().is_err());
        assert!(bridge.complete(
            &emitter,
            "chat",
            true,
            Ok(Some("https://example.test".into()))
        ));
        assert_eq!(next().mode, Mode::Live);
        send("reconnecting");
        assert_eq!(next().mode, Mode::Retrying);
        send("ready");
        assert_eq!(next().mode, Mode::Ready);
        bridge.start(4, false).unwrap();
        assert!(bridge.complete(&emitter, "chat", false, Err("still live".into())));
        let failure = next();
        assert!(failure.connected_process);
        assert_eq!(failure.mode, Mode::Error);
        assert!(failure.url.is_some());
        send("connected");
        assert_eq!(next().request, 4);
        bridge.start(5, false).unwrap();
        assert!(!bridge.complete(&emitter, "chat", false, Ok(None)));
        assert_eq!(next().mode, Mode::Disabled);
        send("connected");
        assert!(events.try_recv().is_err());
        assert!(!bridge.active());
    }

    #[test]
    fn remote_control_exit_during_handshake_cannot_republish_a_link() {
        let (emitter, events) = Emitter::test_pair();
        let bridge = Bridge::default();
        bridge.start(1, true).unwrap();
        bridge.close(&emitter, "chat");
        assert!(!bridge.complete(
            &emitter,
            "chat",
            true,
            Ok(Some("https://example.test".into()))
        ));
        assert!(bridge.exited());
        assert!(!bridge.active());
        assert!(bridge.start(2, true).is_err());
        assert!(matches!(
            events.try_recv(),
            Ok(Event::ClaudeRemote {
                status: Status {
                    mode: Mode::Disabled,
                    request: 1,
                    ..
                },
                ..
            })
        ));
        assert!(events.try_recv().is_err());
    }
}
