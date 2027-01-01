mod session_startup;
use session_startup::SessionStartup;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use claudette::agent::AgentSession;
use tokio::sync::{RwLock, Semaphore, oneshot};

use claudette::claude_help::ClaudeFlagDef;
use claudette::env_provider::{EnvCache, EnvWatcher};
use claudette::file_watcher::FileWatcher;
use claudette::plugin_runtime::PluginRegistry;
use claudette::scm::auto_archive::ObservedPr;
use claudette::scm::repo_list::RepoScmListsCache;
use claudette::scm::types::{CiCheck, CiOverallStatus, PullRequest};
use serde::{Deserialize, Serialize};

use crate::agents::Agents;
use crate::boot_probation::BootProbationState;
use crate::commands::agent_backends::BackendGateway;
use crate::commands::apps::DetectedApp;
use crate::remote::DiscoveredServer;
use crate::usage::UsageCacheEntry;
#[cfg(feature = "voice")]
use crate::voice::VoiceProviderRegistry;
use claudette::agent::codex_app_server::CodexRateLimitSnapshot;

/// Set during `RunEvent::Exit` before we tear down PTY shells and agent
/// subprocesses. PTY reader threads use this to avoid reporting shutdown
/// cleanup as a natural shell exit to the frontend.
pub static APP_SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Re-export for use in tray module without direct tauri::tray import.
pub type TrayIcon = tauri::tray::TrayIcon;

pub(crate) struct AsyncGateEntry {
    pub lock: Arc<tokio::sync::Mutex<()>>,
    pub last_used: Instant,
}

impl AsyncGateEntry {
    pub fn new(now: Instant) -> Self {
        Self {
            lock: Arc::new(tokio::sync::Mutex::new(())),
            last_used: now,
        }
    }

    pub fn touch(&mut self, now: Instant) -> Arc<tokio::sync::Mutex<()>> {
        self.last_used = now;
        Arc::clone(&self.lock)
    }
}

/// What kind of attention the agent needs from the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionKind {
    /// Agent asked a question (AskUserQuestion).
    Ask,
    /// Agent wants plan approval (ExitPlanMode).
    Plan,
}

/// A `control_request: can_use_tool` the CLI is waiting on the host to
/// resolve via `control_response`. Keyed in `AgentSessionState::pending_permissions`
/// by tool_use_id so UI callbacks (AgentQuestionCard, PlanApprovalCard) can
/// resolve them using the tool_use_id they already track.
#[derive(Debug, Clone)]
pub struct PendingPermission {
    pub child_owned: bool,
    pub request_id: String,
    pub tool_name: String,
    /// Original tool input sent by the model — used verbatim as the base for
    /// `updatedInput` when approving (we layer user-collected answers on top).
    pub original_input: serde_json::Value,
}

