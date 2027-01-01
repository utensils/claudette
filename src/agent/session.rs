use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::AsyncBufReadExt;
use tokio::io::BufReader;
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::env::WorkspaceEnv;
use crate::process::sanitize_claude_subprocess_env;

use super::AgentSettings;
use super::args::{
    build_settings_json, build_stdin_message_with_uuid, build_steering_stdin_message,
    is_review_session, native_scheduling_disallow, permission_mode,
};
use super::binary::resolve_claude_path;
use super::claude_subagents::{
    ClaudeControlAttribution, ClaudeSubagentControls, is_interactive_control_tool,
};
use super::detached_turn::{ControlRequestDelivery, DetachedTurnSignal, TurnOwnership};
use super::environment::{
    apply_artifact_opt_in, apply_hook_bridge_env, apply_teammate_command_override,
    build_agent_command,
};
use super::process::{AgentEvent, TurnHandle};
use super::provider_subagents::{ChildApprovals, ChildControlReplay};
use super::types::{
    ControlRequestInner, ControlResponsePayload, FileAttachment, StreamEvent, parse_stream_line,
};

const CLAUDE_CODE_EXIT_AFTER_STOP_DELAY: &str = "CLAUDE_CODE_EXIT_AFTER_STOP_DELAY";
const PERSISTENT_SESSION_IDLE_KEEPALIVE_MS: &str = "2147483647";
const PERSISTENT_SESSION_STDIN_KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(1);

type PersistentStdin = Arc<tokio::sync::Mutex<Box<dyn tokio::io::AsyncWrite + Unpin + Send>>>;

/// RAII guard indicating that an external-turn monitor (e.g. Claude Remote
/// Control) is actively consuming `Phase::External` events on a
/// [`PersistentSession`]. Dropped when the monitor exits.
pub struct ExternalTurnMonitorGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for ExternalTurnMonitorGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Release);
    }
}

#[derive(Default)]
struct CumulativeCostTracker {
    last_total_usd: f64,
}

impl CumulativeCostTracker {
    /// Convert Claude Code's process-cumulative `result.total_cost_usd` into
    /// this turn's incremental spend. Each [`PersistentSession`] owns its own
    /// tracker, so spawning a fresh process starts again at `0.0`.
    fn normalize(&mut self, reported: Option<f64>) -> Option<f64> {
        let reported = reported?;
        if !reported.is_finite() || reported < 0.0 {
            return None;
        }
        if reported == 0.0 {
            // Zero-cost / pre-call error results (e.g. "Prompt is too long")
            // report `total_cost_usd: 0` without resetting the process total.
            return Some(0.0);
        }
        const EPSILON: f64 = 1e-9;
        if reported + EPSILON >= self.last_total_usd {
            let delta = (reported - self.last_total_usd).max(0.0);
            if reported > self.last_total_usd {
                self.last_total_usd = reported;
            }
            Some(delta)
        } else {
            // Reported total dropped to a smaller positive value (e.g. an
            // upstream CLI reset or per-turn reporting): treat as a fresh cost.
            self.last_total_usd = reported;
            Some(reported)
        }
    }
}

#[derive(Default)]
struct RouterState {
    ownership: TurnOwnership,
    subagents: ClaudeSubagentControls,
    resumes: super::subagent_tracking::ClaudeResumes,
    cost: CumulativeCostTracker,
}

/// Single entry point for every event the persistent process produces.
///
/// It runs every event through [`ClaudeSubagentControls`] and
/// [`TurnOwnership`] under one lock:
/// - Subagent-attributed `control_request: can_use_tool` events go straight to
///   [`ChildApprovals`] (exposed via [`PersistentSession::child_control_replay`])
///   so the process-lifetime observer answers them once regardless of parent
///   turn state.
/// - Main-session `can_use_tool` events go to the active turn owner (`Hosted`,
///   `Detached`, or a monitored `External` turn); when no turn owns them
///   (`Idle`, `Pending`, or a closed/missing turn consumer), they fall back to
///   [`ChildApprovals`] so they are never silently dropped.
/// - Senders register under the same lock, so ownership never depends on how
///   quickly any subscriber drains its receiver.
struct EventRouter {
    event_tx: tokio::sync::broadcast::Sender<AgentEvent>,
    state: std::sync::Mutex<RouterState>,
    child_approvals: ChildApprovals,
    /// Present once [`PersistentSession::take_detached_turns`] was called.
    /// Without a consumer, detached-turn signals are dropped.
    detached_tx: std::sync::Mutex<Option<mpsc::UnboundedSender<DetachedTurnSignal>>>,
    /// Number of active external-turn monitors (Claude Remote Control).
    external_turn_monitors: Arc<AtomicUsize>,
}

impl EventRouter {
    fn new(event_tx: tokio::sync::broadcast::Sender<AgentEvent>) -> Self {
        Self {
            event_tx,
            state: std::sync::Mutex::new(RouterState::default()),
            child_approvals: ChildApprovals::default(),
            detached_tx: std::sync::Mutex::new(None),
            external_turn_monitors: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn route(&self, mut event: AgentEvent) {
        if matches!(event, AgentEvent::ProcessExited(_)) {
            self.child_approvals.closed(&self.event_tx);
        }

        let (attribution, signals, control_delivery) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let AgentEvent::Stream(StreamEvent::Result { total_cost_usd, .. }) = &mut event {
                *total_cost_usd = state.cost.normalize(*total_cost_usd);
            }
            state.resumes.observe(&event, &self.event_tx);
            if let Some(attribution) = state.subagents.observe_and_attribute(&event) {
                (
                    Some(attribution),
                    Vec::new(),
                    ControlRequestDelivery::NotApplicable,
                )
            } else {
                let (signals, delivery) = state.ownership.observe_event(&event);
                (None, signals, delivery)
            }
        };

        if let Some(attribution) = attribution {
            self.forward_to_child_approvals(event, Some(attribution));
            return;
        }

        if let AgentEvent::Stream(StreamEvent::ControlRequest {
            request_id,
            request: ControlRequestInner::Unknown,
        }) = &event
        {
            tracing::warn!(
                target: "claudette::agent",
                request_id = %request_id,
                "ignoring unsupported control_request subtype"
            );
        }

        let is_can_use_tool = matches!(
            &event,
            AgentEvent::Stream(StreamEvent::ControlRequest {
                request: ControlRequestInner::CanUseTool { .. },
                ..
            })
        );

        if is_can_use_tool {
            let claimed = match control_delivery {
                ControlRequestDelivery::Hosted => true,
                ControlRequestDelivery::Detached => self.deliver_detached(signals),
                ControlRequestDelivery::External => {
                    self.external_turn_monitors.load(Ordering::Acquire) > 0
                }
                ControlRequestDelivery::Unclaimed | ControlRequestDelivery::NotApplicable => false,
            };
            if !claimed {
                self.forward_to_child_approvals(event, None);
                return;
            }
            let _ = self.event_tx.send(event);
            return;
        }

        let _ = self.event_tx.send(event);
        self.deliver_detached(signals);
    }

    fn forward_to_child_approvals(
        &self,
        event: AgentEvent,
        attribution: Option<ClaudeControlAttribution>,
    ) {
        let (request_id, tool_name, needs_approval_status) = match &event {
            AgentEvent::Stream(StreamEvent::ControlRequest {
                request_id,
                request:
                    ControlRequestInner::CanUseTool {
                        tool_name, input, ..
                    },
            }) => (
                request_id.clone(),
                tool_name.clone(),
                is_interactive_control_tool(tool_name, input),
            ),
            _ => return,
        };
        let label_child = attribution.as_ref().map(ClaudeControlAttribution::label_id);
        let status_child = attribution
            .as_ref()
            .and_then(ClaudeControlAttribution::status_run_id);
        if self.event_tx.receiver_count() == 0 {
            tracing::warn!(
                target: "claudette::agent",
                request_id = %request_id,
                tool_name = %tool_name,
                subagent_run_id = label_child,
                "control_request queued with no active process observer"
            );
        }
        self.child_approvals.forward_with_options(
            event,
            "claude",
            label_child,
            status_child,
            needs_approval_status,
            &self.event_tx,
        );
    }

    /// Register a prompt about to be written to stdin and return the
    /// receiver for its turn (see [`TurnOwnership::reserve`]).
    fn reserve(&self, user_message_uuid: &str) -> mpsc::UnboundedReceiver<AgentEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.ownership.reserve(user_message_uuid, tx);
        rx
    }

    fn cancel(&self, user_message_uuid: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.ownership.cancel(user_message_uuid);
    }

    /// Deliver signals to the detached-turn consumer. Returns `true` when a
    /// live consumer accepted every signal.
    fn deliver_detached(&self, signals: impl IntoIterator<Item = DetachedTurnSignal>) -> bool {
        let detached_tx = self.detached_tx.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = detached_tx.as_ref() else {
            return false;
        };
        let mut delivered = true;
        for signal in signals {
            if tx.send(signal).is_err() {
                delivered = false;
            }
        }
        delivered
    }
}

