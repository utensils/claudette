//! The async bridge between the immediate-mode UI thread and the
//! `claudette` core.
//!
//! The UI sends [`Command`]s over an unbounded tokio channel; a multi-thread
//! runtime handles each one on its own task and reports back with
//! [`Event`]s over a std channel that the UI drains at the top of every
//! frame. Every send calls `ctx.request_repaint()`, so the UI wakes exactly
//! when there is something new and sits at 0% CPU otherwise.
//!
//! `rusqlite::Connection` is not `Send`: every DB operation opens a fresh
//! `Database::open(&db_path)` inside `spawn_blocking`.

mod agent_prompt;
pub mod agent_runtime;
pub mod attachments;
pub(crate) mod background_tasks;
pub mod chat_ops;
mod chrome;
pub mod cleanup;
pub mod code_trust;
pub(crate) mod data;
pub mod documents;
mod documents_failures;
pub(crate) mod env_watch;
pub mod factory;
pub(crate) mod file_ops;
mod file_watch;
pub mod files;
mod gateway;
mod gateway_translate;
pub mod guards;
mod language;
pub(crate) mod launch_migrations;
pub mod lifecycle;
pub(crate) mod listing;
mod maintenance;
pub(crate) mod mcp_bridge;
mod mcp_documents;
mod mcp_scheduling;
pub mod metric_detail;
pub mod open_terminal;
pub mod remote;
pub mod repo_ops;
pub mod review;
pub mod rollback;
mod save_dialog;
pub mod scheduler;
pub mod scheduler_runner;
pub mod scm;
mod scm_model;
mod scm_poll;
pub mod sessions;
pub mod settings;
pub mod setup;
pub(crate) mod startup;
pub mod steer;
pub(crate) mod subagents;
mod terminal;
pub(crate) mod turn;
#[cfg(test)]
mod untrusted_tests;
pub mod updater;
pub mod usage;
pub mod viewer;
pub mod voice;
pub(crate) mod workspace_env;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use claudette::model::diff::{DiffFile, StagedDiffFiles};
use claudette::model::{
    ChatMessage, ChatSession, CompletedTurnData, ConversationCheckpoint, DashboardMetrics,
    Repository, TerminalTab, Workspace,
};

pub use files::{DiffSource, GitOp, History, Layer};
use tokio::sync::mpsc;

pub use agent_runtime::{BackendGates, PermissionChoice, PromptKind, Reply};
pub use chat_ops::{ComposerAttachment, DirOp};
pub use turn::{CliSend, TurnOptions, TurnUpdate};