/// A blocking interactive request that originated from a Claudette MCP tool
/// (`ask_user` / `request_review`) rather than from a Claude-CLI control
/// request. The agent's MCP tool call is suspended inside the bridge handler,
/// which holds the paired [`oneshot::Receiver`]; the user's answer is delivered
/// here by `submit_agent_answer` / `submit_plan_approval`, which routes to this
/// sender instead of writing a `control_response` to the CLI's stdin.
///
/// Lives in [`AppState::mcp_pending_replies`] (keyed by `tool_use_id`) rather
/// than on `AgentSessionState` so adding it doesn't churn the dozen-plus
/// `AgentSessionState` construction sites. `chat_session_id` is retained so a
/// session teardown can drop the matching senders, which unblocks the awaiting
/// bridge handler with a `RecvError` (surfaced to the agent as a cancelled
/// interaction).
pub struct McpPendingReply {
    pub chat_session_id: String,
    pub reply: oneshot::Sender<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeRemoteControlLifecycle {
    Disabled,
    Enabling,
    Ready,
    Connected,
    Reconnecting,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeRemoteControlStatus {
    pub state: ClaudeRemoteControlLifecycle,
    pub session_url: Option<String>,
    pub connect_url: Option<String>,
    pub environment_id: Option<String>,
    pub detail: Option<String>,
    pub last_error: Option<String>,
}

impl ClaudeRemoteControlStatus {
    pub fn disabled() -> Self {
        Self {
            state: ClaudeRemoteControlLifecycle::Disabled,
            session_url: None,
            connect_url: None,
            environment_id: None,
            detail: None,
            last_error: None,
        }
    }
}

/// Says that somebody is killing a session's processes, and that it must not
/// count as idle: the agent is gone at once, but its commands may take a while.
///
/// Only the [`TeardownGuard`] of whoever kills ends it. What else happens to
/// the session, such as the clean-up after its agent exited, cannot.
#[derive(Default)]
pub struct Teardown(std::sync::Arc<()>);

/// Keep it until the processes are gone.
#[must_use = "the session counts as idle once this is dropped"]
pub struct TeardownGuard {
    running: Option<std::sync::Arc<()>>,
    workspace_id: String,
}

impl Drop for TeardownGuard {
    fn drop(&mut self) {
        self.running = None;
        // Not every holder has the map of agents locked, which tells it else.
        crate::commands::workflow::turn::may_be_free(&self.workspace_id);
    }
}

impl Teardown {
    /// `workspace_id` is the session's.
    pub fn begin(&self, workspace_id: &str) -> TeardownGuard {
        TeardownGuard {
            running: Some(self.0.clone()),
            workspace_id: workspace_id.to_string(),
        }
    }

    pub fn is_running(&self) -> bool {
        std::sync::Arc::strong_count(&self.0) > 1
    }
}

/// Where a user message the persistent CLI echoes came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EchoedMessage {
    /// A prompt this app wrote.
    Prompt,
    /// A steer this app wrote, saved in the chat as `message_id`.
    Steer { message_id: String },
    /// Not this app: typed on claude.ai.
    Elsewhere,
}

/// Per-session agent state managed on the Rust side. One of these per
/// active chat session (i.e. per tab). The parent workspace is tracked so
/// tray/notification code can aggregate across sessions in the same worktree.
pub struct AgentSessionState {
    /// The workspace this session belongs to. Used for reverse lookups:
    /// worktree path for spawning, tray grouping, notification routing.
    pub workspace_id: String,
    /// Claude CLI `--resume` UUID. Empty until the first turn completes.
    /// This is the CLI session ID; the `chat_sessions.id` that keys
    /// `AppState.agents` is referred to as `chat_session_id` throughout
    /// the codebase to keep the two distinct.
    pub session_id: String,
    pub turn_count: u32,
    /// PID of the currently running agent process, if any.
    pub active_pid: Option<u32>,
    /// Cached custom instructions resolved on first turn.
    pub custom_instructions: Option<String>,
    /// True when the agent is waiting for user input (question, plan approval, permissions).
    pub needs_attention: bool,
    /// What kind of input the agent needs, if any.
    pub attention_kind: Option<AttentionKind>,
    /// Set when the deferred attention notification has been fired for the
    /// current attention cycle. Cleared whenever `needs_attention` is cleared
    /// (i.e. when the user responds). Prevents repeated banner/sound when
    /// multiple `can_use_tool` prompts queue inside a single cycle.
    pub attention_notification_sent: bool,
    /// Long-lived agent process handle reused across turns when the selected
    /// harness supports persistent sessions.
    ///
    /// Claude Code sessions also use this to keep CLI-side MCP servers alive
    /// across turns; other harnesses may persist different protocol state.
    pub persistent_session: Option<Arc<AgentSession>>,
    /// Ephemeral Claude Code Remote Control status for the current persistent
    /// process. This is intentionally not persisted across app restarts.
    pub claude_remote_control: ClaudeRemoteControlStatus,
    /// PID whose stdout stream is currently monitored for remote-origin turns.
    pub claude_remote_control_monitor_pid: Option<u32>,
    /// User-message UUIDs Claudette wrote to the persistent CLI over stdin.
    /// When `--replay-user-messages` is active, the Remote Control monitor
    /// receives those prompts back from stdout and must not classify them as
    /// remote-origin turns.
    /// The value is the saved message of a steer, which has no turn of its
    /// own to know it by; `None` for a prompt.
    /// Oldest first.
    pub local_user_message_uuids: VecDeque<(String, Option<String>)>,
    /// Set when MCP server config changes while a turn is in flight.
    /// The next call to `send_chat_message` tears down the persistent session
    /// and starts a fresh one with updated `--mcp-config`, then clears
    /// the flag. This avoids killing an agent mid-turn.
    pub mcp_config_dirty: bool,
    /// `--permission-mode plan` flag baked into the current `persistent_session`.
    /// Checked each turn against the requested `plan_mode`; a mismatch forces
    /// a teardown + respawn so the CLI actually exits plan mode after approval.
    pub session_plan_mode: bool,
    /// `--allowedTools` list the current `persistent_session` was spawned with.
    /// A mismatch on the next turn (e.g. permission level changed, or plan
    /// approval elevates access) forces a teardown + respawn.
    pub session_allowed_tools: Vec<String>,
    /// Fast-mode value baked into the current `persistent_session`. Claude
    /// Code receives this via spawn settings; Codex app-server receives it as
    /// serviceTier, so either harness needs a respawn when the toolbar flips.
    pub session_fast_mode: bool,
    /// `CLAUDE_CODE_DISABLE_1M_CONTEXT` value baked into the current
    /// `persistent_session` at spawn. A mismatch on the next turn (user
    /// switched from 200k to 1M model variant, or vice versa) forces a
    /// teardown + respawn so the env var matches the new selection.
    pub session_disable_1m_context: bool,
    /// Hash of alternate-backend environment baked into the current
    /// persistent session. A mismatch means the Claude Code process must
    /// restart so provider/base-url/auth changes take effect.
    pub session_backend_hash: String,
    /// Per-session additional directories (`/add-dir` / `@add-dir`) baked
    /// into the current persistent session at spawn. Any change forces a
    /// teardown + respawn so `--add-dir` / `writableRoots` / context instructions
    /// take effect on the next turn.
    pub session_additional_dirs: Vec<String>,
    /// Outstanding `can_use_tool` control requests awaiting a `control_response`,
    /// keyed by tool_use_id. See [`PendingPermission`].
    pub pending_permissions: HashMap<String, PendingPermission>,
    /// Agent-owned background Bash tasks that are still believed to be running.
    /// Keys begin as tool_use_id while the task is starting, then switch to the
    /// CLI task_id once the tool result binds it.
    pub running_background_tasks: std::collections::HashSet<String>,
    /// True while Claudette has an internal wake turn queued/running to let
    /// Claude Code drain task-notification messages for background jobs.
    pub background_wake_active: bool,
    /// Whether the session's processes are being killed. See [`Teardown`].
    pub teardown: Teardown,
    /// Trusted output files reported by Claude Code's Bash tool result when a
    /// background task is bound. Task notifications can echo an output-file
    /// path, but the wake-up prompt only reads paths that were first observed
    /// from the tool result to avoid trusting model-visible notification text.
    pub background_task_output_paths: HashMap<String, String>,
    /// Set when the agent emits `ExitPlanMode` during the current persistent
    /// session. The plan phase is over even if the frontend fails to flip
    /// `plan_mode=false` on the next turn, so we force a teardown regardless
    /// of the requested flag. Reset after teardown.
    pub session_exited_plan: bool,
    /// Snapshot of the env-provider resolved env `vars` map baked into
    /// the current persistent session at spawn. Each new turn re-resolves
    /// and compares; any divergence (user edited `.envrc`, ran
    /// `direnv allow`, toggled a provider, changed a plugin setting)
    /// forces a teardown so the fresh env reaches the agent subprocess.
    /// Stored as a plain map because `EnvMap` already is one; keeping a
    /// snapshot lets the comparison be a single equality check.
    pub session_resolved_env: claudette::env_provider::types::EnvMap,
    /// Fingerprint of successful env-provider source evaluations baked
    /// into the current persistent session. Complements
    /// `session_resolved_env`: a provider can re-run and export the same
    /// vars while still changing shell-side setup the agent process only
    /// sees after a restart.
    pub session_resolved_env_signature: String,
    /// Lifecycle handle for the in-process MCP server bridge that powers
    /// `mcp__claudette__send_to_user`. Created alongside `persistent_session`
    /// at spawn time; dropped when `persistent_session = None` so the listener
    /// task is cancelled and the socket file unlinked. `None` between spawns.
    pub mcp_bridge: Option<Arc<claudette::agent_mcp::bridge::McpBridgeSession>>,
    /// `id` of the user message that triggered the most recent turn, used as
    /// the FK anchor for any agent-authored attachments produced during that
    /// turn. Updated each time a new user message is inserted; cleared on
    /// session teardown. See `agent_mcp_sink::ChatBridgeSink`.
    pub last_user_msg_id: Option<String>,
    /// Set after we've posted a trust-error system message into the
    /// chat for the current resolved env. Cleared when an existing
    /// persistent session is torn down because the resolved env drifted
    /// (e.g. after `direnv allow` / `mise trust`, config edits, or
    /// provider toggles), so a fresh failure re-emits once after that
    /// restart. Stays sticky until then so we don't spam every turn
    /// while the user is fixing the underlying issue.
    pub posted_env_trust_warning: bool,
    /// Cross-harness migration prelude queued for the next user turn.
    ///
    /// Set by `prepare_cross_harness_migration` when the user switches
    /// a chat session to a model whose harness can't read the prior
    /// harness's transcript (Claude CLI -> Codex, Codex -> Pi, etc.).
    /// The next `send_chat_message` prepends this string to the user's
    /// content *before* the spawn, then clears it. The persisted user
    /// message in `chat_messages` stays as the bare user input — the
    /// prelude is invisible to the UI but visible to the model as
    /// part of turn 1.
    ///
    /// Lives in memory only: if the app exits between migration and
    /// the user's next turn, the migration is forgotten and the new
    /// harness starts with no context. That's an acceptable trade —
    /// migrations are typically followed by a send within seconds,
    /// and adding a DB column would force a schema migration for a
    /// transient state.
    pub pending_history_prelude: Option<String>,
}

impl AgentSessionState {
    /// Reset every attention-related field to its quiescent default.
    ///
    /// All four "the user no longer needs to engage" paths (per-session
    /// `clear_attention`, workspace-wide tray clear, AskUserQuestion answer,
    /// plan approval) must clear the same trio: `needs_attention` for tray
    /// state, `attention_kind` for tab/sidebar icons, and
    /// `attention_notification_sent` so the next attention cycle in the
    /// session isn't deduped against a stale "already notified" flag.
    /// Routing every clear path through this helper prevents the kind of
    /// "first prompt notifies, second prompt silently doesn't" bug that
    /// follows from any path forgetting one of the three.
    pub fn reset_attention(&mut self) {
        self.needs_attention = false;
        self.attention_kind = None;
        self.attention_notification_sent = false;
    }