/// A persistent Claude CLI process that stays alive across turns.
///
/// Instead of spawning a new `claude --print` per turn (which kills MCP server
/// subprocesses), this keeps a single process alive and sends turns via stdin
/// using `--input-format stream-json`. MCP servers and their state (e.g.
/// playwright browser) persist for the session lifetime.
pub struct PersistentSession {
    pid: u32,
    stdin: PersistentStdin,
    router: Arc<EventRouter>,
    /// Redacted `claude …` argv captured at process spawn. Replayed into
    /// `event_tx` from inside [`send_turn`] (after the first subscribe)
    /// because `broadcast::Sender::send` silently drops messages when
    /// the receiver count is zero — emitting at start time would lose
    /// the banner before any subscriber attaches.
    invocation_line: String,
    /// Set to true on first replay so subsequent turns don't re-emit.
    /// The DB and UI both gate on first-emit-wins, but skipping the
    /// re-broadcast avoids wasted work on every turn.
    invocation_emitted: AtomicBool,
    keep_alive_task: tokio::task::JoinHandle<()>,
}

impl PersistentSession {
    /// Start a new persistent session process.
    ///
    /// The process is spawned with `--input-format stream-json` and no prompt
    /// argument. Turns are sent via [`send_turn`] which writes `SDKUserMessage`
    /// lines to stdin.
    #[allow(clippy::too_many_arguments)]
    #[tracing::instrument(
        level = "debug",
        target = "claudette::agent",
        skip_all,
        fields(
            working_dir = %working_dir.display(),
            session_id = %session_id,
            is_resume,
            allowed_tools_count = allowed_tools.len(),
            has_custom_instructions = custom_instructions.is_some(),
        ),
    )]
    pub async fn start(
        working_dir: &Path,
        session_id: &str,
        is_resume: bool,
        allowed_tools: &[String],
        custom_instructions: Option<&str>,
        settings: &AgentSettings,
        ws_env: Option<&WorkspaceEnv>,
        resolved_env: Option<&crate::env_provider::ResolvedEnv>,
        agent_identity: Option<&crate::child_run::AgentIdentity>,
    ) -> Result<Self, String> {
        let trust = crate::code_trust::for_spawn(working_dir, resolved_env);
        let settings = &*crate::code_trust::agent::claude_settings(settings, trust);
        let args = build_persistent_args(
            session_id,
            is_resume,
            allowed_tools,
            custom_instructions,
            settings,
        );
        let args = crate::code_trust::agent::claude_args(args, trust, || {
            crate::code_trust::agent::claude_plugins(&settings.backend_runtime, resolved_env)
        })?;

        // Pre-check the working directory exists so a deleted worktree does
        // not surface as a misleading MISSING_CLI sentinel — see
        // [`crate::missing_cli`] module docs.
        crate::missing_cli::precheck_cwd(working_dir)?;

        let claude_path = resolve_claude_path().await;
        let built_command =
            build_agent_command(claude_path.as_os_str(), &args, working_dir, resolved_env).await;
        let invocation_program = built_command.invocation_program.clone();
        let invocation_args = built_command.invocation_args.clone();
        let mut cmd = built_command.command;
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        sanitize_claude_subprocess_env(&mut cmd);

        // build_agent_command applies the merged env-provider map for direct
        // spawns, or wraps Nix workspaces in `nix develop --command` so the
        // persistent agent gets the clean devshell instead of direnv/profile
        // output.
        settings.backend_runtime.apply_to_command(&mut cmd);

        cmd.env_remove("CLAUDE_CODE_DISABLE_1M_CONTEXT");
        if settings.disable_1m_context {
            cmd.env("CLAUDE_CODE_DISABLE_1M_CONTEXT", "1");
        }
        apply_hook_bridge_env(&mut cmd, settings.hook_bridge.as_ref());

        apply_artifact_opt_in(&mut cmd, settings.claude_artifact_opt_in);

        // Last, so it sees every override the steps above set or removed.
        super::model_aliases::apply_pinned_model_aliases(
            &mut cmd,
            !settings.backend_runtime.env.is_empty(),
        );

        apply_teammate_command_override(&mut cmd, settings.team_agent_session_tabs_enabled);

        if let Some(env) = ws_env {
            env.apply(&mut cmd);
        }
        crate::child_run::apply_agent_identity(&mut cmd, agent_identity);

        // Claude Code's headless SDK path can otherwise let the process exit
        // after a Remote Control-origin turn leaves stdin idle. Claudette owns
        // process lifetime for PersistentSession, so keep the child alive.
        apply_persistent_session_idle_keepalive(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| {
            crate::missing_cli::map_spawn_err(&e, "claude", || {
                format!("Failed to spawn persistent session at {claude_path:?}: {e}")
            })
        })?;

        let pid = child
            .id()
            .ok_or_else(|| "Process exited immediately".to_string())?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to capture stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture stdout".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "Failed to capture stderr".to_string())?;

        let stdin: PersistentStdin = Arc::new(tokio::sync::Mutex::new(Box::new(stdin)));
        let keep_alive_task = start_persistent_session_stdin_keep_alive(stdin.clone());

        let (event_tx, _) = tokio::sync::broadcast::channel::<AgentEvent>(2048);
        let router = Arc::new(EventRouter::new(event_tx));

        // Capture the redacted invocation here (argv is only built once for
        // a persistent session) and replay it on the first `send_turn` —
        // see the field doc on `invocation_line` for why we don't emit now.
        let invocation_line =
            super::args::format_redacted_invocation(&invocation_program, &invocation_args);

        // Background stdout reader — runs for the session lifetime.
        let tx = router.clone();
        let reader_pid = pid;
        tokio::spawn(async move {
            let reader = BufReader::new(stdout);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                match parse_stream_line(&line) {
                    Ok(event) => {
                        tx.route(AgentEvent::Stream(event));
                    }
                    Err(e) => {
                        // Stamp the persistent CLI's PID so concurrent
                        // sessions in a multi-instance dev run can be
                        // demuxed in the log file.
                        tracing::warn!(
                            target: "claudette::agent",
                            subsystem = "persistent",
                            pid = reader_pid,
                            error = %e,
                            line = %line,
                            "stream-json parse failed"
                        );
                    }
                }
            }
        });

        // Background stderr reader. Auth and transport failures can be
        // stderr-only, so forward lines through the same broadcast channel the
        // per-turn receiver already consumes.
        let stderr_pid = pid;
        let tx_stderr = router.clone();
        let stderr_task = tokio::spawn(async move {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    tracing::warn!(
                        target: "claudette::agent",
                        subsystem = "persistent",
                        pid = stderr_pid,
                        line = %line,
                        "claude stderr"
                    );
                    tx_stderr.route(AgentEvent::Stderr(line));
                }
            }
        });

        // Process exit watcher — broadcasts ProcessExited when the child dies.
        // Owns the child handle; the process stays alive until it exits naturally
        // (stdin closed) or is killed via stop_agent(pid).
        let tx_exit = router.clone();
        tokio::spawn(async move {
            let status = child.wait().await.ok().and_then(|s| s.code());
            let _ = stderr_task.await;
            tx_exit.route(AgentEvent::ProcessExited(status));
        });

        Ok(Self {
            pid,
            stdin,
            router,
            invocation_line,
            invocation_emitted: AtomicBool::new(false),
            keep_alive_task,
        })
    }

    /// Send a turn's prompt and return a handle for receiving that turn's events.
    ///
    /// The returned `TurnHandle` receives events until a `Result` event (turn
    /// complete) or `ProcessExited` (session died).
    /// Send a new turn to the persistent process via stdin.
    ///
    /// # Single-turn invariant
    ///
    /// Only one turn may be in flight at a time. The CLI serializes turns
    /// internally via `--input-format stream-json`, and the Tauri command
    /// layer checks `agent_status == Running` before allowing a new send.
    /// The returned `TurnHandle` receives the events of the turn this prompt
    /// runs in, through its `Result` (see [`super::detached_turn`]).
    pub async fn send_turn(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
    ) -> Result<TurnHandle, String> {
        self.send_turn_with_uuid(prompt, attachments, &uuid::Uuid::new_v4().to_string())
            .await
    }

    /// Send a turn with a caller-provided user-message UUID.
    ///
    /// Claudette uses this when Remote Control is enabled so its raw monitor
    /// can ignore `--replay-user-messages` echoes for local stdin turns.
    pub async fn send_turn_with_uuid(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
        user_message_uuid: &str,
    ) -> Result<TurnHandle, String> {
        // Register BEFORE writing to stdin: the router hands this prompt's
        // turn (matched by the echoed UUID) to `turn_rx`, and nothing else.
        let mut turn_rx = self.router.reserve(user_message_uuid);

        // Replay the captured invocation now that a receiver is registered.
        // Gated by the AtomicBool so we only do the round-trip once per
        // session; both the DB write helper and the UI's
        // `applyCommandLineEvent` are first-emit-wins anyway, so a missed gate
        // would be cosmetic, not correctness — but skipping is cheap.
        if !self.invocation_emitted.swap(true, Ordering::Relaxed) {
            let event = AgentEvent::Stream(StreamEvent::system_command_line(
                self.invocation_line.clone(),
            ));
            self.router.route(event);
        }

        if let Err(err) = self
            .write_user_message(build_stdin_message_with_uuid(
                prompt,
                attachments,
                user_message_uuid,
            ))
            .await
        {
            // The CLI never got the prompt: don't let the registration claim
            // some later turn.
            self.router.cancel(user_message_uuid);
            return Err(err);
        }
        let (mpsc_tx, mpsc_rx) = mpsc::channel::<AgentEvent>(128);
        tokio::spawn(async move {
            // The router closes `turn_rx` after the turn's `Result` (or
            // `ProcessExited`); stop at those too in case it lingers.
            while let Some(event) = turn_rx.recv().await {
                let is_turn_end = matches!(
                    &event,
                    AgentEvent::Stream(StreamEvent::Result { .. }) | AgentEvent::ProcessExited(_)
                );
                if mpsc_tx.send(event).await.is_err() || is_turn_end {
                    break;
                }
            }
        });

        Ok(TurnHandle {
            event_rx: mpsc_rx,
            pid: self.pid,
        })
    }

    /// Send a user message to the currently active turn without creating a
    /// new per-turn receiver. This is used for mid-turn steering, where the
    /// existing active `TurnHandle` must continue to own stream attribution.
    /// The CLI echoes `user_message_uuid`, in this turn or in one of its own
    /// when this one ended first.
    pub async fn steer_user_message(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
        user_message_uuid: &str,
    ) -> Result<(), String> {
        self.write_user_message(build_steering_stdin_message(
            prompt,
            attachments,
            user_message_uuid,
        ))
        .await
    }

    async fn write_user_message(&self, message: String) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;

        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(message.as_bytes())
            .await
            .map_err(|e| format!("Failed to write to persistent session: {e}"))?;
        stdin
            .write_all(b"\n")
            .await
            .map_err(|e| format!("Failed to write newline: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed to flush stdin: {e}"))?;
        Ok(())
    }

    /// Subscribe to the persistent process's raw stream-json events without
    /// sending a new turn. Used by session-level infrastructure that must
    /// observe SDK events emitted while no user turn receiver is active.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<AgentEvent> {
        self.router.event_tx.subscribe()
    }

    /// Retained subagent and idle control requests for this process,
    /// independent of broadcast stream lag.
    pub fn child_control_replay(&self) -> ChildControlReplay {
        self.router.child_approvals.replay("claude")
    }

    /// The user was asked about this child agent's control request, so its run
    /// needs approval until the request is answered.
    pub fn child_request_put_to_user(&self, request_id: &str) {
        self.router
            .child_approvals
            .put_to_user(request_id, "claude", &self.router.event_tx);
    }

    /// Mark an external-turn monitor (Claude Remote Control) active for the
    /// lifetime of the returned guard so `Phase::External` main-session
    /// control requests stay with that monitor rather than falling back to
    /// [`Self::child_control_replay`].
    pub fn attach_external_turn_monitor(&self) -> ExternalTurnMonitorGuard {
        self.router
            .external_turn_monitors
            .fetch_add(1, Ordering::AcqRel);
        ExternalTurnMonitorGuard {
            counter: Arc::clone(&self.router.external_turn_monitors),
        }
    }

    /// Take the receiver for turns the CLI starts on its own (see
    /// [`super::detached_turn`]). Only the first call gets it: a process has
    /// one consumer, which persists and emits those turns.
    pub fn take_detached_turns(&self) -> Option<mpsc::UnboundedReceiver<DetachedTurnSignal>> {
        let mut detached_tx = self
            .router
            .detached_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if detached_tx.is_some() {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *detached_tx = Some(tx);
        Some(rx)
    }

    /// How many turns this process has started on its own so far.
    pub fn detached_turns_started(&self) -> u64 {
        self.router
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ownership
            .detached_turns_started()
    }

    /// Build an in-memory `PersistentSession` for integration tests in sibling
    /// crates (`claudette-tauri`, `claudette-server`). Events sent on the
    /// returned sender flow through the real [`EventRouter`], and every line
    /// written to the session's stdin (`control_response`, user messages) can
    /// be read from the returned duplex stream.
    #[doc(hidden)]
    pub fn new_in_memory_for_test(
        pid: u32,
    ) -> (
        Self,
        tokio::io::DuplexStream,
        mpsc::UnboundedSender<AgentEvent>,
    ) {
        let (stdin_writer, stdin_reader) = tokio::io::duplex(64 * 1024);
        let stdin: PersistentStdin = Arc::new(tokio::sync::Mutex::new(Box::new(stdin_writer)));
        let (event_tx, _) = tokio::sync::broadcast::channel::<AgentEvent>(2048);
        let router = Arc::new(EventRouter::new(event_tx));
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<AgentEvent>();
        let router_task = Arc::clone(&router);
        let keep_alive_task = tokio::spawn(async move {
            while let Some(event) = in_rx.recv().await {
                router_task.route(event);
            }
        });
        let session = Self {
            pid,
            stdin,
            router,
            invocation_line: String::new(),
            invocation_emitted: AtomicBool::new(true),
            keep_alive_task,
        };
        (session, stdin_reader, in_tx)
    }

    /// Write a `control_response` line to the CLI's stdin, answering a
    /// prior `control_request: can_use_tool`. The inner `response` value is
    /// either a permission-allow (`{ behavior: "allow", updatedInput }`) or
    /// a permission-deny (`{ behavior: "deny", message }`); see
    /// `PermissionPromptToolResultSchema` in the upstream CLI.
    pub async fn send_control_response(
        &self,
        request_id: &str,
        response: serde_json::Value,
    ) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        let message = serde_json::json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response,
            },
        })
        .to_string();
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(message.as_bytes())
            .await
            .map_err(|e| format!("Failed to write control_response: {e}"))?;
        stdin
            .write_all(b"\n")
            .await
            .map_err(|e| format!("Failed to write control_response newline: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed to flush control_response: {e}"))?;
        drop(stdin);
        self.router
            .child_approvals
            .answered(request_id, "claude", &self.router.event_tx);
        Ok(())
    }

    /// Ask the persistent Claude CLI process to stop an agent-owned
    /// background task. The CLI accepts this as an SDK `control_request` on
    /// the same stream-json stdin used for user turns and permission responses.
    pub async fn send_task_stop(&self, task_id: &str) -> Result<(), String> {
        use tokio::io::AsyncWriteExt;
        let request_id = format!("claudette-stop-task-{}", uuid::Uuid::new_v4());
        let message = build_task_stop_message(&request_id, task_id);
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(message.as_bytes())
            .await
            .map_err(|e| format!("Failed to write stop_task control_request: {e}"))?;
        stdin
            .write_all(b"\n")
            .await
            .map_err(|e| format!("Failed to write stop_task control_request newline: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed to flush stop_task control_request: {e}"))?;
        Ok(())
    }

    /// Enable or disable Claude Code Remote Control for this persistent
    /// stream-json session. The Claude CLI owns the actual bridge; Claudette
    /// only sends the control request and waits for the matching response.
    pub async fn set_remote_control(
        &self,
        enabled: bool,
    ) -> Result<ControlResponsePayload, String> {
        use tokio::io::AsyncWriteExt;

        let request_id = format!("claudette-remote-control-{}", uuid::Uuid::new_v4());
        let mut broadcast_rx = self.router.event_tx.subscribe();
        let message = build_remote_control_message(&request_id, enabled);

        {
            let mut stdin = self.stdin.lock().await;
            stdin
                .write_all(message.as_bytes())
                .await
                .map_err(|e| format!("Failed to write remote_control control_request: {e}"))?;
            stdin.write_all(b"\n").await.map_err(|e| {
                format!("Failed to write remote_control control_request newline: {e}")
            })?;
            stdin
                .flush()
                .await
                .map_err(|e| format!("Failed to flush remote_control control_request: {e}"))?;
        }

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now())
            else {
                return Err("Timed out waiting for Claude Remote Control response".to_string());
            };
            let event = match tokio::time::timeout(remaining, broadcast_rx.recv()).await {
                Ok(Ok(event)) => event,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                    return Err("Claude process closed before Remote Control responded".to_string());
                }
                Err(_) => {
                    return Err("Timed out waiting for Claude Remote Control response".to_string());
                }
            };

            match event {
                AgentEvent::Stream(StreamEvent::ControlResponse { response })
                    if response.request_id == request_id =>
                {
                    if response.subtype == "success" {
                        return Ok(response);
                    }
                    return Err(control_response_error_message(&response));
                }
                AgentEvent::ProcessExited(_) => {
                    return Err("Claude process exited before Remote Control responded".to_string());
                }
                _ => {}
            }
        }
    }

    /// Get the process ID.
    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for PersistentSession {
    fn drop(&mut self) {
        self.keep_alive_task.abort();
    }
}