/// Requests from the UI thread.
#[derive(Debug, Clone)]
pub enum Command {
    Hydrate,
    FileOp(file_ops::Request),
    RefreshMetrics {
        range: Option<claudette::metrics::MetricsRange>,
    },
    SessionUsage(usage::session::Request),
    /// Dashboard plan usage; `force` bypasses the account caches.
    LoadUsage {
        force: bool,
    },
    LoadSessions {
        workspace_id: String,
    },
    LoadMessages {
        chat_session_id: String,
        before_message_id: Option<String>,
    },
    CreateSession {
        workspace_id: String,
        launch: Option<Box<sessions::Launch>>,
    },
    OpenSession {
        workspace_id: String,
        chat_session_id: String,
    },
    ArchiveSession {
        workspace_id: String,
        chat_session_id: String,
        auto_replace: bool,
    },
    RenameSession {
        chat_session_id: String,
        name: String,
    },
    ReorderSessions {
        workspace_id: String,
        session_ids: Vec<String>,
    },
    CreateWorkspace {
        repo_id: String,
        name: String,
        input_values: Option<HashMap<String, String>>,
    },
    RestoreWorkspace {
        workspace_id: String,
    },
    LoadFileList {
        started: std::time::Instant,
        workspace_id: String,
        worktree: String,
    },
    LoadChanges {
        workspace_id: String,
        history: Option<Arc<History>>,
    },
    LoadFileDiff {
        workspace_id: String,
        worktree: String,
        merge_base: String,
        path: String,
        /// Pane request id the result is matched against.
        request: u64,
        source: DiffSource,
    },
    /// Read the file for Copy or Markdown preview at the selected revision.
    ReadDiffText {
        revision: Option<String>,
        workspace_id: String,
        worktree: String,
        path: String,
        request: u64,
        preview: bool,
    },
    LoadDiffContext {
        workspace_id: String,
        worktree: String,
        path: String,
        request: u64,
    },
    /// Save an editor buffer.
    WriteFile {
        request: u64,
        workspace_id: String,
        worktree: String,
        path: String,
        content: String,
        content_id: u64,
        /// The disk fingerprint the buffer was based on: the write is
        /// refused when the file no longer matches (`None`: overwrite).
        expected: Option<u64>,
    },
    /// Look which language servers are installed, for Settings.
    FindLanguageServers(claudette::lsp::Config),
    /// The git-gutter base blob (`HEAD` or a merge-base SHA).
    LoadGutterBase {
        workspace_id: String,
        worktree: String,
        path: String,
        revision: String,
    },
    ComputeGutter {
        workspace_id: String,
        path: String,
        version: u64,
        base: Arc<String>,
        text: String,
    },
    GitFileOp {
        workspace_id: String,
        worktree: String,
        paths: Vec<String>,
        op: GitOp,
    },
    /// `chat_session_id`: list that session's checkpoints (plus legacy
    /// rows without one) instead of the whole workspace's.
    LoadCheckpoints {
        workspace_id: String,
        chat_session_id: Option<String>,
    },
    /// Workspace → Open in Terminal (`open_terminal`).
    OpenInTerminal {
        worktree: String,
    },
    OpenInApp {
        app_id: String,
        worktree: String,
    },
    LoadCheckpointSummary {
        workspace_id: String,
        worktree: String,
        checkpoint_id: String,
    },
    /// `chat_session_id`: also roll that session's chat back
    /// (`rollback::restore`).
    RestoreCheckpoint {
        workspace_id: String,
        worktree: String,
        checkpoint_id: String,
        chat_session_id: Option<String>,
    },
    ReadFile {
        known: Option<(u64, u64)>,
        request: u64,
        workspace_id: String,
        worktree: String,
        path: String,
    },
    SaveSetting {
        key: String,
        value: String,
    },
    OpenLocalFile(crate::file_links::ExternalFile),
    OpenPath {
        path: String,
    },
    SendMessage {
        workspace_id: String,
        chat_session_id: String,
        prompt: String,
        options: TurnOptions,
        attachments: Vec<ComposerAttachment>,
        /// An agent shell's IPC send (`caller_session_id`), never the owner's.
        from_agent: bool,
        /// The CLI's `message_id` / `mentioned_files`.
        cli: turn::CliSend,
        queue_id: Option<u64>,
    },
    Steer {
        chat_session_id: String,
        id: u64,
        request: Box<steer::Request>,
    },
    Attachment(attachments::Request),
    #[cfg(claudette_image_bridge)]
    PasteAttachment {
        chat_session_id: String,
        revision: isize,
    },
    ResetSession(String),
    StopTurn {
        chat_session_id: String,
        /// An agent shell's IPC `stop_agent`, never the owner's stop.
        from_agent: bool,
    },
    /// The user answered an interactive card.
    Reply {
        chat_session_id: String,
        tool_use_id: String,
        reply: Reply,
    },
    /// Backend cards + provider switches for the model picker.
    LoadBackends {
        initial: bool,
    },
    ClaudeRemote {
        chat: String,
        request: u64,
        enable: Option<Box<TurnOptions>>,
    },
    Slash(chat_ops::slash::Job),
    LoadSlashCommands {
        workspace_id: String,
        worktree: String,
    },
    SessionDirs {
        chat_session_id: String,
        worktree: String,
        op: DirOp,
    },
    StopChildRun {
        session: String,
        id: String,
    },
    LoadTaskHistory {
        workspace_id: String,
        /// The active session, which the UI already has.
        skip: Option<String>,
        asked: u64,
    },
    /// `prepare_cross_harness_migration` on the machine that owns the chat.
    MigrateRemoteChat {
        chat_session_id: String,
    },
    LoadSubagents {
        chat_session_id: String,
    },
    PickAttachments {
        chat_session_id: String,
    },
    AttachPaths {
        chat_session_id: String,
        paths: Vec<PathBuf>,
    },
    RollbackTurn(rollback::turn::Request),
    ForkWorkspace {
        workspace_id: String,
        chat_session_id: Option<String>,
        checkpoint_id: Option<String>,
    },
    LoadTerminalTabs {
        workspace_id: String,
    },
    StopBackgroundTask {
        chat_session_id: String,
        task_id: String,
    },
    /// Subagents, by the ids the CLI knows them by.
    StopAgents {
        chat_session_id: String,
        task_ids: Vec<String>,
    },
    OpenTranscript {
        workspace_id: String,
        chat_session_id: String,
    },
    CreateTerminalTab {
        workspace_id: String,
    },
    ReorderTerminalTabs {
        workspace_id: String,
        tab_ids: Vec<i64>,
    },
    DeleteTerminalTab {
        workspace_id: String,
        tab_id: i64,
    },
    LoadPinnedPrompts {
        repo_id: String,
    },
    ResolveBaseBranch {
        repo_id: String,
    },
    /// Software Factory reads and owner actions (`backend::factory`).
    Factory(factory::FactoryCmd),
    /// Documents library, Decisions and the document pane (`backend::documents`).
    Documents(documents::DocsCmd),
    /// Delete an `app_settings` key (a setting back to "auto" / unset).
    DeleteSetting {
        key: String,
    },
    /// Loops & Schedules (`backend::scheduler`).
    Scheduler(scheduler::SchedCmd),
    /// Settings sections (`backend::settings`).
    Settings(settings::SettingsCmd),
    /// Dashboard metric detail modals (`backend::metric_detail`).
    Metrics(metric_detail::MetricCmd),
    /// Workspace sleep / wake / rename / archive / delete (`backend::lifecycle`).
    Cleanup(cleanup::Request),
    Lifecycle(lifecycle::LifecycleCmd),
    /// Add / remove repositories, import worktrees, required inputs (`backend::repo_ops`).
    Repo(repo_ops::RepoCmd),
    /// Delete / archive preflights (`backend::guards`).
    Guard(guards::GuardCmd),
    ApproveSetup(Box<setup::Review>, bool),
    /// PR detail, banner actions and repository issue / PR lists (`backend::scm`).
    Scm(scm::ScmCmd),
    /// Pull request reviews and their settings (`backend::review`).
    Review(review::ReviewCmd),
    /// Allow an untrusted workspace's code (`backend::code_trust`).
    Trust(code_trust::TrustCmd),
    /// Share this machine, the remote client and Nearby (`backend::remote`).
    Remote(remote::RemoteCmd),
    /// Composer dictation (`backend::voice`).
    Voice(voice::VoiceCmd),
    /// Update check, download and staging (`backend::updater`).
    Updater(updater::UpdaterCmd),
}