    /// Forget the background tasks of an agent process that is gone.
    ///
    /// Their terminal notifications can never arrive once the process that
    /// owned them dies, so every path that drops or kills the process calls
    /// this. A task left behind keeps the session `IdleWithBackground`, keeps
    /// the wake loop waiting, and keeps holding the shared Claudette terminal
    /// tab (`commands::terminal::live_agent_shell_task_id`).
    pub fn forget_background_tasks(&mut self) {
        self.running_background_tasks.clear();
        self.background_task_output_paths.clear();
        self.background_wake_active = false;
    }

    /// Answering one worker can leave another worker or the parent waiting.
    pub fn refresh_pending_attention(&mut self) {
        let pending = &self.pending_permissions;
        if pending.is_empty() {
            self.reset_attention();
        } else {
            self.needs_attention = true;
            self.attention_kind =
                Some(if pending.values().any(|p| p.tool_name == "ExitPlanMode") {
                    AttentionKind::Plan
                } else {
                    AttentionKind::Ask
                });
        }
    }

    pub fn remember_local_user_message_uuid(&mut self, uuid: String) {
        self.remember_echo(uuid, None);
    }

    /// A steer about to be written, saved in the chat as `message_id`.
    pub fn remember_steer_uuid(&mut self, uuid: String, message_id: String) {
        self.remember_echo(uuid, Some(message_id));
    }

    fn remember_echo(&mut self, uuid: String, steer: Option<String>) {
        // At most 1024 entries. Only the oldest makes room: a steer that is
        // still to come back must stay known, or it is taken for a prompt
        // the owner typed on claude.ai.
        if self.local_user_message_uuids.len() >= 1024 {
            self.local_user_message_uuids.pop_front();
        }
        self.local_user_message_uuids.push_back((uuid, steer));
    }

    /// Where the user message the CLI echoes as `uuid` came from. Asked once
    /// for each echo.
    pub fn take_echo(&mut self, uuid: &str) -> EchoedMessage {
        let echoes = &mut self.local_user_message_uuids;
        let known = echoes.iter().position(|(id, _)| id == uuid);
        match known.and_then(|i| echoes.remove(i)).map(|(_, steer)| steer) {
            Some(None) => EchoedMessage::Prompt,
            Some(Some(message_id)) => EchoedMessage::Steer { message_id },
            None => EchoedMessage::Elsewhere,
        }
    }
}

/// Handle to an active PTY process.
/// The inner fields are `Send` but not `Sync`, so we wrap them in `Mutex`
/// to satisfy Tauri's `State<AppState>: Send + Sync` requirement.
pub struct PtyHandle {
    pub workspace_id: String,
    /// Writer for sending input to the PTY.
    pub writer: Mutex<Box<dyn std::io::Write + Send>>,
    /// Master side — kept alive for resize operations.
    pub master: Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    pub child: Mutex<Box<dyn portable_pty::Child + Send>>,

    /// Wakes the foreground-process-group polling task in `pty_tracker` so it
    /// drops its duplicated master FD and exits before this handle is freed.
    /// `None` on platforms where the tracker is not spawned (Windows).
    pub tracker_cancel: Option<Arc<tokio::sync::Notify>>,
}

pub struct AgentTaskTailHandle {
    pub cancel: Arc<tokio::sync::Notify>,
}

/// The in-process share server ("Share this machine").
pub struct LocalServerState {
    /// The connection string shown in the Share modal comes from
    /// `handle.connection_string()`: pairing tokens are single use, so it
    /// changes after every pairing.
    #[cfg(feature = "server")]
    pub handle: claudette_server::ServerHandle,
    #[cfg(feature = "server")]
    pub host: std::sync::Arc<crate::remote_host::TauriRpcHost>,
    /// Forwards pairing changes to the webview
    /// (`commands::share::PAIRING_CHANGED_EVENT`). Aborted on drop.
    #[cfg(feature = "server")]
    pub pairing_events: tauri::async_runtime::JoinHandle<()>,
}

impl Drop for LocalServerState {
    fn drop(&mut self) {
        #[cfg(feature = "server")]
        {
            self.pairing_events.abort();
            self.handle.stop();
            self.host.detach();
        }
    }
}

/// Result of running `claude --help` at startup, parsed into `ClaudeFlagDef`s.
/// Lives in `AppState` so the Settings UI can render the available flag list
/// without re-spawning the CLI on every render.
#[derive(Debug, Clone)]
pub enum ClaudeFlagDiscovery {
    /// Discovery task is in flight (set at app boot before the spawned task
    /// finishes). Settings UI shows a "loading" state.
    Loading,
    /// Parsed flag definitions, filtered against `RESERVED_FLAGS`.
    Ok(Vec<ClaudeFlagDef>),
    /// Spawn / parse / timeout failure. Settings UI shows a Retry banner.
    Err(String),
}

/// Per-workspace CI status for detecting failure transitions.
pub struct CiTransitionState {
    pub overall_status: Option<CiOverallStatus>,
    pub last_auto_fix_triggered: Option<Instant>,
}

/// Cached SCM data for a specific (repo_id, branch) pair.
pub struct ScmCacheEntry {
    pub pull_request: Option<PullRequest>,
    pub ci_checks: Vec<CiCheck>,
    pub last_fetched: Instant,
    pub error: Option<String>,
    /// HEAD SHA observed when this cache row was fetched. Used to let
    /// no-PR negative cache entries live longer without masking a newly
    /// pushed branch tip.
    pub head_sha: Option<String>,
}

/// In-memory cache for SCM data, keyed by (repo_id, branch_name).
pub struct ScmCache {
    pub entries: RwLock<HashMap<(String, String), ScmCacheEntry>>,
}

impl ScmCache {
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
        }
    }
}