fn build_task_stop_message(request_id: &str, task_id: &str) -> String {
    serde_json::json!({
        "type": "control_request",
        "request_id": request_id,
        "request": {
            "subtype": "stop_task",
            "task_id": task_id,
        },
    })
    .to_string()
}

fn build_remote_control_message(request_id: &str, enabled: bool) -> String {
    serde_json::json!({
        "type": "control_request",
        "request_id": request_id,
        "request": {
            "subtype": "remote_control",
            "enabled": enabled,
        },
    })
    .to_string()
}

fn build_keep_alive_message() -> String {
    serde_json::json!({
        "type": "keep_alive",
    })
    .to_string()
}

fn control_response_error_message(response: &ControlResponsePayload) -> String {
    response
        .error
        .as_deref()
        .or(response.message.as_deref())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("Claude Remote Control failed: {}", response.subtype))
}

fn apply_persistent_session_idle_keepalive(cmd: &mut Command) {
    cmd.env(
        CLAUDE_CODE_EXIT_AFTER_STOP_DELAY,
        PERSISTENT_SESSION_IDLE_KEEPALIVE_MS,
    );
}

fn start_persistent_session_stdin_keep_alive(
    stdin: PersistentStdin,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(PERSISTENT_SESSION_STDIN_KEEP_ALIVE_INTERVAL).await;
            if write_keep_alive_to_stdin(&stdin).await.is_err() {
                break;
            }
        }
    })
}

async fn write_keep_alive_to_stdin(stdin: &PersistentStdin) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;

    let message = build_keep_alive_message();
    let mut stdin = stdin.lock().await;
    stdin.write_all(message.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    stdin.flush().await
}