/// One Changes-tab load: the merge base, the flat list (badge, counts),
/// and the staged/unstaged/untracked/committed groups.
#[derive(Debug, Clone)]
pub struct ChangesSnapshot {
    pub merge_base: String,
    pub files: Vec<DiffFile>,
    pub staged: Option<StagedDiffFiles>,
    pub history: Option<Arc<History>>,
}

/// Everything startup hydration produces.
#[derive(Debug, Clone)]
pub struct Hydration {
    pub repositories: Vec<Repository>,
    pub workspaces: Vec<Workspace>,
    pub last_messages: Vec<ChatMessage>,
    pub scm_pr: HashMap<String, PrSummary>,
    pub scm_links: Vec<claudette::ops::review_runs::ReviewLinkView>,
    pub settings: HashMap<String, String>,
    pub metrics: Option<DashboardMetrics>,
}

/// The slice of the cached SCM status the shell shows (sidebar tag,
/// dashboard card, right-sidebar PR banner).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrSummary {
    pub number: Option<i64>,
    /// `PrState` in snake case: `open`, `draft`, `merged`, `closed`.
    pub state: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub draft: bool,
    /// The provider's overall CI status (`pending` / `success` / `failure`).
    pub ci_status: Option<String>,
    /// Per-check rows from the cache's `ci_json`.
    pub checks: Vec<crate::views::pr_banner::PrCheck>,
}

/// One pending interactive prompt, as the UI draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct PromptInfo {
    pub tool_use_id: String,
    pub tool_name: String,
    pub input: serde_json::Value,
    pub kind: PromptKind,
    /// Raised by the Claudette MCP tools (`ask_user` / `request_review`).
    pub via_mcp: bool,
}

/// Diagnostics for the Settings → About card.
#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    pub claude_path: Option<String>,
    pub git_path: Option<String>,
    pub codex_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