/// Cached `git merge-base <base_branch> HEAD` lookup for a single workspace.
///
/// Note `base_branch` is intentionally NOT part of the entry. If the user
/// changes the repo's base branch in Settings, a stale entry can serve the
/// previous-branch SHA for up to one TTL window, after which the natural
/// expiration recomputes against the new branch. We accept that 10s
/// transient over the alternative — a synchronous DB read on every cache
/// hit just to detect a near-zero-frequency config change.
pub struct MergeBaseCacheEntry {
    pub sha: String,
    pub worktree_path: String,
    pub fetched_at: Instant,
}

/// Short-TTL cache for `git merge-base` lookups, keyed by `workspace_id`.
///
/// Exists because `merge-base` is by far the slowest piece of
/// `load_diff_files`: on a huge repo whose `origin/<base>` has drifted
/// far from `HEAD` (e.g. a `nixpkgs` fork whose master is 60k+ commits
/// behind upstream after a fast-forward of `upstream/master`), each call
/// can take 4–6 seconds. The right-sidebar Changes tab and the file
/// viewer's git gutter both call it on a polling cadence whether anything
/// moved or not, so without a cache every tick spawns a `git` process even
/// though the answer is the same.
///
/// The frontend dedup guards against pile-up within a single panel; this
/// cache cuts the baseline cost so even the unguarded one-shot callers
/// (workspace selection, post-stop refresh, file viewer gutter) stop
/// paying full price when the answer hasn't moved. TTL is intentionally
/// short — `merge-base` only changes when HEAD or `origin/<base>` move,
/// both of which are user-initiated git ops, so a 10s window is invisible
/// in practice while still bounding staleness after a manual `git fetch`.
pub struct MergeBaseCache {
    pub entries: RwLock<HashMap<String, MergeBaseCacheEntry>>,
}

impl MergeBaseCache {
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
        }
    }
}

/// TTL for `MergeBaseCache` entries. See `MergeBaseCache` doc comment for
/// the full rationale on why this is short.
pub const MERGE_BASE_CACHE_TTL: Duration = Duration::from_secs(10);