/// Build CLI arguments for a persistent session (no prompt, with `--input-format stream-json`).
///
/// When `is_resume` is true, uses `--resume` to restore conversation history
/// from a prior session. Otherwise uses `--session-id` for a fresh session.
fn build_persistent_args(
    session_id: &str,
    is_resume: bool,
    allowed_tools: &[String],
    custom_instructions: Option<&str>,
    settings: &AgentSettings,
) -> Vec<String> {
    let mut args = vec![
        "--print".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--input-format".to_string(),
        "stream-json".to_string(),
        // Claude Remote Control's bridge runner uses this flag so inbound
        // remote prompts are echoed back on stdout with their UUID. Claudette's
        // monitor relies on that replay to persist remote-origin user turns
        // into the local chat instead of letting the browser side fork ahead.
        "--replay-user-messages".to_string(),
        "--verbose".to_string(),
        "--include-partial-messages".to_string(),
        // See build_claude_args for rationale.
        "--permission-prompt-tool".to_string(),
        "stdio".to_string(),
    ];

    let review_session = is_review_session(settings, allowed_tools);
    // A review session never runs in bypass mode, whatever its tool list.
    let bypass_permissions = !review_session && crate::permissions::is_bypass_tools(allowed_tools);

    if is_resume {
        args.push("--resume".to_string());
    } else {
        args.push("--session-id".to_string());
    }
    args.push(session_id.to_string());

    // The Claude CLI accepts --model during --resume startup and applies it
    // before loading the transcript. Keep passing the UI-selected model so
    // restored Claudette sessions do not silently fall back to Claude Code's
    // saved/default model, especially for custom backend model IDs.
    if let Some(ref model) = settings.model {
        args.push("--model".to_string());
        args.push(model.clone());
    }

    // Chrome is session-level — only applied on the first turn (matches
    // `build_claude_args` and the `AgentSettings::chrome_enabled` doc).
    if !is_resume && settings.chrome_enabled {
        args.push("--chrome".to_string());
    }

    if let Some(ref mcp_json) = settings.mcp_config {
        args.push("--mcp-config".to_string());
        args.push(mcp_json.clone());
    }
    if let Some(disallow) = native_scheduling_disallow(settings.mcp_config.as_deref()) {
        // `=` form: the flag is variadic, so a separate value token would
        // also swallow any positional that follows it (the prompt).
        args.push(format!("--disallowedTools={disallow}"));
    }

    // Always explicit — see `permission_mode` for why omitting it is unsafe.
    args.push("--permission-mode".to_string());
    args.push(permission_mode(settings.plan_mode, bypass_permissions).to_string());

    if let Some(settings_json) = build_settings_json(settings, allowed_tools) {
        args.push("--settings".to_string());
        args.push(settings_json);
    }

    // Effort level — "auto" and unknown values are skipped (let the CLI use
    // its default). Mirrors the filter in `build_claude_args` so persistent
    // sessions and one-shot turns behave identically.
    if let Some(ref effort) = settings.effort
        && matches!(effort.as_str(), "low" | "medium" | "high" | "xhigh" | "max")
    {
        args.push("--effort".to_string());
        args.push(effort.clone());
    }

    // Never pass the `*` sentinel as an allowlist (a review session with it
    // gets default mode and no pre-approved tools).
    if !crate::permissions::is_bypass_tools(allowed_tools) && !allowed_tools.is_empty() {
        args.push("--allowedTools".to_string());
        args.push(allowed_tools.join(","));
    }

    // System prompt is session-level — only set on fresh sessions, not resumes,
    // except the session's own rules.
    if let Some(instructions) = settings.instructions(custom_instructions, is_resume) {
        args.push("--append-system-prompt".to_string());
        args.push(instructions);
    }

    // Per-session additional directories (`/add-dir` / `@add-dir`). Skip any
    // directory already supplied via `extra_claude_flags`.
    for dir in &settings.additional_dirs {
        let already_in_extra = settings
            .extra_claude_flags
            .iter()
            .any(|(name, val)| name == "--add-dir" && val.as_deref() == Some(dir.as_str()));
        if !already_in_extra {
            args.push("--add-dir".to_string());
            args.push(dir.clone());
        }
    }

    // Append user-toggled extra flags (Settings → Claude flags).
    // Mirrors the loop in `build_claude_args` so persistent sessions and
    // one-shot turns deliver the same argv shape.
    // A review session takes no user extra flags (fail closed).
    for (name, value) in
        crate::permissions::extra_flags_for_session(review_session, &settings.extra_claude_flags)
    {
        args.push(name.clone());
        if let Some(v) = value {
            args.push(v.clone());
        }
    }

    // No prompt argument — prompts come via stdin as SDKUserMessage.

    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(line: &str) -> AgentEvent {
        AgentEvent::Stream(parse_stream_line(line).expect("valid stream line"))
    }

    #[test]
    fn subagent_resume_requires_a_fresh_successful_send_message_result() {
        use serde_json::json;
        let (tx, mut rx) = tokio::sync::broadcast::channel(32);
        let router = EventRouter::new(tx);
        let send = |value| router.route(AgentEvent::Stream(serde_json::from_value(value).unwrap()));
        let result = |id: &str, value: serde_json::Value| json!({"type":"tool_result","tool_use_id":id,"content":[{"type":"text","text":value.to_string()}]});
        let ok = json!({"success":true,"resumedAgentId":"worker"});
        send(json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","name":"SendMessage","id":"a"},
            {"type":"tool_use","name":"SendMessage","id":"b"},
            {"type":"tool_use","name":"SendMessage","id":"c"},
            {"type":"tool_use","name":"SendMessage","id":"d"},
            {"type":"tool_use","name":"SendMessage","id":"e"},
            {"type":"tool_use","name":"Bash","id":"other"}
        ]}}));
        send(json!({"type":"user","isReplay":true,"message":{"content":[result("e",ok.clone())]}}));
        send(json!({"type":"user","message":{"content":[
            result("other",ok.clone()),result("a",json!({"success":true,"queuedForAgent":true})),
            result("b",json!({"success":false,"resumedAgentId":"failed"})),result("c",ok.clone()),
            result("d",json!({"success":true,"resumedAgentId":"second"}))
        ]}}));
        send(json!({"type":"user","message":{"content":[result("c",ok)]}}));
        let mut ids = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let AgentEvent::SubagentRun(run) = event {
                assert_eq!(run.status.as_deref(), Some("resumed"));
                assert!(run.tool_use_id.is_none());
                ids.push(run.run_id);
            }
        }
        assert_eq!(ids, ["worker", "second"]);
    }

    /// A self-started turn reaches the detached consumer, and a prompt folded
    /// into it mid-turn hands the rest of the turn to the sender's receiver
    /// without the consumer also getting it.
    #[tokio::test]
    async fn router_delivers_self_started_turn_and_hands_off_on_send() {
        let (event_tx, _) = tokio::sync::broadcast::channel::<AgentEvent>(64);
        let router = EventRouter::new(event_tx);
        let (tx, mut detached) = mpsc::unbounded_channel();
        *router.detached_tx.lock().unwrap() = Some(tx);

        router.route(stream(r#"{"type":"system","subtype":"init"}"#));
        router.route(stream(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"batch in"}]}}"#,
        ));
        let mut hosted_rx = router.reserve("u1");
        router.route(stream(
            r#"{"type":"user","message":{"role":"user","content":"steer"},"uuid":"u1"}"#,
        ));
        router.route(stream(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"after send"}]}}"#,
        ));
        router.route(stream(r#"{"type":"result","subtype":"success"}"#));

        let mut got = Vec::new();
        while let Ok(signal) = detached.try_recv() {
            got.push(match signal {
                DetachedTurnSignal::Start => "start".to_string(),
                DetachedTurnSignal::Event(_) => "event".to_string(),
                DetachedTurnSignal::End(end) => format!("end:{end:?}"),
            });
        }
        assert_eq!(got, ["start", "event", "event", "end:HandedOff"]);

        // The sender sees the rest of the turn, from its echo through the
        // result.
        let mut hosted = Vec::new();
        while let Ok(event) = hosted_rx.try_recv() {
            hosted.push(event);
        }
        assert_eq!(hosted.len(), 3);
        assert!(matches!(
            hosted.last(),
            Some(AgentEvent::Stream(StreamEvent::Result { .. }))
        ));
    }

    /// Regression for #1440: Claude Code's `result.total_cost_usd` is a
    /// running total for the persistent process. `EventRouter` must convert
    /// each turn's result into its incremental delta across hosted, detached
    /// and broadcast consumers, and a fresh router (new process) starts at 0.
    #[tokio::test]
    async fn router_normalizes_cumulative_process_cost_into_per_turn_deltas() {
        let (event_tx, mut broadcast_rx) = tokio::sync::broadcast::channel::<AgentEvent>(64);
        let router = EventRouter::new(event_tx);
        let (tx, mut detached) = mpsc::unbounded_channel();
        *router.detached_tx.lock().unwrap() = Some(tx);

        // Real-world sequence from #1440: 2.45, 2.55, 3.43, 3.63, 3.85, 4.32
        // plus a zero-cost error turn in the middle that must not reset the
        // running total.
        let reported_sequence = [
            ("u1", 2.45, false),
            ("u2", 2.55, false),
            ("u3", 0.0, true), // zero-cost error result mid-process
            ("u4", 3.43, false),
            ("u5", 3.63, false),
            ("u6", 3.85, false),
            ("u7", 4.32, false),
        ];

        let mut hosted_deltas = Vec::new();
        for (uuid, reported, is_error) in reported_sequence {
            let mut rx = router.reserve(uuid);
            router.route(stream(&format!(
                r#"{{"type":"user","message":{{"role":"user","content":"hi"}},"uuid":"{uuid}"}}"#
            )));
            router.route(stream(&format!(
                r#"{{"type":"result","subtype":"success","is_error":{is_error},"total_cost_usd":{reported}}}"#
            )));
            let mut turn_cost = None;
            while let Ok(ev) = rx.try_recv() {
                if let AgentEvent::Stream(StreamEvent::Result { total_cost_usd, .. }) = ev {
                    turn_cost = total_cost_usd;
                }
            }
            hosted_deltas.push(turn_cost.expect("result carries normalized cost"));
        }

        let expected = [2.45, 0.10, 0.0, 0.88, 0.20, 0.22, 0.47];
        for (got, want) in hosted_deltas.iter().zip(expected) {
            assert!((got - want).abs() < 1e-9, "got {got}, want {want}");
        }
        let sum: f64 = hosted_deltas.iter().sum();
        assert!((sum - 4.32).abs() < 1e-9, "sum {sum} != 4.32");

        // Broadcast subscribers (e.g. Remote Control) saw the exact same deltas.
        let mut broadcast_deltas = Vec::new();
        while let Ok(ev) = broadcast_rx.try_recv() {
            if let AgentEvent::Stream(StreamEvent::Result { total_cost_usd, .. }) = ev {
                broadcast_deltas.push(total_cost_usd.unwrap());
            }
        }
        assert_eq!(broadcast_deltas.len(), expected.len());
        for (got, want) in broadcast_deltas.iter().zip(expected) {
            assert!(
                (got - want).abs() < 1e-9,
                "broadcast got {got}, want {want}"
            );
        }

        // A detached turn on the same process continues from 4.32.
        router.route(stream(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"bg"}]}}"#,
        ));
        router.route(stream(
            r#"{"type":"result","subtype":"success","total_cost_usd":4.82}"#,
        ));
        let mut detached_cost = None;
        while let Ok(sig) = detached.try_recv() {
            if let DetachedTurnSignal::Event(AgentEvent::Stream(StreamEvent::Result {
                total_cost_usd,
                ..
            })) = sig
            {
                detached_cost = total_cost_usd;
            }
        }
        assert!(
            (detached_cost.unwrap() - 0.50).abs() < 1e-9,
            "detached got {detached_cost:?}"
        );

        // A new process (fresh EventRouter) starts its running total over at 0.
        let (event_tx2, _) = tokio::sync::broadcast::channel::<AgentEvent>(16);
        let router2 = EventRouter::new(event_tx2);
        let mut rx2 = router2.reserve("p2-u1");
        router2.route(stream(
            r#"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"p2-u1"}"#,
        ));
        router2.route(stream(
            r#"{"type":"result","subtype":"success","total_cost_usd":1.25}"#,
        ));
        let mut p2_cost = None;
        while let Ok(ev) = rx2.try_recv() {
            if let AgentEvent::Stream(StreamEvent::Result { total_cost_usd, .. }) = ev {
                p2_cost = total_cost_usd;
            }
        }
        assert!((p2_cost.unwrap() - 1.25).abs() < 1e-9);
    }

    /// The doc tools reach Claude Code through `--mcp-config` (#1089): the
    /// one-shot and persistent launch paths hand over the same value.
    #[test]
    fn both_claude_launch_paths_pass_the_same_mcp_config() {
        use crate::agent_mcp::bridge::BridgeHandle;
        use crate::agent_mcp::launch::{ServerFeatures, merge_into_mcp_config, server_entry};
        let handle = BridgeHandle {
            socket_addr: "/tmp/s.sock".into(),
            token: "t".into(),
            hook_token: "h".into(),
        };
        let features = ServerFeatures {
            interaction: false,
            documents: true,
        };
        let config = merge_into_mcp_config(None, server_entry("/app", &handle, features)).unwrap();
        let settings = AgentSettings {
            mcp_config: Some(config.clone()),
            ..Default::default()
        };
        let value_after = |args: Vec<String>| {
            let at = args.iter().position(|a| a == "--mcp-config").unwrap();
            args[at + 1].clone()
        };
        let one_shot =
            crate::agent::build_claude_args("s", "hi", false, &[], None, &settings, false);
        let persistent = build_persistent_args("s", false, &[], None, &settings);
        assert_eq!(value_after(one_shot), config);
        assert_eq!(value_after(persistent), config);
    }

    #[test]
    fn persistent_args_hide_native_scheduling_only_with_claudette_server() {
        let with_server = AgentSettings {
            mcp_config: Some(
                r#"{"mcpServers":{"claudette":{"type":"stdio","command":"x"}}}"#.to_string(),
            ),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &with_server);
        assert!(
            args.contains(
                &"--disallowedTools=ScheduleWakeup,CronCreate,CronList,CronDelete".to_string()
            ),
            "native scheduling tools hidden: {args:?}"
        );

        let without = AgentSettings {
            mcp_config: Some(r#"{"mcpServers":{"s":{"type":"stdio","command":"x"}}}"#.to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &without);
        assert!(!args.iter().any(|a| a.starts_with("--disallowedTools")));
    }

    #[test]
    fn test_build_persistent_args_includes_input_format() {
        let settings = AgentSettings::default();
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        assert!(args.contains(&"--input-format".to_string()));
        assert!(args.contains(&"stream-json".to_string()));
        assert!(args.contains(&"--session-id".to_string()));
        assert!(!args.contains(&"--resume".to_string()));
    }

    #[test]
    fn test_build_persistent_args_replays_user_messages() {
        let settings = AgentSettings::default();
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        assert!(args.contains(&"--replay-user-messages".to_string()));
    }

    #[test]
    fn test_build_persistent_args_resume_mode() {
        let settings = AgentSettings::default();
        let args = build_persistent_args("old-session-id", true, &[], None, &settings);
        assert!(args.contains(&"--resume".to_string()));
        assert!(args.contains(&"old-session-id".to_string()));
        assert!(!args.contains(&"--session-id".to_string()));
    }

    #[test]
    fn test_build_persistent_args_includes_mcp_config() {
        let settings = AgentSettings {
            mcp_config: Some(r#"{"mcpServers":{"s":{"type":"stdio","command":"x"}}}"#.to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        let idx = args.iter().position(|a| a == "--mcp-config").unwrap();
        assert!(args[idx + 1].contains("mcpServers"));
    }

    #[test]
    fn test_build_persistent_args_includes_model() {
        let settings = AgentSettings {
            model: Some("opus".to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        let idx = args
            .iter()
            .position(|a| a == "--model")
            .expect("--model should be present");
        assert_eq!(args[idx + 1], "opus");
    }

    #[test]
    fn test_build_persistent_args_preserves_model_on_resume() {
        let settings = AgentSettings {
            model: Some("gpt-5.4".to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", true, &[], None, &settings);
        assert!(args.contains(&"--resume".to_string()));
        let idx = args
            .iter()
            .position(|a| a == "--model")
            .expect("--model should be present");
        assert_eq!(args[idx + 1], "gpt-5.4");
    }

    #[test]
    fn test_build_persistent_args_extra_claude_flags() {
        let settings = AgentSettings {
            extra_claude_flags: vec![
                ("--debug".to_string(), None),
                ("--add-dir".to_string(), Some("/tmp/foo".to_string())),
            ],
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);

        let debug_idx = args
            .iter()
            .position(|a| a == "--debug")
            .expect("--debug should be in args");
        let add_idx = args
            .iter()
            .position(|a| a == "--add-dir")
            .expect("--add-dir should be in args");
        // Value-taking flag has its value adjacent.
        assert_eq!(args[add_idx + 1], "/tmp/foo");
        // Boolean flag has nothing or another flag adjacent (NOT a value).
        let next = args.get(debug_idx + 1).map(String::as_str).unwrap_or("");
        assert!(
            next.is_empty() || next.starts_with("--"),
            "boolean --debug should not have a value adjacent, got: {next:?}",
        );
    }

    #[test]
    fn test_build_persistent_args_includes_additional_dirs() {
        let settings = AgentSettings {
            additional_dirs: vec!["/extra/a".to_string(), "/extra/b".to_string()],
            extra_claude_flags: vec![("--add-dir".to_string(), Some("/extra/a".to_string()))],
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", true, &[], None, &settings);
        let values: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "--add-dir")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(values, vec!["/extra/b", "/extra/a"]);
    }

    #[test]
    fn test_build_persistent_args_no_prompt_argument() {
        let settings = AgentSettings::default();
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        // The last arg should be either a flag or flag value, not a bare prompt.
        // Verify --print is present but no trailing prompt string.
        assert!(args.contains(&"--print".to_string()));
        assert!(args.contains(&"--output-format".to_string()));
        // Verify no bare text that could be mistaken for a prompt (not a flag).
        let non_flag_args: Vec<&String> = args
            .iter()
            .enumerate()
            .filter(|(i, a)| !a.starts_with("--") && *i > 0 && !args[i - 1].starts_with("--"))
            .map(|(_, a)| a)
            .collect();
        assert!(
            non_flag_args.is_empty(),
            "Found unexpected non-flag args: {non_flag_args:?}"
        );
    }

    #[test]
    fn persistent_session_idle_keepalive_uses_valid_node_timeout() {
        let delay: u64 = PERSISTENT_SESSION_IDLE_KEEPALIVE_MS.parse().unwrap();
        assert_eq!(
            CLAUDE_CODE_EXIT_AFTER_STOP_DELAY,
            "CLAUDE_CODE_EXIT_AFTER_STOP_DELAY"
        );
        assert_eq!(delay, i32::MAX as u64);
        assert_eq!(
            PERSISTENT_SESSION_STDIN_KEEP_ALIVE_INTERVAL,
            Duration::from_secs(1)
        );
    }

    #[test]
    fn persistent_session_idle_keepalive_is_applied_to_command_env() {
        let mut cmd = crate::process::command("claude");
        apply_persistent_session_idle_keepalive(&mut cmd);

        let actual = cmd
            .as_std()
            .get_envs()
            .find_map(|(key, value)| {
                (key == std::ffi::OsStr::new(CLAUDE_CODE_EXIT_AFTER_STOP_DELAY))
                    .then_some(value)
                    .flatten()
            })
            .and_then(std::ffi::OsStr::to_str);

        assert_eq!(actual, Some(PERSISTENT_SESSION_IDLE_KEEPALIVE_MS));
    }

    #[test]
    fn test_build_persistent_args_includes_custom_instructions() {
        let settings = AgentSettings::default();
        let args = build_persistent_args("sess-1", false, &[], Some("be concise"), &settings);
        let idx = args
            .iter()
            .position(|a| a == "--append-system-prompt")
            .unwrap();
        assert_eq!(args[idx + 1], "be concise");
    }

    #[test]
    fn test_build_persistent_args_includes_allowed_tools() {
        let settings = AgentSettings::default();
        let tools = vec!["Read".to_string(), "Bash".to_string()];
        let args = build_persistent_args("sess-1", false, &tools, None, &settings);
        let idx = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(args[idx + 1], "Read,Bash");
    }

    #[test]
    fn test_build_persistent_args_bypass_permissions() {
        let settings = AgentSettings::default();
        let tools = vec!["*".to_string()];
        let args = build_persistent_args("sess-1", false, &tools, None, &settings);
        assert!(args.contains(&"bypassPermissions".to_string()));
        // Should NOT have --allowedTools when bypassing.
        assert!(!args.iter().any(|a| a == "--allowedTools"));
    }

    #[test]
    fn test_build_persistent_args_restricted_levels_pin_default_permission_mode() {
        // Without an explicit mode the CLI would inherit the user's
        // `permissions.defaultMode` (e.g. "auto") and widen the session.
        let settings = AgentSettings::default();
        for level in ["readonly", "standard"] {
            let tools = crate::permissions::tools_for_level(level);
            let args = build_persistent_args("sess-1", false, &tools, None, &settings);
            let idx = args
                .iter()
                .position(|a| a == "--permission-mode")
                .unwrap_or_else(|| panic!("{level}: --permission-mode missing"));
            assert_eq!(args[idx + 1], "default", "{level}");
        }
    }

    #[test]
    fn test_build_persistent_args_gates_unapproved_tools_with_ask_rules() {
        let settings = AgentSettings::default();
        let tools = crate::permissions::tools_for_level("standard");
        let args = build_persistent_args("sess-1", false, &tools, None, &settings);
        let idx = args.iter().position(|a| a == "--settings").unwrap();
        let json: serde_json::Value = serde_json::from_str(&args[idx + 1]).unwrap();
        let ask = json["permissions"]["ask"].as_array().unwrap();
        assert!(ask.contains(&"Bash".into()));
        assert!(!ask.contains(&"Edit".into()));
    }

    #[test]
    fn test_build_persistent_args_empty_allowed_tools() {
        let settings = AgentSettings::default();
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        // Empty allowed tools should not produce any --allowedTools flags.
        assert!(!args.iter().any(|a| a == "--allowedTools"));
        // And should not produce bypassPermissions either.
        assert!(!args.contains(&"bypassPermissions".to_string()));
    }

    #[test]
    fn test_build_persistent_args_mcp_with_allowed_tools() {
        // Verify MCP config and allowed tools don't interfere with each other.
        let settings = AgentSettings {
            mcp_config: Some(r#"{"mcpServers":{"s":{"type":"stdio","command":"x"}}}"#.to_string()),
            ..Default::default()
        };
        let tools = vec!["Bash".to_string(), "Read".to_string()];
        let args = build_persistent_args("sess-1", false, &tools, None, &settings);

        // Both should be present.
        let mcp_idx = args.iter().position(|a| a == "--mcp-config").unwrap();
        assert!(args[mcp_idx + 1].contains("mcpServers"));

        let idx = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(args[idx + 1], "Bash,Read");
    }

    #[test]
    fn test_build_persistent_args_all_flags_combined() {
        // Kitchen-sink test: all settings at once.
        let settings = AgentSettings {
            model: Some("claude-opus-4-20250514".to_string()),
            fast_mode: true,
            thinking_enabled: true,
            plan_mode: true,
            effort: Some("high".to_string()),
            chrome_enabled: true,
            mcp_config: Some(r#"{"mcpServers":{}}"#.to_string()),
            disable_1m_context: false,
            hook_bridge: None,
            ..Default::default()
        };
        let args = build_persistent_args(
            "sess-1",
            false,
            &["Bash".to_string()],
            Some("Be concise"),
            &settings,
        );

        assert!(args.contains(&"--model".to_string()));
        assert!(args.contains(&"claude-opus-4-20250514".to_string()));
        assert!(args.contains(&"--chrome".to_string()));
        assert!(args.contains(&"--mcp-config".to_string()));
        assert!(args.contains(&"--effort".to_string()));
        assert!(args.contains(&"high".to_string()));
        assert!(args.contains(&"--append-system-prompt".to_string()));
        assert!(args.contains(&"Be concise".to_string()));
        // plan_mode takes precedence over allowedTools.
        assert!(args.contains(&"plan".to_string()));
        // --settings should contain fastMode and alwaysThinkingEnabled.
        let settings_idx = args.iter().position(|a| a == "--settings").unwrap();
        let settings_json: serde_json::Value =
            serde_json::from_str(&args[settings_idx + 1]).unwrap();
        assert_eq!(settings_json["fastMode"], true);
        assert_eq!(settings_json["alwaysThinkingEnabled"], true);
    }

    #[test]
    fn test_build_persistent_args_chrome_skipped_on_resume() {
        // Chrome is session-level (per `AgentSettings::chrome_enabled` docs)
        // and must not be re-applied on resume — same as `build_claude_args`.
        let settings = AgentSettings {
            chrome_enabled: true,
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", true, &[], None, &settings);
        assert!(!args.contains(&"--chrome".to_string()));
    }

    #[test]
    fn test_build_persistent_args_chrome_set_on_first_turn() {
        let settings = AgentSettings {
            chrome_enabled: true,
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        assert!(args.contains(&"--chrome".to_string()));
    }

    #[test]
    fn test_build_persistent_args_effort_auto_omitted() {
        // "auto" means let the CLI use its default — don't pass --effort.
        // Mirrors the behavior of `build_claude_args` so persistent sessions
        // and one-shot turns stay in sync.
        let settings = AgentSettings {
            effort: Some("auto".to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        assert!(!args.contains(&"--effort".to_string()));
    }

    #[test]
    fn test_build_persistent_args_effort_unknown_omitted() {
        // Unknown values are skipped — same as `build_claude_args`.
        let settings = AgentSettings {
            effort: Some("bogus".to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        assert!(!args.contains(&"--effort".to_string()));
    }

    #[test]
    fn test_build_persistent_args_effort_xhigh_passed() {
        let settings = AgentSettings {
            effort: Some("xhigh".to_string()),
            ..Default::default()
        };
        let args = build_persistent_args("sess-1", false, &[], None, &settings);
        let idx = args.iter().position(|a| a == "--effort").unwrap();
        assert_eq!(args[idx + 1], "xhigh");
    }

    #[test]
    fn test_build_persistent_args_empty_custom_instructions_ignored() {
        // Whitespace-only instructions should be treated as absent.
        let settings = AgentSettings::default();
        let args = build_persistent_args("sess-1", false, &[], Some("   "), &settings);
        assert!(!args.iter().any(|a| a == "--append-system-prompt"));
    }

    /// See the same test in `args.rs`: this is the argv chats really use.
    #[test]
    fn session_rules_are_passed_on_every_persistent_spawn() {
        let settings = AgentSettings {
            session_rules: Some("RULES".into()),
            ..Default::default()
        };
        for (is_resume, expected) in [(false, "CUSTOM\n\nRULES"), (true, "RULES")] {
            let args = build_persistent_args("s", is_resume, &[], Some("CUSTOM"), &settings);
            let at = args
                .iter()
                .position(|a| a == "--append-system-prompt")
                .unwrap();
            assert_eq!(args[at + 1], expected);
        }
    }

    #[test]
    fn build_persistent_args_includes_stdio_permission_prompt() {
        let args = build_persistent_args(
            "sid",
            false,
            &["Read".to_string()],
            None,
            &AgentSettings::default(),
        );
        let idx = args
            .iter()
            .position(|a| a == "--permission-prompt-tool")
            .expect("--permission-prompt-tool missing in persistent args");
        assert_eq!(args.get(idx + 1).map(String::as_str), Some("stdio"));
    }

    fn persistent_level_args(level: &str) -> String {
        let settings = AgentSettings {
            review_session: level == "review",
            ..AgentSettings::default()
        };
        build_persistent_args(
            "sid",
            false,
            &crate::permissions::tools_for_level(level),
            None,
            &settings,
        )
        .join(" ")
    }

    const PERSISTENT_PREFIX: &str = "--print --output-format stream-json --input-format \
        stream-json --replay-user-messages --verbose --include-partial-messages \
        --permission-prompt-tool stdio --session-id sid";

    /// `--settings` of a spawn that asks for every gated tool (readonly,
    /// review) and of `standard`, which pre-approves Write and Edit.
    const ASK_ALL: &str = r#"{"permissions":{"ask":["Bash","PowerShell","Write","Edit","MultiEdit","NotebookEdit"]}}"#;
    const ASK_STANDARD: &str =
        r#"{"permissions":{"ask":["Bash","PowerShell","MultiEdit","NotebookEdit"]}}"#;

    /// Pins the persistent argv of the three shipped levels: the pre-`review`
    /// argv plus the factory report tool (D33), an explicit permission mode
    /// for every level (#1049) and the ask rules of restricted levels (#1050).
    #[test]
    fn existing_levels_persistent_argv_is_unchanged() {
        assert_eq!(
            persistent_level_args("readonly"),
            format!(
                "{PERSISTENT_PREFIX} --permission-mode default --settings {ASK_ALL} \
                 --allowedTools Read,Glob,Grep,WebSearch,WebFetch,AskUserQuestion,ExitPlanMode,\
                 mcp__claudette__report_submit"
            )
        );
        assert_eq!(
            persistent_level_args("standard"),
            format!(
                "{PERSISTENT_PREFIX} --permission-mode default --settings {ASK_STANDARD} \
                 --allowedTools Read,Write,Edit,Glob,Grep,WebSearch,WebFetch,AskUserQuestion,\
                 ExitPlanMode,mcp__claudette__report_submit"
            )
        );
        assert_eq!(
            persistent_level_args("full"),
            format!("{PERSISTENT_PREFIX} --permission-mode bypassPermissions")
        );
    }

    /// End to end from the level name to the argv a `review` session spawns
    /// with: an explicit allowlist, the stdio prompt (so off-list tools reach
    /// Claudette's deny), and never bypass mode.
    #[test]
    fn review_level_spawns_with_allowlist_and_without_bypass() {
        let tools = crate::permissions::tools_for_level("review");
        let args = build_persistent_args("sid", false, &tools, None, &AgentSettings::default());
        let idx = args
            .iter()
            .position(|a| a == "--allowedTools")
            .expect("review must pass --allowedTools");
        assert_eq!(
            args[idx + 1],
            "Read,Glob,Grep,WebSearch,WebFetch,AskUserQuestion,ExitPlanMode,\
             Bash(gh pr view:*),Bash(gh pr diff:*),Bash(gh pr checks:*),\
             Bash(gh issue view:*),mcp__claudette__report_submit"
        );
        assert!(!args.iter().any(|a| a == "bypassPermissions"));
        assert!(args.iter().any(|a| a == "--permission-prompt-tool"));
        let mode = args
            .iter()
            .position(|a| a == "--permission-mode")
            .expect("review must pin --permission-mode");
        assert_eq!(args[mode + 1], "default");
    }

    /// Mirror of the one-shot test: the explicit `review_session` flag alone
    /// protects the persistent argv when the tool list is not the review list.
    #[test]
    fn review_session_flag_alone_keeps_persistent_protections() {
        for tools in [
            vec!["Read".to_string(), "mcp__claudette__extra".to_string()],
            vec!["*".to_string()],
        ] {
            let settings = AgentSettings {
                extra_claude_flags: vec![
                    (
                        "--debug".into(),
                        Some(crate::permissions::SKIP_PERMISSIONS_FLAG.into()),
                    ),
                    ("--add-dir".into(), Some("/x".into())),
                ],
                review_session: true,
                ..AgentSettings::default()
            };
            let argv = build_persistent_args("sid", false, &tools, None, &settings);
            let joined = argv.join(" ");
            assert!(joined.contains("--permission-mode default"), "{joined}");
            assert_eq!(joined.matches("--permission-mode").count(), 1, "{joined}");
            assert!(!joined.contains("bypassPermissions"), "{joined}");
            assert!(!argv.iter().any(|a| a == "*"), "{joined}");
            assert!(
                !argv.iter().any(|a| a == "--debug" || a == "--add-dir"),
                "{joined}"
            );
            // Every gated tool asks, even with the bypass sentinel.
            assert!(
                joined.contains(&format!("--settings {ASK_ALL}")),
                "{joined}"
            );
        }
    }

    /// A review session takes no user extra flags, including a blocked flag
    /// smuggled in as another flag's value; `full` keeps them all.
    #[test]
    fn review_persistent_argv_takes_no_extra_flags() {
        let flags: Vec<(String, Option<String>)> = vec![
            (
                "--debug".into(),
                Some(crate::permissions::SKIP_PERMISSIONS_FLAG.into()),
            ),
            ("--permission-mode".into(), Some("bypassPermissions".into())),
            ("--add-dir".into(), Some("/x".into())),
        ];
        let build = |level: &str| {
            let settings = AgentSettings {
                extra_claude_flags: flags.clone(),
                review_session: level == "review",
                ..AgentSettings::default()
            };
            build_persistent_args(
                "sid",
                false,
                &crate::permissions::tools_for_level(level),
                None,
                &settings,
            )
        };
        assert_eq!(
            build("review").join(" "),
            format!(
                "{PERSISTENT_PREFIX} --permission-mode default --settings {ASK_ALL} \
                 --allowedTools Read,Glob,Grep,WebSearch,WebFetch,AskUserQuestion,ExitPlanMode,\
                 Bash(gh pr view:*),Bash(gh pr diff:*),Bash(gh pr checks:*),\
                 Bash(gh issue view:*),mcp__claudette__report_submit"
            )
        );
        let full = build("full");
        for kept in [
            "--debug",
            crate::permissions::SKIP_PERMISSIONS_FLAG,
            "bypassPermissions",
            "--add-dir",
            "/x",
        ] {
            assert!(full.iter().any(|a| a == kept), "{kept} missing in {full:?}");
        }
    }

    #[test]
    fn build_task_stop_message_writes_out_of_band_control_shape() {
        let raw = build_task_stop_message("req_123", "task_123");
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["type"], "control_request");
        assert_eq!(parsed["request_id"], "req_123");
        assert_eq!(parsed["request"]["subtype"], "stop_task");
        assert_eq!(parsed["request"]["task_id"], "task_123");
    }

    #[test]
    fn build_remote_control_message_writes_expected_control_shape() {
        let raw = build_remote_control_message("req_remote", true);
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["type"], "control_request");
        assert_eq!(parsed["request_id"], "req_remote");
        assert_eq!(parsed["request"]["subtype"], "remote_control");
        assert_eq!(parsed["request"]["enabled"], true);
    }

    #[test]
    fn build_keep_alive_message_writes_supported_stdin_shape() {
        let raw = build_keep_alive_message();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["type"], "keep_alive");
        assert_eq!(parsed.as_object().unwrap().len(), 1);
    }

    fn bash_control_req(req_id: &str, tool_use_id: &str, agent_id: Option<&str>) -> AgentEvent {
        let mut req = serde_json::json!({
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "tool_use_id": tool_use_id,
            "input": {"command": "echo hi"},
        });
        if let Some(id) = agent_id {
            req["agent_id"] = serde_json::Value::String(id.to_string());
        }
        AgentEvent::Stream(
            parse_stream_line(
                &serde_json::json!({
                    "type": "control_request",
                    "request_id": req_id,
                    "request": req,
                })
                .to_string(),
            )
            .expect("valid control_request"),
        )
    }

    fn ask_control_req(req_id: &str, tool_use_id: &str, agent_id: Option<&str>) -> AgentEvent {
        let mut req = serde_json::json!({
            "subtype": "can_use_tool",
            "tool_name": "AskUserQuestion",
            "tool_use_id": tool_use_id,
            "input": {
                "questions": [{"question": "Continue?", "options": [{"label": "Yes"}]}]
            },
        });
        if let Some(id) = agent_id {
            req["agent_id"] = serde_json::Value::String(id.to_string());
        }
        AgentEvent::Stream(
            parse_stream_line(
                &serde_json::json!({
                    "type": "control_request",
                    "request_id": req_id,
                    "request": req,
                })
                .to_string(),
            )
            .expect("valid control_request"),
        )
    }

    fn drain_broadcast(rx: &mut tokio::sync::broadcast::Receiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    #[tokio::test]
    async fn idle_control_requests_route_to_child_replay_without_raw_broadcast() {
        let (event_tx, _) = tokio::sync::broadcast::channel::<AgentEvent>(64);
        let router = EventRouter::new(event_tx);
        let mut rx = router.event_tx.subscribe();
        let mut replay = router.child_approvals.replay("claude");

        // 1. Idle Bash with `agent_id`: queued in ChildApprovals, no `needs_approval` flash.
        router.route(bash_control_req("req-bash", "toolu_b1", Some("sub-1")));
        let broadcast = drain_broadcast(&mut rx);
        assert!(
            !broadcast
                .iter()
                .any(|e| matches!(e, AgentEvent::Stream(StreamEvent::ControlRequest { .. }))),
            "raw ControlRequest must not leak to turn/remote subscribers: {broadcast:?}"
        );
        assert!(
            !broadcast
                .iter()
                .any(|e| matches!(e, AgentEvent::SubagentRun(_))),
            "auto-answered Bash must not churn subagent_runs status: {broadcast:?}"
        );
        let replayed = replay.reconcile(false);
        assert_eq!(replayed.len(), 1);
        assert!(matches!(
            &replayed[0],
            AgentEvent::SubagentControl(StreamEvent::ControlRequest {
                request_id,
                request: ControlRequestInner::CanUseTool { tool_name, input, .. }
            }) if request_id == "req-bash" && tool_name == "Bash" && input["subagent_run_id"] == "sub-1"
        ));

        // Answering retires the control.
        router
            .child_approvals
            .answered("req-bash", "claude", &router.event_tx);
        let resolved = replay.reconcile(false);
        assert!(matches!(
            &resolved[..],
            [AgentEvent::SubagentControlResolved { .. }]
        ));

        // 2. Idle AskUserQuestion with `agent_id`: emits `needs_approval` + SubagentControl,
        //    and answering transitions back to `running`.
        let _ = drain_broadcast(&mut rx);
        router.route(ask_control_req("req-ask", "toolu_a1", Some("sub-2")));
        let broadcast = drain_broadcast(&mut rx);
        assert!(broadcast.iter().any(|e| matches!(
            e,
            AgentEvent::SubagentRun(run) if run.run_id == "sub-2" && run.status.as_deref() == Some("needs_approval")
        )));
        let replayed = replay.reconcile(false);
        assert_eq!(replayed.len(), 1);
        assert!(matches!(
            &replayed[0],
            AgentEvent::SubagentControl(StreamEvent::ControlRequest {
                request_id,
                request: ControlRequestInner::CanUseTool { tool_name, input, .. }
            }) if request_id == "req-ask" && tool_name == "AskUserQuestion" && input["subagent_run_id"] == "sub-2"
        ));
        router
            .child_approvals
            .answered("req-ask", "claude", &router.event_tx);
        let post_answer = drain_broadcast(&mut rx);
        assert!(post_answer.iter().any(|e| matches!(
            e,
            AgentEvent::SubagentRun(run) if run.run_id == "sub-2" && run.status.as_deref() == Some("running")
        )));

        // 3. Unattributed idle Bash (no `agent_id`, no prior subagent messages): still delivered once.
        router.route(bash_control_req("req-unattr", "toolu_u1", None));
        let replayed = replay.reconcile(false);
        assert!(replayed.iter().any(|e| matches!(
            e,
            AgentEvent::SubagentControl(StreamEvent::ControlRequest {
                request_id,
                request: ControlRequestInner::CanUseTool { input, .. }
            }) if request_id == "req-unattr" && input.get("subagent_run_id").is_none()
        )));
    }

    #[tokio::test]
    async fn hosted_and_detached_turns_deliver_each_request_to_exactly_one_owner() {
        let (event_tx, _) = tokio::sync::broadcast::channel::<AgentEvent>(64);
        let router = EventRouter::new(event_tx);
        let mut replay = router.child_approvals.replay("claude");
        let (detached_tx, mut detached_rx) = mpsc::unbounded_channel();
        *router.detached_tx.lock().unwrap() = Some(detached_tx);

        // Start a hosted turn and launch a subagent.
        let mut hosted_rx = router.reserve("u1");
        router.route(stream(r#"{"type":"system","subtype":"init"}"#));
        router.route(stream(
            r#"{"type":"user","message":{"role":"user","content":"go"},"uuid":"u1"}"#,
        ));
        router.route(stream(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_agent","name":"Agent"}]}}"#,
        ));
        router.route(stream(
            r#"{"type":"system","subtype":"task_started","task_id":"worker-1","tool_use_id":"toolu_agent","description":"Audit"}"#,
        ));
        router.route(stream(
            r#"{"type":"assistant","parent_tool_use_id":"toolu_agent","message":{"content":[{"type":"tool_use","id":"toolu_child_bash","name":"Bash"}]}}"#,
        ));

        // Main-session request during hosted turn -> ONLY hosted_rx.
        router.route(bash_control_req("req-main-hosted", "toolu_main_1", None));
        // Subagent request during hosted turn (correlated via parent_tool_use_id) -> ONLY ChildApprovals.
        router.route(bash_control_req("req-sub-hosted", "toolu_child_bash", None));
        router.route(stream(r#"{"type":"result","subtype":"success"}"#));

        let mut hosted_controls = Vec::new();
        while let Ok(ev) = hosted_rx.try_recv() {
            if let AgentEvent::Stream(StreamEvent::ControlRequest { request_id, .. }) = ev {
                hosted_controls.push(request_id);
            }
        }
        assert_eq!(hosted_controls, vec!["req-main-hosted"]);

        let child_controls: Vec<String> = replay
            .reconcile(false)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::SubagentControl(StreamEvent::ControlRequest { request_id, .. }) => {
                    Some(request_id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(child_controls, vec!["req-sub-hosted"]);
        router
            .child_approvals
            .answered("req-sub-hosted", "claude", &router.event_tx);
        let _ = replay.reconcile(false);

        // Request right after hosted turn ended (now Idle) -> ONLY ChildApprovals.
        router.route(bash_control_req("req-after-end", "toolu_after", None));
        let after_end: Vec<String> = replay
            .reconcile(false)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::SubagentControl(StreamEvent::ControlRequest { request_id, .. }) => {
                    Some(request_id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(after_end, vec!["req-after-end"]);
        router
            .child_approvals
            .answered("req-after-end", "claude", &router.event_tx);
        let _ = replay.reconcile(false);

        // Detached turn: main-session request -> ONLY detached_rx; subagent -> ONLY ChildApprovals.
        router.route(stream(r#"{"type":"system","subtype":"init"}"#));
        // Request arriving right as detached turn starts (`Phase::Pending`) -> ONLY ChildApprovals.
        router.route(bash_control_req("req-on-start", "toolu_on_start", None));
        router.route(stream(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"detached"}]}}"#,
        ));
        router.route(bash_control_req("req-main-detached", "toolu_main_2", None));
        router.route(ask_control_req(
            "req-sub-detached",
            "toolu_sub_ask",
            Some("worker-1"),
        ));
        router.route(stream(r#"{"type":"result","subtype":"success"}"#));

        let mut detached_controls = Vec::new();
        while let Ok(sig) = detached_rx.try_recv() {
            if let DetachedTurnSignal::Event(AgentEvent::Stream(StreamEvent::ControlRequest {
                request_id,
                ..
            })) = sig
            {
                detached_controls.push(request_id);
            }
        }
        assert_eq!(detached_controls, vec!["req-main-detached"]);

        let mut child_controls: Vec<String> = replay
            .reconcile(false)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::SubagentControl(StreamEvent::ControlRequest { request_id, .. }) => {
                    Some(request_id)
                }
                _ => None,
            })
            .collect();
        child_controls.sort();
        assert_eq!(child_controls, vec!["req-on-start", "req-sub-detached"]);
    }

    #[tokio::test]
    async fn external_turn_respects_monitor_attachment_and_detached_without_consumer_falls_back() {
        let (event_tx, _) = tokio::sync::broadcast::channel::<AgentEvent>(64);
        let router = EventRouter::new(event_tx);
        let mut rx = router.event_tx.subscribe();
        let mut replay = router.child_approvals.replay("claude");

        // External turn WITH monitor attached: main request stays raw for monitor;
        // subagent request goes ONLY to ChildApprovals.
        let guard = ExternalTurnMonitorGuard {
            counter: Arc::clone(&router.external_turn_monitors),
        };
        router.external_turn_monitors.fetch_add(1, Ordering::AcqRel);
        router.route(stream(r#"{"type":"system","subtype":"init"}"#));
        router.route(stream(
            r#"{"type":"user","message":{"role":"user","content":"remote"},"uuid":"rc-1"}"#,
        ));
        let _ = drain_broadcast(&mut rx);

        router.route(bash_control_req("req-rc-main", "toolu_rc1", None));
        router.route(bash_control_req("req-rc-sub", "toolu_rc2", Some("sub-rc")));
        let broadcast = drain_broadcast(&mut rx);
        let raw_ids: Vec<String> = broadcast
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Stream(StreamEvent::ControlRequest { request_id, .. }) => {
                    Some(request_id.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(raw_ids, vec!["req-rc-main"]);
        let child_ids: Vec<String> = replay
            .reconcile(false)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::SubagentControl(StreamEvent::ControlRequest { request_id, .. }) => {
                    Some(request_id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(child_ids, vec!["req-rc-sub"]);
        drop(guard);
        router.route(stream(r#"{"type":"result","subtype":"success"}"#));

        // External turn WITHOUT monitor attached: falls back to ChildApprovals instead of dropping.
        router.route(stream(r#"{"type":"system","subtype":"init"}"#));
        router.route(stream(
            r#"{"type":"user","message":{"role":"user","content":"remote2"},"uuid":"rc-2"}"#,
        ));
        router.route(bash_control_req("req-rc-unmonitored", "toolu_rc3", None));
        router.route(stream(r#"{"type":"result","subtype":"success"}"#));

        // Detached turn WITHOUT a detached consumer (e.g. standalone WSS server):
        // falls back to ChildApprovals instead of dropping.
        router.route(stream(r#"{"type":"system","subtype":"init"}"#));
        router.route(stream(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"auto"}]}}"#,
        ));
        router.route(bash_control_req("req-detached-no-rx", "toolu_d1", None));
        router.route(stream(r#"{"type":"result","subtype":"success"}"#));

        let mut fallback_ids: Vec<String> = replay
            .reconcile(false)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::SubagentControl(StreamEvent::ControlRequest { request_id, .. }) => {
                    Some(request_id)
                }
                _ => None,
            })
            .collect();
        fallback_ids.sort();
        assert_eq!(
            fallback_ids,
            vec!["req-detached-no-rx", "req-rc-unmonitored"]
        );
    }
}