/// Reports from the worker runtime.
#[derive(Debug, Clone)]
pub enum Event {
    /// A staged file for the share sheet, which only the UI thread can show.
    ShareFile(std::path::PathBuf),
    Environment(Box<settings::workspace::providers::Message>),
    FileOp(file_ops::Completion),
    Hydrated(Box<Hydration>),
    /// Remotes and base branches that were not stored yet.
    RepoDefaults(Vec<repo_ops::RepoDefaults>),
    HydrateFailed(String),
    BranchResolved {
        workspace_id: String,
        branch: String,
    },
    Diagnostics(Diagnostics),
    Metrics(Box<DashboardMetrics>),
    Grammars(std::sync::Arc<crate::ui::syntax::grammars::Catalog>),
    SessionUsage {
        serial: u64,
        snapshot: claudette::usage::UsageSnapshot,
    },
    UsageProviders(Vec<usage::UsageProvider>),
    Usage {
        provider: usage::UsageProvider,
        usage: usage::ProviderUsage,
    },
    Sessions {
        workspace_id: String,
        sessions: Vec<ChatSession>,
        recent: Vec<ChatSession>,
    },
    AgentConclusion(Box<claudette::model::AgentConclusion>),
    Messages {
        chat_session_id: String,
        messages: Vec<ChatMessage>,
        conclusions: Vec<claudette::model::AgentConclusion>,
        attachments: Vec<claudette::model::AttachmentMeta>,
        turns: Vec<CompletedTurnData>,
        checkpoints: Option<Vec<ConversationCheckpoint>>,
        prepended: bool,
        has_more: bool,
    },
    SessionListFailed(String),
    /// The newest messages of a chat could not be read.
    MessagesFailed {
        chat_session_id: String,
        error: String,
    },
    SessionCreated(ChatSession),
    SessionInvocation {
        workspace_id: String,
        chat_session_id: String,
        line: String,
    },
    ConfigureSession {
        chat_session_id: String,
        launch: Box<sessions::Launch>,
    },
    SessionOpened {
        workspace_id: String,
        chat_session_id: String,
        result: Result<ChatSession, String>,
    },
    SessionReset(String),
    SessionArchived {
        workspace_id: String,
        chat_session_id: String,
        replacement: Option<ChatSession>,
    },
    TurnRolledBack {
        req: rollback::turn::Request,
        result: Result<rollback::turn::Draft, String>,
    },
    Forked {
        source: String,
        result: Result<(Box<Workspace>, String), String>,
    },
    WorkspaceCreated {
        workspace: Box<Workspace>,
        default_session_id: String,
        name_message: Option<String>,
    },
    WorkspaceRestored(Box<Workspace>),
    WorkspaceRestoreFailed(String),
    FileList {
        started: std::time::Instant,
        workspace_id: String,
        files: Result<listing::Listing, String>,
    },
    Changes {
        workspace_id: String,
        result: Result<ChangesSnapshot, String>,
    },
    FileDiff {
        workspace_id: String,
        request: u64,
        result: Result<crate::views::diff_viewer::Ready, String>,
    },
    DiffText {
        workspace_id: String,
        request: u64,
        preview: bool,
        result: Result<String, String>,
        /// The whole file's size when a preview holds only its start.
        cut: Option<u64>,
    },
    DiffContext {
        workspace_id: String,
        request: u64,
        result: Result<Vec<String>, String>,
    },
    FileSaved {
        request: u64,
        workspace_id: String,
        path: String,
        content_id: u64,
        /// `Ok(fingerprint of what was written)`.
        result: Result<u64, crate::editor::SaveError>,
    },
    /// From the language servers (`editor::intel`).
    Language(Box<claudette::lsp::Update>),
    /// Every known server, and its program when it is installed.
    LanguageServers(Vec<(&'static str, Option<PathBuf>)>),
    GutterBase {
        workspace_id: String,
        path: String,
        revision: String,
        result: Result<Option<String>, String>,
    },
    GutterMarks {
        workspace_id: String,
        path: String,
        version: u64,
        marks: Vec<crate::editor::gutter::LineMark>,
    },
    GitOpDone {
        workspace_id: String,
        paths: Vec<String>,
        op: GitOp,
        ok: bool,
    },
    Checkpoints {
        workspace_id: String,
        /// The session the list is scoped to (`None`: the whole workspace).
        chat_session_id: Option<String>,
        result: Result<Vec<ConversationCheckpoint>, String>,
    },
    CheckpointSummary {
        workspace_id: String,
        checkpoint_id: String,
        result: Result<Vec<DiffFile>, String>,
    },
    CheckpointRestored {
        workspace_id: String,
        checkpoint_id: String,
        /// The session whose chat was rolled back too.
        chat_session_id: Option<String>,
        ok: bool,
    },
    WorktreeFileChanged {
        workspace_id: String,
        path: String,
    },
    FileContent {
        request: u64,
        workspace_id: String,
        path: String,
        result: Result<viewer::Content, String>,
    },
    Steered {
        chat_session_id: String,
        id: u64,
        result: Result<(), String>,
    },
    AgentAttachment {
        chat_session_id: String,
        file: claudette::model::AttachmentMeta,
    },
    /// A system row was added to a chat outside the turn's stream.
    SystemMessage(ChatMessage),
    /// An on/off setting from the sidebar's view menu was not stored.
    SettingSaveFailed {
        key: String,
        previous: Option<String>,
    },
    UserMessagePersisted {
        msg: ChatMessage,
        attachments: Vec<claudette::model::AttachmentMeta>,
        steering: bool,
    },
    Prompt {
        workspace_id: String,
        chat_session_id: String,
        prompt: PromptInfo,
    },
    ReplyFailed {
        tool_use_id: String,
    },
    PlanApproved {
        chat_session_id: String,
        accept_edits: bool,
    },
    /// A Codex/ACP synthetic plan card was answered (locally, via CLI, or via
    /// a paired remote). The UI uses this to dispatch the follow-up turn even
    /// when the answer did not originate from a local button click.
    SyntheticPlanAnswered {
        chat_session_id: String,
        tool_use_id: String,
        approved: bool,
        feedback: String,
    },
    PromptResolved {
        chat_session_id: String,
        tool_use_id: String,
    },
    SubagentRun(claudette::model::SubagentRun),
    TaskCard {
        chat_session_id: String,
        tool_use_id: String,
        card: Box<turn::progress::Card>,
    },
    ChildProcesses(claudette::process_watch::ChildProcessSnapshot),
    SubagentRuns {
        chat_session_id: String,
        runs: Vec<claudette::model::SubagentRun>,
        children: Vec<claudette::model::ChildRun>,
    },
    /// The Agents tab's lists for a workspace's other sessions.
    TaskHistory {
        workspace_id: String,
        asked: u64,
        rows: Vec<crate::tasks::Other>,
    },
    ClaudeRemote {
        chat: String,
        status: turn::remote_control::Status,
    },
    Backends {
        backends: Vec<claudette::agent_backend::AgentBackendConfig>,
        gates: BackendGates,
    },
    SlashResult(chat_ops::slash::Outcome),
    SlashCommands {
        workspace_id: String,
        commands: Vec<claudette::slash_commands::SlashCommand>,
        usage: std::collections::HashMap<String, i64>,
    },
    SessionDirs {
        chat_session_id: String,
        dirs: Vec<String>,
    },
    AttachmentsAdded {
        chat_session_id: String,
        files: Vec<ComposerAttachment>,
    },
    SessionRenamed {
        chat_session_id: String,
        name: String,
    },
    /// Another turn won the slot before the UI's send reached the worker.
    SendDeferred {
        chat_session_id: String,
        send: Box<turn::DeferredSend>,
    },
    /// A turn's process took the prompt (every origin: composer, CLI,
    /// scheduler, factory). The UI tracks it as live from here.
    TurnStarted {
        workspace_id: String,
        chat_session_id: String,
        pid: u32,
        turn_id: u64,
    },
    Turn {
        chat_session_id: String,
        update: TurnUpdate,
    },
    Toast {
        kind: ToastKind,
        message: String,
    },
    TerminalTabs {
        workspace_id: String,
        result: Result<Vec<TerminalTab>, String>,
    },
    SessionAdvanced {
        chat_session_id: String,
        session_id: String,
        turns: u32,
    },
    ShellJobs(Vec<background_tasks::Job>),
    BackgroundTask(Box<claudette::agent::background::AgentBackgroundTaskEvent>),
    SetupTerminal(Box<TerminalTab>),
    TerminalTabCreated {
        workspace_id: String,
        result: Result<TerminalTab, String>,
    },
    PinnedPrompts {
        repo_id: String,
        prompts: Vec<claudette::model::PinnedPrompt>,
    },
    BaseBranch {
        repo_id: String,
        branch: String,
    },
    Factory(Box<factory::FactoryUpdate>),
    Documents(Box<documents::DocsUpdate>),
    Scheduler(Box<scheduler::SchedUpdate>),
    Settings(Box<settings::SettingsUpdate>),
    MetricDetail(Box<metric_detail::MetricUpdate>),
    Cleanup(Box<cleanup::Update>),
    Lifecycle(Box<lifecycle::LifecycleUpdate>),
    Repo(Box<repo_ops::RepoUpdate>),
    Guard(Box<guards::GuardUpdate>),
    Setup(Box<setup::Update>),
    WorkspaceSubmitted(Result<(), String>),
    Scm(Box<scm::ScmUpdate>),
    Review(Box<review::ReviewUpdate>),
    Trust(Box<code_trust::TrustUpdate>),
    /// Settings the backend stored itself; `None` is a removed one.
    SettingsWritten(Vec<(String, Option<String>)>),
    Remote(Box<remote::RemoteUpdate>),
    Voice(Box<voice::VoiceUpdate>),
    Updater(Box<updater::UpdaterUpdate>),
    /// An `OpsHooks::notification` from a core op (the session-start sound).
    Notify(claudette::ops::NotificationEvent),
    /// A factory's owner notification (`factory::live::notifications`):
    /// `title` / `body` replace the stock banner text when not empty.
    FactoryNotify {
        kind: claudette::ops::NotificationEvent,
        workspace_id: Option<String>,
        title: String,
        body: String,
    },
}

/// Sends events to the UI and wakes it.
#[derive(Clone)]
pub struct Emitter {
    tx: std::sync::mpsc::Sender<Event>,
    ctx: egui::Context,
}

impl Emitter {
    /// A detached emitter and its receiving end (tests).
    #[cfg(test)]
    pub fn test_pair() -> (Self, std::sync::mpsc::Receiver<Event>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (
            Self {
                tx,
                ctx: egui::Context::default(),
            },
            rx,
        )
    }

    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    pub fn emit(&self, event: Event) {
        // Share this machine: mirror it to paired clients in the wire shape.
        if remote::bus::is_open() {
            remote::forward::forward(&event);
        }
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }

    /// An event about a paired machine: its other clients hear about it
    /// from that machine, so it is never mirrored to ours.
    pub fn emit_paired(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }

    pub fn toast(&self, kind: ToastKind, message: impl Into<String>) {
        self.emit(Event::Toast {
            kind,
            message: message.into(),
        });
    }
}

/// Shared worker-side state.
#[derive(Clone)]
pub struct Worker {
    pub db_path: PathBuf,
    pub emitter: Emitter,
    /// Running agent turns: chat session id → CLI pid.
    pub running: Arc<Mutex<HashMap<String, u32>>>,
    /// Persistent agent processes and pending interactive prompts.
    pub runtime: Arc<agent_runtime::Runtime>,
}

/// Owned by the app: the runtime plus both channel ends.
pub struct Backend {
    file_watches: tokio::sync::watch::Sender<Option<file_watch::Tabs>>,
    language: claudette::lsp::Handle,
    cmd_tx: mpsc::UnboundedSender<Command>,
    worker: Worker,
    evt_rx: std::sync::mpsc::Receiver<Event>,
    db_path: PathBuf,
    agents: Arc<agent_runtime::Runtime>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Backend {
    /// Idempotent shutdown: stop every agent process this shell started, stop
    /// remote sharing and local gateways, and clear exported documents. Called
    /// from both `eframe::App::on_exit` (so Dock Quit / logout tears down
    /// cleanly even when winit calls `exit()`) and `Drop`.
    /// End the terminal shells and what they started. Quit only, before
    /// [`Self::shutdown`]: winit may `exit()` without dropping the panes.
    pub fn end_shells(&self, pids: Vec<u32>) {
        if let Some(runtime) = &self.runtime {
            runtime.block_on(agent_runtime::reap::stop_trees(pids));
        }
    }

    pub fn shutdown(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        let agents = self.agents.clone();
        let language = self.language.clone();
        runtime.block_on(async move {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::join!(agents.shutdown(), remote::host::stop(), language.shutdown());
            })
            .await;
        });
        gateway::shutdown_all();
        runtime.shutdown_timeout(std::time::Duration::from_secs(1));
        documents::clear_exports();
        attachments::clear_exports();
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Backend {
    pub fn start(db_path: PathBuf, ctx: egui::Context) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("claudette-egui-worker")
            .enable_all()
            .build()?;
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();
        let (evt_tx, evt_rx) = std::sync::mpsc::channel::<Event>();
        let agents = Arc::new(agent_runtime::Runtime::default());
        let worker = Worker {
            db_path: db_path.clone(),
            emitter: Emitter { tx: evt_tx, ctx },
            running: Arc::new(Mutex::new(HashMap::new())),
            runtime: agents.clone(),
        };
        let dispatcher = worker.clone();
        runtime.spawn_blocking(documents::clear_exports);
        // Background automation runs only in the instance that owns the
        // data dir and was not started with `--no-background`.
        let background = crate::os::background::enabled();
        let language = {
            let _entered = runtime.enter();
            language::start(&worker)
        };
        if background {
            runtime.spawn(scheduler_runner::run_loop(worker.clone()));
            runtime.spawn(scm_poll::run(worker.clone()));
        } else {
            tracing::info!(target: "claudette::egui", "scheduler and SCM polling are off");
        }
        startup::spawn(runtime.handle(), db_path.clone());
        {
            let _entered = runtime.enter();
            factory::live::start(&worker);
            env_watch::start(worker.emitter.clone(), db_path.clone());
            // Nearby: the documented launch-time exception (mDNS).
            remote::mdns::start(&worker);
        }
        // Preserve the order of layout snapshots and session mutations. Detached
        // futures can otherwise reach SQLite in reverse order during bulk closes.
        let (ordered, mut writes) = mpsc::unbounded_channel();
        let writer = worker.clone();
        runtime.spawn(async move {
            while let Some(cmd) = writes.recv().await {
                dispatch(writer.clone(), cmd).await;
            }
        });
        runtime.spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                if matches!(
                    cmd,
                    Command::SaveSetting { .. }
                        | Command::DeleteSetting { .. }
                        | Command::Settings(settings::SettingsCmd::Agents(
                            settings::agents::Cmd::SaveBackend(_)
                                | settings::agents::Cmd::SaveBackendSecret { .. }
                                | settings::agents::Cmd::DeleteBackend(_)
                        ))
                        | Command::Settings(settings::SettingsCmd::System(
                            settings::system::Cmd::SetPluginEnabled { .. }
                                | settings::system::Cmd::SetPluginSetting { .. }
                                | settings::system::Cmd::SetBuiltinEnabled { .. }
                        ))
                        | Command::LoadSessions { .. }
                        | Command::ArchiveSession { .. }
                        | Command::ReorderSessions { .. }
                        | Command::Repo(repo_ops::RepoCmd::Order(_))
                        // One write per keystroke in the env settings drawer.
                        | Command::Settings(settings::SettingsCmd::Workspace(
                            settings::workspace::Cmd::SetEnvRepoOverride { .. }
                        ))
                        | Command::CreateSession { .. }
                        | Command::OpenSession { .. }
                        | Command::CreateTerminalTab { .. }
                        | Command::DeleteTerminalTab { .. }
                        | Command::ReorderTerminalTabs { .. }
                        | Command::RenameSession { .. }
                ) {
                    let _ = ordered.send(cmd);
                    continue;
                }
                if let Command::Scm(scm::ScmCmd::Focus { workspace_id }) = &cmd {
                    scm::shared().focus_workspace(workspace_id.as_deref());
                    if workspace_id.is_none() {
                        continue;
                    }
                }
                let w = dispatcher.clone();
                spawn_detached(dispatch(w, cmd));
            }
        });
        Ok(Self {
            file_watches: file_watch::start(&runtime, worker.emitter.clone()),
            language,
            cmd_tx,
            worker,
            evt_rx,
            db_path,
            agents,
            runtime: Some(runtime),
        })
    }

    pub fn send(&self, cmd: Command) {
        if self.cmd_tx.send(cmd).is_err() {
            tracing::warn!(target: "claudette::egui", "backend worker is gone; command dropped");
        }
    }

    /// Drain every pending event (called once per frame).
    pub fn drain(&self) -> Vec<Event> {
        self.evt_rx.try_iter().collect()
    }

    /// The next event, if one comes in time.
    pub fn next(&self, limit: std::time::Duration) -> Option<Event> {
        self.evt_rx.recv_timeout(limit).ok()
    }

    pub fn db_path(&self) -> &std::path::Path {
        &self.db_path
    }

    /// The worker-side handles (for the CLI IPC server).
    pub fn worker(&self) -> Worker {
        self.worker.clone()
    }

    pub fn is_attention_cleared(&self, chat_session_id: &str) -> bool {
        self.agents.is_attention_cleared(chat_session_id)
    }

    /// The worker runtime, while the backend is alive.
    pub fn handle(&self) -> Option<tokio::runtime::Handle> {
        self.runtime.as_ref().map(|r| r.handle().clone())
    }
}