/// Application-wide managed state, shared across all Tauri commands.
pub struct AppState {
    pub db_path: PathBuf,
    pub worktree_base_dir: RwLock<PathBuf>,
    /// Agent sessions keyed by `chat_sessions.id` (the tab/session id).
    /// Each value carries its owning `workspace_id` for reverse lookups
    /// (tray aggregation, notifications, worktree path resolution).
    pub agents: Agents,
    pub(crate) session_startup: SessionStartup,
    /// Active PTY processes keyed by pty_id.
    pub ptys: RwLock<HashMap<u64, PtyHandle>>,
    /// Active file-tail streams for agent-owned background task terminal tabs.
    pub agent_task_tailers: RwLock<HashMap<i64, AgentTaskTailHandle>>,
    /// Counter for generating unique PTY IDs.
    pub next_pty_id: AtomicU64,
    /// mDNS-discovered servers on the local network.
    pub discovered_servers: RwLock<Vec<DiscoveredServer>>,
    /// Embedded local claudette-server process (when "Share this machine" is active).
    pub local_server: RwLock<Option<LocalServerState>>,
    /// Detected apps cache (populated on startup, read by open_workspace_in_app for TUI wrapping).
    pub detected_apps: RwLock<Vec<DetectedApp>>,
    /// Loopback Anthropic-compatible gateway used for experimental
    /// OpenAI-compatible Claude Code backends.
    #[cfg_attr(not(feature = "alternative-backends"), allow(dead_code))]
    pub backend_gateway: BackendGateway,
    /// System tray icon handle (None when tray is disabled).
    pub tray_handle: Mutex<Option<TrayIcon>>,
    /// Monotonic counter for generating unique tray IDs. Each call to
    /// `setup_tray` uses a new id so that Linux/libayatana-appindicator
    /// does not see a DBus-path collision when the user toggles the tray
    /// off then on (the previous tray's DBus objects release asynchronously
    /// on the GLib main loop, which can race with our re-registration).
    pub next_tray_seq: AtomicU64,
    /// Cached Claude Code OAuth token and usage data.
    pub usage_cache: RwLock<Option<UsageCacheEntry>>,
    /// Latest Codex `account/rateLimits/read` snapshot, kept fresh by
    /// a subscriber task spawned alongside each Codex app-server
    /// session in `commands::chat::send`. Read by `commands::usage`'s
    /// `get_session_usage` for any `CodexNative` / `CodexSubscription`
    /// session — when populated it supplies real subscription quotas
    /// (primary/secondary windows + credits) instead of falling back
    /// to the local-aggregate token totals. `None` until the first
    /// Codex session of the app lifetime publishes its seed.
    pub codex_rate_limits: RwLock<Option<CodexRateLimitSnapshot>>,
    /// Millis timestamp of the last successful Codex rate-limits probe
    /// (0 = none this run). The snapshot loaded from SQLite at launch can
    /// be days old, so the Usage panel re-probes when this is older than
    /// the usage TTL.
    pub codex_rate_limits_probed_at_ms: AtomicI64,
    /// Serializes Codex rate-limit probes so concurrent Usage panel
    /// requests share one `codex app-server` spawn instead of racing.
    pub codex_probe_lock: tokio::sync::Mutex<()>,
    /// In-memory credentials agent processes use to register child runs
    /// (`claudette agent run`). Never persisted; dies with the app.
    pub child_auth: claudette::child_run::ChildAuthRegistry,
    /// Short-lived cache for `agy -p /usage` snapshots (`(fetched_at_ms, snapshot)`).
    /// Avoids spawning `agy` on every composer usage poll tick.
    pub antigravity_usage_cache: RwLock<Option<(i64, claudette::usage::UsageSnapshot)>>,
    /// SCM + env-provider + language-grammar plugin registry.
    ///
    /// Wrapped as `RwLock<Arc<PluginRegistry>>` (rather than the simpler
    /// `RwLock<PluginRegistry>`) so callers can [`AppState::plugins_snapshot`]
    /// — clone the `Arc` and release the outer lock immediately. This
    /// matters because env-provider resolves can run for ~120 seconds
    /// (the new default timeout); holding the outer read lock for that
    /// long stalls every other Tauri command that also reads plugins
    /// (notably `list_claudette_plugins`, which is what the Plugins
    /// settings page awaits on mount). The snapshot pattern keeps the
    /// lock-hold-time bounded to the few microseconds it takes to
    /// `Arc::clone`, regardless of how long the resolve runs.
    ///
    /// Reseed paths swap the Arc by writing a fresh `Arc::new(...)`;
    /// in-flight snapshots keep working against the old registry until
    /// they drop.
    pub plugins: RwLock<Arc<PluginRegistry>>,
    #[cfg(feature = "voice")]
    /// Native voice provider registry and model cache metadata.
    pub voice: Arc<VoiceProviderRegistry>,
    /// mtime-keyed cache of env-provider exports. One entry per
    /// `(worktree, plugin_name)` pair, invalidated when any watched
    /// file (`.envrc`, `mise.toml`, `.env`, `flake.lock`, etc.) changes.
    pub env_cache: Arc<EnvCache>,
    /// Filesystem watcher that proactively evicts `env_cache` entries
    /// when any plugin's `watched` paths change on disk. Set at
    /// startup from `main.rs` once the `AppHandle` is available so
    /// the change callback can emit an `env-cache-invalidated` Tauri
    /// event; `None` before setup finishes or if watcher construction
    /// failed (logged, lazy mtime invalidation still covers).
    pub env_watcher: RwLock<Option<Arc<EnvWatcher>>>,
    /// Filesystem watcher for the file viewer's open buffers. Lets the
    /// frontend follow disk changes (agent edits, external git ops,
    /// out-of-app saves) without polling. Set at startup from
    /// `main.rs` once the `AppHandle` is available so the change
    /// callback can emit a `workspace-file-changed` Tauri event.
    /// `None` before setup finishes or if construction failed (logged;
    /// the file viewer falls back to its initial-load-only path).
    pub file_watcher: RwLock<Option<Arc<FileWatcher>>>,
    /// Cached PR/CI status data keyed by (repo_id, branch_name).
    pub scm_cache: ScmCache,
    /// Per `(repo_id, branch)` SCM fetch gate. Multiple workspaces can point
    /// at the same branch; this lets the first lookup populate the cache and
    /// the rest reuse it instead of shelling out in parallel. Idle, unheld
    /// gates are pruned on lookup so long-running sessions do not retain every
    /// branch forever.
    pub scm_fetch_locks: RwLock<HashMap<(String, String), AsyncGateEntry>>,
    /// Cached repo-wide SCM lists (open issues / open PRs by scope) keyed
    /// by `(repo_id, list_kind)`. Powers the project-view sections.
    pub repo_scm_lists_cache: RepoScmListsCache,
    /// The user's login on each repo's SCM provider, kept for the session.
    pub scm_current_user: claudette::scm::current_user::CurrentUserCache,
    /// Short-TTL cache for `git merge-base <base_branch> HEAD`, keyed by
    /// workspace_id. See `MergeBaseCache` doc comment for the full rationale.
    pub merge_base_cache: MergeBaseCache,
    /// Per-workspace gate for `load_diff_files`. Frontend callers normally
    /// de-dupe their own intervals, but file gutters, sidebar refreshes, and
    /// remote callers can still converge on the same workspace; this prevents
    /// backend git fanout from overlapping for one workspace. Idle, unheld
    /// gates are pruned on lookup.
    pub diff_load_locks: RwLock<HashMap<String, AsyncGateEntry>>,
    /// Per-workspace CI transition state for auto-fix triggering.
    pub ci_last_status: RwLock<HashMap<String, CiTransitionState>>,
    /// Per-workspace pull-request state as of the last SCM poll, keyed by
    /// workspace id. Lets auto-archive-on-merge require a witnessed
    /// non-merged→merged transition when the provider reports no merge
    /// timestamp. Deliberately keyed by workspace rather than by branch, so a
    /// branch rename starts fresh instead of inheriting the previous branch's
    /// history. In-memory only: a restart simply falls back to the merge-time
    /// check in `claudette::scm::auto_archive`.
    pub pr_last_observed: RwLock<HashMap<String, ObservedPr>>,
    /// Limits concurrent SCM CLI invocations.
    pub scm_semaphore: Arc<Semaphore>,
    /// The workspace the user is currently viewing. The polling loop reads
    /// this to keep the focused workspace on a 30s cadence while other
    /// workspaces back off. `None` when the user is on the dashboard or a
    /// repository overview rather than a specific workspace.
    pub selected_workspace_id: RwLock<Option<String>>,
    /// Last-known activity instant per workspace. Written on workspace
    /// selection and on agent turn start; read by the SCM polling loop to
    /// compute the tier interval. Seeded at startup from the most recent
    /// `chat_messages.created_at` per workspace so workspaces with recent
    /// chat history don't all start as stale.
    pub workspace_activity: RwLock<HashMap<String, Instant>>,
    /// When each workspace was last successfully polled by the SCM loop.
    /// Combined with `workspace_activity` to decide whether a workspace is
    /// due for another poll on the current tick.
    pub scm_last_polled: RwLock<HashMap<String, Instant>>,
    /// Pending updater handle from the most recent `check_for_updates_with_channel`
    /// call. The Update struct holds the downloaded payload + signature context
    /// and is not Serialize, so it lives here instead of crossing the IPC boundary.
    pub pending_update: tokio::sync::Mutex<Option<tauri_plugin_updater::Update>>,
    /// Boot-health probation state used after an updater install. The frontend
    /// clears the sentinel via `boot_ok`; otherwise the startup timer rolls back.
    pub boot_probation: Arc<BootProbationState>,
    /// CESP sound pack playback state (no-repeat + debounce tracking).
    pub cesp_playback: Mutex<claudette::cesp::SoundPlaybackState>,
    /// Cached `claude --help` parse result. Populated by a background task
    /// spawned at startup; `Loading` until it completes. Settings reads this
    /// to render the user-toggleable flags list.
    pub claude_flag_defs: Arc<RwLock<ClaudeFlagDiscovery>>,
    /// Cancellation signal for an in-flight `claude auth login` subprocess.
    /// The waiter task owns the `Child` directly and selects between
    /// `child.wait()` and this receiver; sending on the paired sender asks
    /// the waiter to kill the process and emit a cancelled completion event.
    /// `Some` while a flow is running, `None` otherwise.
    pub auth_login_cancel: tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// Writable stdin for the in-flight `claude auth login` subprocess.
    /// Claude Code's browser flow may ask the user to paste a one-time code;
    /// the frontend forwards that code here so clean profiles can complete
    /// login without an attached terminal.
    pub auth_login_stdin: tokio::sync::Mutex<Option<tokio::process::ChildStdin>>,
    /// Cancellation flags for in-flight bulk-cleanup runs, keyed by the
    /// frontend-supplied `request_id`. The Tauri command inserts an
    /// `Arc<AtomicBool>` on start and removes it on completion;
    /// `cancel_workspaces_bulk(request_id)` flips the flag. Both the
    /// per-row DB loop (in `ops::workspace::delete_workspaces_bulk`) and
    /// the post-DB worktree/branch cleanup loop check the same flag, so
    /// the user's Cancel click really does stop further work.
    pub bulk_cleanup_cancels: RwLock<HashMap<String, Arc<AtomicBool>>>,
    /// Repository IDs with a GUI-initiated `create_workspace` currently in
    /// flight. A create runs for several seconds (git worktree add + setup
    /// script + env resolve). The frontend's `creationInFlight` latch is a
    /// webview-scoped JS variable that a reload resets to `false`, so on its
    /// own it can't stop a reload-then-reclick from minting a duplicate `-N`
    /// workspace. This set lives in the Rust process — unaffected by webview
    /// reloads — and `create_workspace` consults it before each create.
    /// Keyed per repo so unrelated repos still create concurrently. See
    /// issue #896.
    pub workspace_creates_in_flight: Mutex<HashSet<String>>,
    /// Nudges the native agent scheduler after a wakeup/routine is created,
    /// deleted, or manually fired so the polling loop can recompute its next
    /// deadline immediately instead of waiting for the fallback tick.
    pub scheduler_notify: Arc<tokio::sync::Notify>,
    /// In-flight blocking interactive requests from Claudette MCP tools
    /// (`ask_user` / `request_review`), keyed by `tool_use_id`. See
    /// [`McpPendingReply`].
    pub mcp_pending_replies: RwLock<HashMap<String, McpPendingReply>>,
    /// Ephemeral in-memory state for Claudette Chat (app-level configuration
    /// and orchestration assistant). Never persisted to SQLite.
    pub app_chat: RwLock<crate::commands::app_chat::AppChatState>,
    /// Each chat's plan mode, model and backend as its last turn ran with
    /// them, reported to remote callers on `get_chat_snapshot`. In memory.
    pub turn_settings: claudette::chat_turn_settings::TurnSettingsBook,
    /// Currently focused chat session id in the active workspace, synced by
    /// the frontend so background cleanup (e.g. auto-archiving resolved
    /// factory review tabs) never closes the tab the user is actively viewing.
    pub selected_chat_session_id: Mutex<Option<String>>,
    /// What only the window knows and would lose.
    pub window_work: crate::window_work::WindowWork,
    pub quit_question: crate::quit_guard::Asking,
    /// The update that is in place, with only the restart into it left.
    pub installed_update: Mutex<Option<crate::commands::updater::UpdateInfo>>,
}