async fn dispatch(w: Worker, cmd: Command) {
    let Some(cmd) = remote::route::intercept(&w, cmd).await else {
        return;
    };
    match cmd {
        Command::Hydrate => data::hydrate(&w).await,
        Command::RefreshMetrics { range } => data::refresh_metrics(&w, range).await,
        Command::SessionUsage(request) => usage::session::load(&w, request).await,
        Command::LoadUsage { force } => usage::load(&w, force).await,
        Command::LoadSessions { workspace_id } => data::load_sessions(&w, workspace_id).await,
        Command::LoadMessages {
            chat_session_id,
            before_message_id,
        } => data::load_messages(&w, chat_session_id, before_message_id).await,
        Command::CreateSession {
            workspace_id,
            launch,
        } => sessions::create(&w, workspace_id, launch).await,
        Command::OpenSession {
            workspace_id,
            chat_session_id,
        } => sessions::open(&w, workspace_id, chat_session_id).await,
        Command::ArchiveSession {
            workspace_id,
            chat_session_id,
            auto_replace,
        } => {
            if let Err(e) =
                data::archive_session(&w, workspace_id, chat_session_id, auto_replace).await
            {
                w.emitter
                    .toast(ToastKind::Error, format!("Failed to close session: {e}"));
            }
        }
        Command::RenameSession {
            chat_session_id,
            name,
        } => {
            if let Err(e) = data::rename_session(&w, chat_session_id, &name).await {
                w.emitter.toast(ToastKind::Error, e);
            }
        }
        Command::ReorderSessions {
            workspace_id,
            session_ids,
        } => data::reorder_sessions(&w, workspace_id, session_ids).await,
        Command::CreateWorkspace {
            repo_id,
            name,
            input_values,
        } => data::create_workspace(&w, repo_id, name, input_values).await,
        Command::RestoreWorkspace { workspace_id } => {
            data::restore_workspace(&w, workspace_id).await
        }
        Command::LoadFileList {
            workspace_id,
            worktree,
            started,
        } => listing::load(&w.emitter, workspace_id, worktree, started).await,
        Command::LoadChanges {
            workspace_id,
            history,
        } => data::load_changes(&w, workspace_id, history).await,
        Command::LoadFileDiff {
            workspace_id,
            worktree,
            merge_base,
            path,
            request,
            source,
        } => {
            files::load_diff(
                &w,
                workspace_id,
                worktree,
                merge_base,
                path,
                request,
                source,
            )
            .await
        }
        Command::ReadDiffText {
            revision,
            workspace_id,
            worktree,
            path,
            request,
            preview,
        } => {
            let read = files::diff_text(&worktree, &path, revision.as_deref(), preview).await;
            let (result, cut) = match read {
                Ok((text, cut)) => (Ok(text), cut),
                Err(e) => (Err(e), None),
            };
            w.emitter.emit(Event::DiffText {
                workspace_id,
                request,
                preview,
                result,
                cut,
            });
        }
        Command::LoadDiffContext {
            workspace_id,
            worktree,
            path,
            request,
        } => files::load_context(&w, workspace_id, worktree, path, request).await,
        Command::WriteFile {
            request,
            workspace_id,
            worktree,
            path,
            content,
            content_id,
            expected,
        } => {
            let req = files::WriteRequest {
                worktree,
                path,
                content,
                expected,
            };
            files::write_file(&w, workspace_id, req, content_id, request).await
        }
        Command::FindLanguageServers(config) => language::find(&w, config).await,
        Command::LoadGutterBase {
            workspace_id,
            worktree,
            path,
            revision,
        } => files::load_gutter_base(&w, workspace_id, worktree, path, revision).await,
        Command::ComputeGutter {
            workspace_id,
            path,
            version,
            base,
            text,
        } => files::compute_gutter(&w, workspace_id, path, version, base, text).await,
        Command::GitFileOp {
            workspace_id,
            worktree,
            paths,
            op,
        } => files::git_op(&w, workspace_id, worktree, paths, op).await,
        Command::LoadCheckpoints {
            workspace_id,
            chat_session_id,
        } => files::load_checkpoints(&w, workspace_id, chat_session_id).await,
        Command::LoadCheckpointSummary {
            workspace_id,
            worktree,
            checkpoint_id,
        } => files::checkpoint_summary(&w, workspace_id, worktree, checkpoint_id).await,
        Command::RestoreCheckpoint {
            workspace_id,
            worktree,
            checkpoint_id,
            chat_session_id,
        } => {
            rollback::restore(
                &w,
                rollback::RestoreRequest {
                    workspace_id,
                    worktree,
                    checkpoint_id,
                    chat_session_id,
                },
            )
            .await
        }
        Command::ReadFile {
            known,
            request,
            workspace_id,
            worktree,
            path,
        } => data::read_file(&w, workspace_id, worktree, path, request, known).await,
        Command::SaveSetting { key, value } => data::save_setting(&w, key, value).await,
        Command::FileOp(r) => file_ops::run(&w, r).await,
        Command::OpenLocalFile(file) => data::open_local_file(&w, file).await,
        Command::OpenPath { path } => data::open_path(&w, path),
        Command::OpenInApp { app_id, worktree } => {
            open_terminal::open_app(&w, app_id, worktree).await
        }
        Command::OpenInTerminal { worktree } => open_terminal::open(&w, worktree).await,
        Command::SendMessage {
            workspace_id,
            chat_session_id,
            prompt,
            options,
            attachments,
            from_agent,
            cli,
            queue_id,
        } => {
            turn::send_message(
                &w,
                workspace_id,
                chat_session_id,
                prompt,
                options,
                attachments,
                from_agent,
                cli,
                queue_id,
            )
            .await
        }
        Command::ResetSession(id) => {
            if let Err(e) = turn::reset_session(&w, id).await {
                w.emitter.toast(
                    ToastKind::Error,
                    format!("Could not reset agent session: {e}"),
                );
            }
        }
        Command::StopTurn {
            chat_session_id,
            from_agent,
        } => turn::stop(&w, chat_session_id, from_agent).await,
        Command::Attachment(req) => attachments::act(&w, req).await,
        #[cfg(claudette_image_bridge)]
        Command::PasteAttachment {
            chat_session_id,
            revision,
        } => attachments::paste::attach(&w, chat_session_id, revision).await,
        Command::Steer {
            chat_session_id,
            id,
            request,
        } => {
            let result = steer::steer_with_checkpoint(&w, &chat_session_id, *request)
                .await
                .map(|_| ());
            w.emitter.emit(Event::Steered {
                chat_session_id,
                id,
                result,
            });
        }
        Command::Reply {
            chat_session_id,
            tool_use_id,
            reply,
        } => mcp_bridge::answer(&w, chat_session_id, tool_use_id, reply).await,
        Command::ClaudeRemote {
            chat,
            request,
            enable,
        } => turn::remote_control::set(&w, chat, request, enable).await,
        Command::LoadBackends { initial } => {
            if initial {
                voice::model::refresh(&w).await;
            }
            chat_ops::load_backend_list(&w).await;
            if initial && crate::os::background::enabled() {
                settings::agents::auto_detect::refresh(&w).await;
            }
        }
        Command::Slash(task) => chat_ops::slash::run(&w, task).await,
        Command::LoadSlashCommands {
            workspace_id,
            worktree,
        } => chat_ops::load_slash_commands(&w, workspace_id, worktree).await,
        Command::SessionDirs {
            chat_session_id,
            worktree,
            op,
        } => chat_ops::session_dirs(&w, chat_session_id, worktree, op).await,
        Command::StopChildRun { session, id } => {
            if let Err(error) = subagents::request_stop(&w, session.clone(), id).await {
                w.emitter.toast(
                    ToastKind::Error,
                    crate::i18n::tf("sidebar", "child_runs_stop_failed", &[("error", &error)]),
                );
                subagents::load(&w, session).await;
            }
        }
        Command::LoadTaskHistory {
            workspace_id,
            skip,
            asked,
        } => subagents::load_history(&w, workspace_id, skip, asked).await,
        // Only a paired chat asks; `remote::route` answers it.
        Command::MigrateRemoteChat { .. } => {}
        Command::LoadSubagents { chat_session_id } => {
            subagents::load(&w, chat_session_id).await;
        }
        Command::PickAttachments { chat_session_id } => {
            chat_ops::pick_attachments(&w, chat_session_id).await
        }
        Command::AttachPaths {
            chat_session_id,
            paths,
        } => chat_ops::attach_paths(&w, chat_session_id, paths).await,
        Command::RollbackTurn(req) => rollback::turn::dispatch(&w, req).await,
        Command::ForkWorkspace {
            workspace_id,
            chat_session_id,
            checkpoint_id,
        } => chat_ops::fork_workspace(&w, workspace_id, chat_session_id, checkpoint_id).await,
        Command::ReorderTerminalTabs {
            workspace_id,
            tab_ids,
        } => terminal::reorder(&w, workspace_id, tab_ids).await,
        Command::LoadTerminalTabs { workspace_id } => terminal::load_tabs(&w, workspace_id).await,
        Command::StopBackgroundTask {
            chat_session_id,
            task_id,
        } => {
            if let Err(e) = background_tasks::stop(&w, chat_session_id, task_id, true).await {
                w.emitter.toast(ToastKind::Error, e);
            }
        }
        Command::StopAgents {
            chat_session_id,
            task_ids,
        } => background_tasks::stop_agents(&w, chat_session_id, task_ids).await,
        Command::OpenTranscript {
            workspace_id,
            chat_session_id,
        } => terminal::open_transcript(&w, workspace_id, chat_session_id).await,
        Command::CreateTerminalTab { workspace_id } => terminal::create_tab(&w, workspace_id).await,
        Command::DeleteTerminalTab {
            workspace_id,
            tab_id,
        } => terminal::delete_tab(&w, workspace_id, tab_id).await,
        Command::LoadPinnedPrompts { repo_id } => chrome::load_pinned_prompts(&w, repo_id).await,
        Command::ResolveBaseBranch { repo_id } => chrome::resolve_base_branch(&w, repo_id).await,
        Command::Factory(cmd) => factory::dispatch(&w, cmd).await,
        Command::Documents(cmd) => documents::dispatch(&w, cmd).await,
        Command::DeleteSetting { key } => data::delete_setting(&w, key).await,
        Command::Scheduler(cmd) => scheduler::dispatch(&w, cmd).await,
        Command::Settings(cmd) => settings::dispatch(&w, cmd).await,
        Command::Metrics(cmd) => metric_detail::dispatch(&w, cmd).await,
        Command::Cleanup(cmd) => cleanup::dispatch(&w, cmd).await,
        Command::Lifecycle(cmd) => lifecycle::dispatch(&w, cmd).await,
        Command::Repo(cmd) => repo_ops::dispatch(&w, cmd).await,
        Command::Guard(cmd) => guards::dispatch(&w, cmd).await,
        Command::ApproveSetup(review, remember) => setup::approve(&w, *review, remember).await,
        Command::Scm(cmd) => scm::dispatch(&w, cmd).await,
        Command::Review(cmd) => review::dispatch(&w, cmd).await,
        Command::Trust(cmd) => code_trust::dispatch(&w, cmd).await,
        Command::Remote(cmd) => remote::dispatch(&w, cmd).await,
        Command::Voice(cmd) => voice::dispatch(&w, cmd).await,
        Command::Updater(cmd) => updater::dispatch(&w, cmd).await,
    }
}