impl AppState {
    pub fn new(db_path: PathBuf, worktree_base_dir: PathBuf, plugins: PluginRegistry) -> Self {
        // Hydrate the Codex rate-limits cache from SQLite so the
        // composer usage meter has real plan quotas to render the
        // first time the user selects a Codex backend after launch.
        // Best-effort: a missing/corrupt row falls back to `None` and
        // the next chat turn (or prefetch command) repopulates the
        // in-memory + on-disk copies together.
        let codex_rate_limits = claudette::db::Database::open(&db_path)
            .ok()
            .and_then(|db| db.load_codex_rate_limits().ok().flatten());

        Self {
            db_path,
            worktree_base_dir: RwLock::new(worktree_base_dir),
            agents: Agents::new(crate::commands::workflow::turn::may_be_free),
            session_startup: SessionStartup::default(),
            ptys: RwLock::new(HashMap::new()),
            agent_task_tailers: RwLock::new(HashMap::new()),
            next_pty_id: AtomicU64::new(1),
            discovered_servers: RwLock::new(Vec::new()),
            local_server: RwLock::new(None),
            detected_apps: RwLock::new(Vec::new()),
            backend_gateway: BackendGateway::new(),
            tray_handle: Mutex::new(None),
            next_tray_seq: AtomicU64::new(1),
            usage_cache: RwLock::new(None),
            codex_rate_limits: RwLock::new(codex_rate_limits),
            codex_rate_limits_probed_at_ms: AtomicI64::new(0),
            codex_probe_lock: tokio::sync::Mutex::new(()),
            child_auth: claudette::child_run::ChildAuthRegistry::new(),
            antigravity_usage_cache: RwLock::new(None),
            plugins: RwLock::new(Arc::new(plugins)),
            #[cfg(feature = "voice")]
            voice: Arc::new(VoiceProviderRegistry::new(
                VoiceProviderRegistry::default_model_root(),
            )),
            env_cache: Arc::new(EnvCache::new()),
            env_watcher: RwLock::new(None),
            file_watcher: RwLock::new(None),
            scm_cache: ScmCache::new(),
            scm_fetch_locks: RwLock::new(HashMap::new()),
            repo_scm_lists_cache: RepoScmListsCache::new(),
            scm_current_user: Default::default(),
            merge_base_cache: MergeBaseCache::new(),
            diff_load_locks: RwLock::new(HashMap::new()),
            ci_last_status: RwLock::new(HashMap::new()),
            pr_last_observed: RwLock::new(HashMap::new()),
            scm_semaphore: Arc::new(Semaphore::new(4)),
            selected_workspace_id: RwLock::new(None),
            workspace_activity: RwLock::new(HashMap::new()),
            scm_last_polled: RwLock::new(HashMap::new()),
            pending_update: tokio::sync::Mutex::new(None),
            boot_probation: Arc::new(BootProbationState::default()),
            cesp_playback: Mutex::new(claudette::cesp::SoundPlaybackState::new()),
            claude_flag_defs: Arc::new(RwLock::new(ClaudeFlagDiscovery::Loading)),
            auth_login_cancel: tokio::sync::Mutex::new(None),
            auth_login_stdin: tokio::sync::Mutex::new(None),
            bulk_cleanup_cancels: RwLock::new(HashMap::new()),
            workspace_creates_in_flight: Mutex::new(HashSet::new()),
            scheduler_notify: Arc::new(tokio::sync::Notify::new()),
            mcp_pending_replies: RwLock::new(HashMap::new()),
            app_chat: RwLock::new(crate::commands::app_chat::AppChatState::default()),
            turn_settings: Default::default(),
            selected_chat_session_id: Mutex::new(None),
            window_work: Default::default(),
            quit_question: Default::default(),
            installed_update: Mutex::new(None),
        }
    }

    pub fn next_pty_id(&self) -> u64 {
        self.next_pty_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Try to claim the workspace-creation slot for `repo_id`.
    ///
    /// Returns `true` if the slot was free (the caller may proceed with the
    /// create) and `false` if a create for this repo is already in flight.
    /// The matching release is [`AppState::end_workspace_create`], normally
    /// run from a `Drop` guard so it fires on every exit path. See the
    /// `workspace_creates_in_flight` field and issue #896.
    pub fn try_begin_workspace_create(&self, repo_id: &str) -> bool {
        self.workspace_creates_in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(repo_id.to_string())
    }

    /// Release the workspace-creation slot for `repo_id`. Idempotent —
    /// releasing a repo that holds no slot is a harmless no-op.
    pub fn end_workspace_create(&self, repo_id: &str) {
        self.workspace_creates_in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(repo_id);
    }

    /// Snapshot the plugin registry for use across `await` points.
    ///
    /// The lock is held only long enough to `Arc::clone` the inner
    /// pointer; the returned `Arc<PluginRegistry>` keeps working even
    /// if a concurrent reseed swaps the registry mid-flight (the old
    /// Arc lives until the last snapshot is dropped).
    ///
    /// Callers MUST prefer this over `state.plugins.read().await`
    /// whenever the registry is needed across an `await` that could
    /// take more than a few milliseconds — env-provider resolves are
    /// the canonical example, but agent spawns and PTY creates also
    /// qualify. Direct `read()` is fine for the snapshot itself
    /// (read-then-clone-then-drop) and for the swap-on-reseed write
    /// path; everything else should go through this helper to keep
    /// the Plugins settings page from stalling while env loads.
    pub async fn plugins_snapshot(&self) -> Arc<PluginRegistry> {
        Arc::clone(&*self.plugins.read().await)
    }

    /// Register a blocking MCP interactive request and return the receiver the
    /// bridge handler awaits. The matching answer is delivered by
    /// [`Self::take_mcp_reply_for_session`]; an abandoned request is cleaned up by
    /// [`Self::drain_mcp_replies_for_session`].
    pub async fn register_mcp_reply(
        &self,
        tool_use_id: String,
        chat_session_id: String,
    ) -> oneshot::Receiver<serde_json::Value> {
        let (tx, rx) = oneshot::channel();
        self.mcp_pending_replies.write().await.insert(
            tool_use_id,
            McpPendingReply {
                chat_session_id,
                reply: tx,
            },
        );
        rx
    }

    /// Non-destructive check used by the submit handlers to decide whether a
    /// pending control is MCP-originated (reply via oneshot) or CLI-originated
    /// (reply via `control_response`).
    pub async fn is_mcp_pending(&self, tool_use_id: &str) -> bool {
        self.mcp_pending_replies
            .read()
            .await
            .contains_key(tool_use_id)
    }

    /// Remove and return the reply sender for `tool_use_id` only if it
    /// belongs to `chat_session_id`; otherwise leave it in place.
    pub async fn take_mcp_reply_for_session(
        &self,
        chat_session_id: &str,
        tool_use_id: &str,
    ) -> Option<McpPendingReply> {
        let mut replies = self.mcp_pending_replies.write().await;
        if replies.get(tool_use_id)?.chat_session_id != chat_session_id {
            return None;
        }
        replies.remove(tool_use_id)
    }

    /// Drop every pending MCP reply sender belonging to a session. Dropping the
    /// sender unblocks the awaiting bridge handler with a `RecvError`, which it
    /// surfaces to the agent as a cancelled interaction. Called from the
    /// session teardown paths (stop / reset / migrate) so a blocked `ask_user`
    /// can't hang after the user abandons it.
    pub async fn drain_mcp_replies_for_session(&self, chat_session_id: &str) {
        self.mcp_pending_replies
            .write()
            .await
            .retain(|_, v| v.chat_session_id != chat_session_id);
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    // ---- Regression: Plugins page hangs while env loads ---------------------
    //
    // The `state.plugins` lock pattern is what keeps the Plugins settings page
    // (which awaits `list_claudette_plugins`) responsive while a long-running
    // env-provider resolve is in flight elsewhere in the app. Before the
    // `Arc<PluginRegistry>` snapshot fix, the env-resolve held the outer
    // `RwLock` for the full ~120s of its `host.exec` budget, and any
    // concurrent `list_claudette_plugins` call queued behind it (especially
    // problematic given tokio's writer-preferring fairness — a brief setting
    // write would freeze every reader behind it).
    //
    // These tests pin the invariant so a future refactor that re-introduces
    // long-held outer locks fails fast in CI rather than as a UX bug report.

    use claudette::plugin_runtime::PluginRegistry;

    fn empty_registry() -> PluginRegistry {
        // Empty plugin dir — no plugins, no Lua, no I/O. We're testing the
        // lock pattern, not what's inside the registry.
        let dir = tempfile::tempdir().unwrap();
        PluginRegistry::discover(dir.path())
    }

    /// `plugins_snapshot()` must not hold the outer lock past return —
    /// otherwise a concurrent `list_claudette_plugins` would queue behind a
    /// long-running env resolve. Holding a snapshot is fine; it's the outer
    /// `RwLock` that must stay free.
    #[tokio::test]
    async fn plugins_snapshot_releases_outer_lock_for_concurrent_writes() {
        let lock = RwLock::new(Arc::new(empty_registry()));

        // Take a snapshot — this is what env-resolve does at its top.
        let snapshot = Arc::clone(&*lock.read().await);

        // Even with the snapshot still held, a write swap must succeed
        // immediately. 50ms is deliberately tight: any real lock contention
        // would blow past this on even the slowest CI runner.
        let write_result = tokio::time::timeout(Duration::from_millis(50), async {
            let mut guard = lock.write().await;
            *guard = Arc::new(empty_registry());
        })
        .await;
        assert!(
            write_result.is_ok(),
            "write must not be blocked by a held snapshot — \
             see AppState::plugins_snapshot doc"
        );

        // Snapshot is still valid even after the swap — Arc keeps the old
        // registry alive until every snapshot drops. This is what lets in-
        // flight env-resolves keep working across a reseed.
        assert_eq!(snapshot.plugins.len(), 0);
    }

    /// While one task is mid-resolve (holding a snapshot), another task's
    /// `plugins_snapshot()` must return within milliseconds. This is the
    /// exact contract `list_claudette_plugins` relies on to keep the
    /// Plugins settings page from showing "Loading…" indefinitely while
    /// `prepare_workspace_environment` runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_snapshot_during_long_resolve_returns_immediately() {
        let lock = Arc::new(RwLock::new(Arc::new(empty_registry())));

        // Simulate a long-running env-resolve: spawn a task that takes a
        // snapshot and holds it (with the snapshot still alive) for the
        // duration of the test. The fix means the OUTER lock isn't held;
        // only an Arc reference is.
        let lock_for_holder = Arc::clone(&lock);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
        let holder = tokio::spawn(async move {
            let _snapshot = Arc::clone(&*lock_for_holder.read().await);
            started_tx.send(()).unwrap();
            // Hold the snapshot until the test signals "you can drop it now".
            // Mirrors how a real resolve awaits the Lua VM.
            let _ = finish_rx.await;
        });

        started_rx.await.unwrap();

        // The Plugins settings page does this on mount: take a snapshot to
        // build its `ClaudettePluginInfo` list. Even with the resolve task
        // holding its own snapshot, this must return well under 50ms.
        let elapsed = {
            let started = std::time::Instant::now();
            let _list_snapshot = Arc::clone(&*lock.read().await);
            started.elapsed()
        };
        assert!(
            elapsed < Duration::from_millis(50),
            "list_claudette_plugins-equivalent snapshot took {elapsed:?} \
             while a concurrent env-resolve was in flight; the Arc \
             snapshot pattern must keep the outer lock contention-free"
        );

        // Cleanup.
        finish_tx.send(()).unwrap();
        holder.await.unwrap();
    }
}

// ---- Regression: duplicate workspace creation (issue #896) --------------
//
// Cross-platform (not `#[cfg(unix)]`) because the in-flight slot logic has
// no OS-specific code. Pins the per-repo single-flight contract that stops
// a webview reload + re-click from minting a duplicate `-N` workspace.
#[cfg(test)]
mod create_slot_tests {
    use super::AppState;
    use claudette::plugin_runtime::PluginRegistry;