/// Run a closure against a fresh DB connection on the blocking pool.
pub(crate) async fn with_db<T, F>(w: &Worker, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&claudette::db::Database) -> Result<T, String> + Send + 'static,
{
    let path = w.db_path.clone();
    blocking(move || {
        let db = claudette::db::Database::open(&path).map_err(|e| e.to_string())?;
        f(&db)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `tokio::task::spawn_blocking`, with the closure boxed onto one shared
/// blocking task and its result sent back on a oneshot. Each caller costs a
/// box and a channel instead of its own copy of tokio's blocking-task
/// machinery (2-8 KB of release code apiece). Like `spawn_blocking`, the job
/// starts now, whether or not the receiver is awaited; a job that panics
/// drops its sender, so the receiver resolves to an error.
pub(crate) fn blocking<T, F>(f: F) -> tokio::sync::oneshot::Receiver<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    spawn_blocking_job(Box::new(move || {
        let _ = tx.send(f());
    }));
    rx
}

fn spawn_blocking_job(job: Box<dyn FnOnce() + Send>) {
    drop(tokio::task::spawn_blocking(job));
}

/// A detached task, boxed so every caller shares one copy of tokio's task
/// machinery instead of instantiating it per future type.
pub(crate) type BoxTask = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// `tokio::spawn` for fire-and-forget work (see [`BoxTask`]).
pub(crate) fn spawn_detached(fut: impl std::future::Future<Output = ()> + Send + 'static) {
    spawn_task(Box::pin(fut));
}

fn spawn_task(fut: BoxTask) {
    drop(tokio::spawn(fut));
}