    /// Build a throwaway `AppState`. The temp dir is returned so the caller
    /// keeps it alive — `AppState::new` opens a SQLite DB under it during
    /// construction, but the slot methods under test never touch disk.
    fn test_state() -> (AppState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::discover(dir.path());
        let state = AppState::new(
            dir.path().join("claudette.db"),
            dir.path().join("worktrees"),
            registry,
        );
        (state, dir)
    }

    #[test]
    fn workspace_create_slot_is_single_flight_per_repo() {
        let (state, _dir) = test_state();

        // First claim for a repo wins.
        assert!(state.try_begin_workspace_create("repo-a"));
        // A second claim while the first is in flight is rejected — this is
        // the guard that survives a webview reload.
        assert!(!state.try_begin_workspace_create("repo-a"));
        // A different repo is unaffected: concurrent creates across repos
        // are still allowed.
        assert!(state.try_begin_workspace_create("repo-b"));

        // Releasing repo-a's slot makes it claimable again.
        state.end_workspace_create("repo-a");
        assert!(state.try_begin_workspace_create("repo-a"));

        // Releasing a repo that holds no slot is a harmless no-op.
        state.end_workspace_create("never-claimed");
    }

    #[tokio::test]
    async fn mcp_reply_round_trip_delivers_answer() {
        let (state, _dir) = test_state();
        let rx = state.register_mcp_reply("tu1".into(), "sess".into()).await;
        assert!(state.is_mcp_pending("tu1").await);

        // The submit handler takes the sender and delivers the answer.
        let pending = state
            .take_mcp_reply_for_session("sess", "tu1")
            .await
            .expect("registered");
        assert_eq!(pending.chat_session_id, "sess");
        pending
            .reply
            .send(serde_json::json!({ "verdict": "approve" }))
            .unwrap();

        // The bridge handler awaiting `rx` receives it, and the entry is gone.
        assert_eq!(rx.await.unwrap()["verdict"], "approve");
        assert!(!state.is_mcp_pending("tu1").await);
    }

    #[tokio::test]
    async fn drain_cancels_session_replies_but_spares_others() {
        let (state, _dir) = test_state();
        let rx_target = state
            .register_mcp_reply("tu_target".into(), "sess".into())
            .await;
        let rx_other = state
            .register_mcp_reply("tu_other".into(), "other".into())
            .await;

        // Tearing down "sess" drops its sender → the awaiting handler errors
        // (surfaced to the agent as a cancelled interaction)…
        state.drain_mcp_replies_for_session("sess").await;
        assert!(rx_target.await.is_err());
        assert!(!state.is_mcp_pending("tu_target").await);

        // …while an unrelated session's pending reply is untouched.
        assert!(state.is_mcp_pending("tu_other").await);
        let pending = state
            .take_mcp_reply_for_session("other", "tu_other")
            .await
            .unwrap();
        pending
            .reply
            .send(serde_json::json!({ "ok": true }))
            .unwrap();
        assert_eq!(rx_other.await.unwrap()["ok"], true);
    }
}
