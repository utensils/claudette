//! UI-thread state and the
//! reducer that folds backend events into it.
//!
//! UI-only state (collapsed groups, panel widths, selection) is never
//! persisted, matching the root `AGENTS.md` contract.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use claudette::model::diff::{DiffFile, StagedDiffFiles};
use claudette::model::{
    AgentStatus, ChatMessage, ChatSession, CompletedTurnData, ConversationCheckpoint,
    DashboardMetrics, Repository, Workspace, WorkspaceStatus,
};

use crate::backend::{
    Command, Diagnostics, Event, GitOp, Layer, PrSummary, ToastKind, TurnOptions, TurnUpdate,
};
use crate::ui::agent_status::AgentState;
use crate::ui::toast::Toasts;
use crate::views::diff_viewer::DiffPane;

pub use crate::file_tree::DirNode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Dashboard,
    Workspace,
    Settings,
    /// A repository's factories (`factory.portfolio_repo`).
    Portfolio,
    /// The Documents library and Decisions (`docs`).
    Documents,
    /// Loops & Schedules (`views::scheduler`).
    Scheduler,
    /// The foreground Usage modal (`views::usage`).
    Usage,
    /// A repository's Issues / PRs (`views::scm_view`).
    ScmLists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightTab {
    Files,
    Changes,
    Agents,
}

/// What the center pane of a workspace shows.
#[derive(Debug, Clone)]
pub enum Pane {
    Chat,
    /// A file tab; its buffer lives in `AppState::docs`.
    File {
        path: String,
    },
    Diff(Box<DiffPane>),
    /// A checkpoint's "changes since" summary (`views::checkpoint_view`).
    Checkpoint(Box<CheckpointPane>),
    /// The workspace's active terminal tab (`crate::terminal`).
    Terminal,
}

#[derive(Debug, Clone, Default)]
pub struct Transcript {
    pub history: crate::chat_state::history::History,
    pub messages: Vec<ChatMessage>,
    pub(crate) local: Vec<crate::state_send::slash::Reply>,
    pub turns: Vec<CompletedTurnData>,
    pub gallery: crate::chat_state::gallery::Gallery,
    pub loading: bool,
    pub loaded: bool,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: String,
    pub result: Option<String>,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LiveSegment {
    /// A follow-up delivered *within* the live turn, after its earlier output.
    Steering {
        id: String,
        text: String,
    },
    Text(String),
    Thinking(String),
    /// A system row the turn wrote (compaction).
    Note(String),
    Tool(ToolCall),
}

/// An in-flight (or just-failed) agent turn for one chat session.
#[derive(Debug, Clone)]
pub struct LiveTurn {
    pub workspace_id: String,
    pub started: Instant,
    pub pid: Option<u32>,
    pub turn_id: Option<u64>,
    pub segments: Vec<LiveSegment>,
    pub(crate) pending_send: Option<Box<crate::state_send::PendingSend>>,
    has_text_delta: bool,
    pub stopping: bool,
    /// The harness is compacting the context.
    pub compacting: bool,
}

impl LiveTurn {
    pub fn new(workspace_id: String) -> Self {
        Self {
            workspace_id,
            started: Instant::now(),
            pid: None,
            turn_id: None,
            segments: Vec::new(),
            pending_send: None,
            has_text_delta: false,
            stopping: false,
            compacting: false,
        }
    }

    // Some providers publish only complete assistant messages before
    // blocking on approval. Display those immediately, once per message.
    fn persisted_text(&mut self, content: &str) {
        if !std::mem::take(&mut self.has_text_delta) && !content.is_empty() {
            self.segments.push(LiveSegment::Text(content.to_owned()));
        }
    }

    fn push_text(&mut self, delta: &str, thinking: bool) {
        if !thinking && !std::mem::replace(&mut self.has_text_delta, true) {
            self.segments.push(LiveSegment::Text(delta.to_owned()));
            return;
        }
        match (self.segments.last_mut(), thinking) {
            (Some(LiveSegment::Text(s)), false) | (Some(LiveSegment::Thinking(s)), true) => {
                s.push_str(delta)
            }
            _ => self.segments.push(if thinking {
                LiveSegment::Thinking(delta.to_string())
            } else {
                LiveSegment::Text(delta.to_string())
            }),
        }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut ToolCall> {
        self.segments.iter_mut().rev().find_map(|s| match s {
            LiveSegment::Tool(t) if t.id == id => Some(t),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct FileList {
    /// `None` while the listing is loading.
    pub files: Option<Result<std::sync::Arc<crate::file_links::Index>, String>>,
    pub tree: DirNode,
    pub badges: crate::file_tree::Badges,
    pub pending: Option<Instant>,
    pub refreshed: Option<Instant>,
    pub refresh_error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub loading: bool,
    pub refreshed: Option<Instant>,
    pub merge_base: Option<String>,
    pub files: Option<Result<Vec<DiffFile>, String>>,
    /// Staged / unstaged / untracked / committed groups (`None`: flat list).
    pub staged: Option<StagedDiffFiles>,
    pub history: Option<std::sync::Arc<crate::backend::History>>,
    /// Per-tab revision overrides are transient. The shared v1 layout keeps
    /// only the committed layer and path.
    pub commit_tabs: HashMap<String, (String, DiffFile)>,
    pub tab_status: HashMap<String, claudette::model::diff::GitStatusEntry>,
    /// Recent conversation checkpoints (`None`: not loaded yet).
    pub checkpoints: Option<Result<Vec<ConversationCheckpoint>, String>>,
    /// The chat session `checkpoints` is scoped to (reloaded on a switch).
    pub checkpoints_scope: Option<String>,
    pub checkpoints_open: bool,
    /// A stage/unstage/discard is running (rows disable their actions).
    pub git_busy: bool,
}

#[derive(Debug, Clone)]
pub struct CheckpointPane {
    pub id: String,
    /// The session it was taken in (empty: a legacy checkpoint).
    pub chat_session_id: String,
    pub turn: i32,
    pub created_at: String,
    pub summary: Option<Result<Vec<DiffFile>, String>>,
}

#[derive(Debug, Clone, Default)]
pub struct Composer {
    pub text: String,
    pub options: TurnOptions,
    /// True once the user explicitly changed composer options in this session,
    /// so late hydration won't overwrite their selection.
    pub dirty_options: bool,
    /// Files going out with the next send.
    pub attachments: Vec<crate::backend::ComposerAttachment>,
    /// Large pastes collapsed into `[Pasted text #n +N lines]` tokens.
    pub pasted: Vec<crate::chat_state::PastedBlock>,
    pub next_paste_id: u32,
    /// Follow-ups typed while a turn runs.
    pub queue: crate::chat_state::PromptQueue,
    pub slash: crate::ui::slash::Picker,
    pub input: crate::chat_state::input::Input,
}

#[derive(Debug, Clone, Default)]
pub struct PaletteState {
    pub query: String,
    pub selected: usize,
    pub just_opened: bool,
    /// Standalone workspace search shares the command overlay lifecycle.
    pub workspace_search: bool,
    /// Only the highlighted row is previewed. Closing the palette drops it.
    pub preview_theme: Option<String>,
    /// The command palette's page (main list or a sub-menu).
    pub mode: crate::views::palette::Mode,
}

#[derive(Debug, Clone, Default)]
pub struct NewWorkspaceState {
    pub scm: Option<Box<crate::scm_state::StartRequest>>,
    /// A review that waits for the repository's required inputs.
    pub review: Option<Box<crate::backend::review::ReviewRequest>>,
    pub pr_head: Option<String>,
    pub quick: bool,
    pub attempted: bool,
    pub inputs: HashMap<String, String>,
    pub started: Option<Instant>,
    pub repo_id: Option<String>,
    pub name: String,
    pub submitting: bool,
    pub just_opened: bool,
}

/// UI intents produced while drawing; applied after the frame.
#[derive(Debug, Clone)]
pub enum Action {
    Explorer(crate::explorer::Intent),
    OpenDashboard,
    OpenSettings,
    SelectWorkspace(String),
    SelectSession {
        workspace_id: String,
        chat_session_id: String,
    },
    NewSession(String),
    CloseTabs(crate::workspace_tabs::CloseTabs),
    CloseSession {
        workspace_id: String,
        chat_session_id: String,
    },
    LoadOlder {
        chat_session_id: String,
        before: String,
    },
    Send {
        workspace_id: String,
        chat_session_id: String,
    },
    ResetSession(String),
    ClearConversation(crate::backend::rollback::ClearRequest),
    Stop(String),
    OpenFile {
        workspace_id: String,
        path: String,
    },
    /// Open a file tab at a one-based source location.
    OpenFileAt {
        workspace_id: String,
        path: String,
        jump: crate::editor::Jump,
    },
    /// The button is down on a row that opens this diff.
    PressDiff {
        workspace_id: String,
        file: DiffFile,
        layer: Option<Layer>,
    },
    OpenDiff {
        workspace_id: String,
        file: DiffFile,
        /// Which git layer's diff (`None`: merge base → worktree).
        layer: Option<Layer>,
    },
    /// Stage / unstage / discard one file (discard asks first).
    GitFileOp {
        workspace_id: String,
        path: String,
        op: GitOp,
        confirmed: bool,
    },
    GitGroup {
        workspace_id: String,
        paths: Vec<String>,
        op: GitOp,
        confirmed: bool,
    },
    OpenCommit {
        workspace_id: String,
        file: DiffFile,
        hash: String,
    },
    /// Load the Changes tab's checkpoint list.
    LoadCheckpoints(String),
    /// Show a checkpoint's "changes since" summary in the center pane.
    OpenCheckpoint {
        workspace_id: String,
        checkpoint: ConversationCheckpoint,
    },
    /// Open one file of a checkpoint summary in the diff viewer.
    OpenCheckpointDiff {
        workspace_id: String,
        checkpoint_id: String,
        turn: i32,
        file: DiffFile,
    },
    /// Restore the worktree's files to a checkpoint (asks first); with
    /// `chat_session_id`, roll that session's chat back too.
    RestoreCheckpoint {
        workspace_id: String,
        checkpoint_id: String,
        turn: i32,
        chat_session_id: Option<String>,
        confirmed: bool,
    },
    /// Close a file tab even with unsaved edits (after the prompt).
    DiscardFileTab {
        workspace_id: String,
        path: String,
    },
    ClosePane(String),
    RestoreWorkspace(String),
    ShowNewWorkspace(Option<String>),
    CreateWorkspace {
        repo_id: String,
        name: String,
        input_values: Option<HashMap<String, String>>,
    },
    ToggleLeft,
    ToggleRight,
    OpenPalette,
    OpenWorkspaceFinder,
    OpenFinder,
    SetTheme(String),
    SetThemeMode(crate::theme::ThemeMode),
    /// Settings → Appearance: write a theme into the dark or light slot.
    SetThemeSlot {
        dark: bool,
        id: String,
    },
    SetUiFontSize(f32),
    OpenPath(String),
    OpenLocalFile(crate::file_links::ExternalFile),
    OpenUrl(String),
    /// A review whose required inputs were just filled in.
    StartReview(Box<crate::backend::review::ReviewRequest>),
    Copy(String),
    Terminal(crate::terminal::TermAction),
    /// Close a file tab in the workspace tab strip (`F1`).
    CloseFileTab {
        workspace_id: String,
        path: String,
    },
    /// Insert a pinned prompt into the composer (or send it, per its row).
    UsePinnedPrompt {
        workspace_id: String,
        chat_session_id: String,
        prompt: claudette::model::PinnedPrompt,
    },
    /// Answer an interactive card.
    Reply {
        chat_session_id: String,
        tool_use_id: String,
        reply: crate::backend::Reply,
    },
    /// Open the session a pending prompt belongs to.
    JumpToPrompt {
        workspace_id: String,
        chat_session_id: String,
    },
    /// Fork the workspace at a chat session's (or workspace's) latest turn.
    Fork {
        workspace_id: String,
        chat_session_id: Option<String>,
    },
    /// Steer the current turn, falling back to the queue on other providers.
    Steer {
        workspace_id: String,
        chat_session_id: String,
    },
    /// Queued-prompt strip: send now / edit / remove.
    QueueSendNow {
        chat_session_id: String,
        id: u64,
    },
    QueueResume(String),
    PickAttachments(String),
    RemoveAttachment {
        chat_session_id: String,
        index: usize,
    },
    RemoveSessionDir {
        chat_session_id: String,
        path: String,
    },
    /// Software Factory navigation and owner actions (`factory_state`).
    Factory(crate::factory_state::FactoryAction),
    /// Documents library, Decisions, readers and composer pills (`documents_state`).
    Documents(crate::documents_state::DocsAction),
    /// Write one `app_settings` key (and the local copy in `AppState::settings`).
    SetSetting {
        key: String,
        value: String,
    },
    /// Settings navigation, search and section actions (`views::settings`).
    Settings(crate::views::settings::SettingsAction),
    /// Loops & Schedules (`scheduler_state`).
    Scheduler(crate::scheduler_state::SchedAction),
    /// Open the full Usage panel.
    OpenUsage,
    /// Open a dashboard metric's detail modal.
    OpenMetric(crate::views::metrics_modal::MetricKind),
    /// Sidebar workspace lifecycle (`workspace_ops`).
    Workspace(crate::workspace_ops::WsAction),
    /// Native OS services: shortcuts modal, quit, logs, URLs (`os`).
    Os(crate::os::OsAction),
    /// Add / remove repositories, import worktrees (`repo_ops`).
    Repo(crate::repo_ops::RepoAction),
    /// Save-conflict and archive-script answers (`guards`).
    Guard(crate::guards::GuardAction),
    /// PR banner actions and the Issues / PRs view (`scm_state`).
    Scm(crate::scm_state::ScmAction),
    /// Remote / Share this machine modals (`views::remote`).
    Remote(crate::views::remote::RemoteAction),
    Voice(crate::backend::voice::VoiceAction),
    Updater(crate::backend::updater::UpdaterAction),
}

/// The dashboard's default range (30 days).
pub const DEFAULT_METRICS_RANGE: claudette::metrics::MetricsRange =
    claudette::metrics::MetricsRange::ThirtyDays;

pub struct AppState {
    pub hydrated: bool,
    pub hydrate_error: Option<String>,
    pub repos: Vec<Repository>,
    pub workspaces: Vec<Workspace>,
    pub last_messages: HashMap<String, ChatMessage>,
    pub pr: HashMap<String, PrSummary>,
    pub metrics: Option<DashboardMetrics>,
    pub diagnostics: Diagnostics,
    pub settings: HashMap<String, String>,

    pub view: View,
    pub selected_workspace: Option<String>,
    pub collapsed_repos: HashSet<String>,
    pub archived_open: bool,
    pub metrics_range: claudette::metrics::MetricsRange,
    /// A range switch is waiting for its metrics (tiles show "—").
    pub metrics_pending: bool,
    /// Dashboard plan-usage strip readings.
    pub usage: crate::backend::usage::UsageState,
    pub workspace_totals: crate::views::chat::HeaderTotals,
    /// Dashboard search, status filter, grouping and folded groups.
    pub dashboard: crate::views::dashboard::model::DashboardUi,
    pub sidebar: crate::views::sidebar::Sidebar,
    pub filter_open: bool,
    pub filter: String,

    pub prefetch: crate::prefetch::Prefetch,
    /// Git was asked for the remotes and base branches that were missing.
    pub repo_defaults_known: bool,
    pub diff_ahead: Option<crate::diff_ahead::Ahead>,
    pub sessions: HashMap<String, Vec<ChatSession>>,
    /// An entry, even an empty one, identifies a loaded empty chat list.
    pub recent_sessions: HashMap<String, Vec<ChatSession>>,
    pub opening_session: Option<(String, String)>,
    pub active_session: HashMap<String, String>,
    pub transcripts: HashMap<String, Transcript>,
    pub live: HashMap<String, LiveTurn>,
    pub composers: HashMap<String, Composer>,
    pub unseen_done: HashSet<String>,
    pub failed_turns: HashMap<String, String>,

    pub panes: HashMap<String, Pane>,
    pub file_lists: HashMap<String, FileList>,
    pub changes: HashMap<String, Changes>,
    /// Expanded file-tree directories per workspace.
    pub expanded_dirs: HashMap<String, HashSet<String>>,
    /// File-tree selection per workspace.
    pub selected_file: HashMap<String, String>,
    /// `Filter files…` query per workspace.
    pub file_filter: HashMap<String, String>,
    pub explorer: crate::explorer::Explorer,
    /// Open file tabs per workspace, in strip order.
    pub file_tabs: HashMap<String, Vec<String>>,
    pub tabs: HashMap<String, crate::workspace_tabs::Tabs>,
    /// Repo id → base branch for the header breadcrumb (`› main`).
    pub base_branches: HashMap<String, String>,
    /// Repo id → composer pinned prompts (`None` key: not loaded yet).
    pub pinned_prompts: HashMap<String, Vec<claudette::model::PinnedPrompt>>,
    /// Sidebar widths in CSS px (= egui points), from `view:state`.
    pub sidebar_width: f32,
    pub right_sidebar_width: f32,
    /// The chat editor's height as dragged, from `view:state`.
    pub composer_height: f32,
    /// Set when hydration changes the widths: the panels take them next frame.
    pub widths_dirty: bool,
    /// Editor View-menu prefs (`editor_word_wrap`, `editor_line_numbers`,
    /// `editor_minimap_enabled`, `editor_git_gutter_base`, `editor_font_zoom`).
    pub editor_prefs: crate::editor::EditorPrefs,
    /// Open editor buffers by `(workspace_id, path)`.
    pub docs: HashMap<crate::editor::DocKey, crate::editor::Doc>,
    /// The language servers behind the editor.
    pub language: crate::editor::intel::Language,
    /// The code editor had keyboard focus this frame.
    pub editor_focused: bool,
    /// Diff viewer layout (UI state, not persisted).
    pub diff_mode: crate::views::diff_model::Mode,
    /// Monotonic id for diff requests, so stale results are dropped.
    pub next_request: u64,
    /// A pending confirmation dialog.
    pub confirm: Option<crate::ui::modal::Confirm>,
    pub missing_cli: crate::views::missing_cli::State,

    pub left_open: bool,
    pub right_open: bool,
    /// The panels, selection and splits last written to `view:state`.
    pub saved_layout: Option<crate::view_state::saved::Saved>,
    pub right_tab: RightTab,
    pub tasks: crate::tasks::TaskUi,

    pub palette: Option<PaletteState>,
    pub finder: Option<PaletteState>,
    pub new_workspace: Option<NewWorkspaceState>,
    pub toasts: Toasts,
    pub actions: Vec<Action>,
    pub outbox: Vec<Command>,
    /// Live terminals; kept across view switches so PTYs stay alive.
    pub terminals: crate::terminal::Terminals,
    /// Pending prompts, subagents, processes, backends, slash commands.
    pub agents: crate::chat_state::AgentUi,
    /// Factories: memberships, snapshots, tabs, drawer, setup sheet.
    pub factory: crate::factory_state::FactoryUi,
    /// Documents: library, Decisions, readers, composer pills.
    pub documents: crate::documents_state::DocsUi,
    /// Settings page: section, search, section-local state.
    pub settings_ui: crate::views::settings::SettingsUi,
    /// Loops & Schedules page.
    pub scheduler: crate::scheduler_state::SchedulerUi,
    pub scm: crate::scm_state::ScmState,
    /// Pull request reviews and untrusted workspaces.
    pub reviews: crate::review_state::ReviewState,
    pub project_page: crate::views::project::ProjectUi,
    /// The open dashboard metric modal.
    pub metric_modal: Option<crate::views::metrics_modal::MetricModal>,
    /// Workspace rename / delete dialogs.
    pub cleanup: Option<Box<crate::cleanup::State>>,
    pub ws_ops: crate::workspace_ops::WsOpsUi,
    /// Live keymap, shortcuts modal, tray / IPC status (`os`).
    pub os: crate::os::OsUi,
    /// Add repository / import worktrees dialogs (`repo_ops`).
    pub repo_ops: crate::repo_ops::RepoOpsUi,
    /// Quit, save-conflict, delete and archive guards (`guards`).
    pub guards: crate::guards::GuardsUi,
    pub environment: crate::env_state::State,
    pub setup: crate::setup_state::SetupState,
    pub remote: crate::views::remote::RemoteUi,
    /// Paired machines' repositories and workspaces.
    pub remotes: crate::remote_state::Remotes,
    pub voice: crate::backend::voice::VoiceUi,
    pub updater: crate::backend::updater::UpdaterUi,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            hydrated: false,
            hydrate_error: None,
            repos: Vec::new(),
            workspaces: Vec::new(),
            last_messages: HashMap::new(),
            pr: HashMap::new(),
            metrics: None,
            diagnostics: Diagnostics::default(),
            settings: HashMap::new(),
            view: View::Dashboard,
            selected_workspace: None,
            collapsed_repos: HashSet::new(),
            archived_open: false,
            metrics_range: DEFAULT_METRICS_RANGE,
            metrics_pending: false,
            workspace_totals: Default::default(),
            usage: Default::default(),
            dashboard: Default::default(),
            sidebar: Default::default(),
            filter_open: false,
            filter: String::new(),
            prefetch: Default::default(),
            repo_defaults_known: false,
            diff_ahead: None,
            sessions: HashMap::new(),
            recent_sessions: HashMap::new(),
            opening_session: None,
            active_session: HashMap::new(),
            transcripts: HashMap::new(),
            live: HashMap::new(),
            composers: HashMap::new(),
            unseen_done: HashSet::new(),
            failed_turns: HashMap::new(),
            panes: HashMap::new(),
            file_lists: HashMap::new(),
            changes: HashMap::new(),
            expanded_dirs: HashMap::new(),
            selected_file: HashMap::new(),
            file_filter: HashMap::new(),
            explorer: Default::default(),
            file_tabs: HashMap::new(),
            tabs: HashMap::new(),
            base_branches: HashMap::new(),
            pinned_prompts: HashMap::new(),
            sidebar_width: crate::view_state::SIDEBAR_DEFAULT,
            right_sidebar_width: crate::view_state::RIGHT_SIDEBAR_DEFAULT,
            composer_height: crate::view_state::COMPOSER_MIN,
            widths_dirty: false,
            editor_prefs: Default::default(),
            docs: HashMap::new(),
            language: Default::default(),
            editor_focused: false,
            diff_mode: crate::views::diff_model::Mode::Unified,
            next_request: 0,
            confirm: None,
            missing_cli: Default::default(),
            left_open: true,
            right_open: false,
            saved_layout: None,
            right_tab: RightTab::Files,
            tasks: Default::default(),
            palette: None,
            finder: None,
            new_workspace: None,
            toasts: Toasts::default(),
            actions: Vec::new(),
            outbox: Vec::new(),
            terminals: crate::terminal::Terminals::default(),
            agents: Default::default(),
            factory: Default::default(),
            documents: Default::default(),
            settings_ui: Default::default(),
            scheduler: Default::default(),
            scm: Default::default(),
            reviews: Default::default(),
            project_page: Default::default(),
            metric_modal: None,
            cleanup: None,
            ws_ops: Default::default(),
            os: Default::default(),
            repo_ops: Default::default(),
            guards: Default::default(),
            environment: Default::default(),
            setup: Default::default(),
            remote: Default::default(),
            remotes: Default::default(),
            voice: Default::default(),
            updater: Default::default(),
        }
    }
}

impl AppState {
    /// Usage overlays the current pane and must not change its selection.
    pub fn foreground_view(&self) -> View {
        if self.usage.open {
            View::Usage
        } else {
            self.view
        }
    }

    /// Write an app setting now: the local map (so the UI reflects it this
    /// frame) and the database.
    pub fn set_setting(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        self.settings.insert(key.to_string(), value.clone());
        self.send(Command::SaveSetting {
            key: key.to_string(),
            value,
        });
    }

    /// Delete an app setting (the "unset" / auto state).
    pub fn delete_setting(&mut self, key: &str) {
        self.settings.remove(key);
        self.send(Command::DeleteSetting {
            key: key.to_string(),
        });
    }

    pub fn act(&mut self, a: Action) {
        self.actions.push(a);
    }

    pub fn send(&mut self, c: Command) {
        if matches!(&c, Command::SaveSetting {key,..} if key == "view:state") {
            self.outbox
                .retain(|item| !matches!(item,Command::SaveSetting {key,..} if key=="view:state"));
        }
        self.outbox.push(c);
    }

    pub fn workspace(&self, id: &str) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.id == id)
            .or_else(|| self.remotes.workspace(id))
    }

    pub fn repo(&self, id: &str) -> Option<&Repository> {
        self.repos
            .iter()
            .find(|r| r.id == id)
            .or_else(|| self.remotes.repo(id))
    }

    pub fn selected(&self) -> Option<&Workspace> {
        self.selected_workspace
            .as_deref()
            .and_then(|id| self.workspace(id))
    }

    /// `selected`, unless a paired machine owns it: for whatever reads this
    /// machine's database, files or environment.
    pub fn selected_local(&self) -> Option<&Workspace> {
        self.selected()
            .filter(|w| !crate::backend::remote::ids::is_remote(&w.id))
    }

    pub fn active_workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.workspaces
            .iter()
            .filter(|w| w.status == WorkspaceStatus::Active)
    }

    pub fn archived_workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.workspaces
            .iter()
            .filter(|w| w.status == WorkspaceStatus::Archived)
    }

    pub fn active_session_id(&self, workspace_id: &str) -> Option<&str> {
        self.active_session.get(workspace_id).map(String::as_str)
    }

    pub fn session_running(&self, chat_session_id: &str) -> bool {
        self.live.contains_key(chat_session_id)
    }

    /// The pixel-glyph state for a workspace row or card.
    pub fn workspace_state(&self, ws: &Workspace) -> AgentState {
        let waiting = self
            .agents
            .prompts
            .values()
            .flatten()
            .filter(|p| p.workspace_id == ws.id);
        if let Some(a) = crate::chat_state::attention_of(waiting) {
            return a;
        }
        if self.live.values().any(|l| l.workspace_id == ws.id) {
            return AgentState::Running;
        }
        if ws.sleeping {
            return AgentState::Sleeping;
        }
        if self.unseen_done.contains(&ws.id) {
            return AgentState::Done;
        }
        match ws.agent_status {
            // A paired machine's chats may not be loaded here.
            AgentStatus::Running | AgentStatus::Compacting
                if crate::backend::remote::ids::is_remote(&ws.id) =>
            {
                AgentState::Running
            }
            AgentStatus::Running | AgentStatus::Compacting => AgentState::Idle,
            AgentStatus::Error(_) | AgentStatus::Stopped => AgentState::Stopped,
            _ => AgentState::Idle,
        }
    }

    pub fn session_state(&self, chat_session_id: &str) -> AgentState {
        if let Some(a) = self.agents.attention(chat_session_id) {
            a
        } else if self.session_running(chat_session_id) {
            AgentState::Running
        } else if self.failed_turns.contains_key(chat_session_id) {
            AgentState::Stopped
        } else {
            AgentState::Idle
        }
    }

    pub fn composer(&mut self, chat_session_id: &str) -> &mut Composer {
        let settings = &self.settings;
        self.composers
            .entry(chat_session_id.to_string())
            .or_insert_with(|| Composer {
                options: TurnOptions::for_composer(settings, chat_session_id),
                ..Composer::default()
            })
    }

    pub fn pane(&self, workspace_id: &str) -> &Pane {
        self.panes.get(workspace_id).unwrap_or(&Pane::Chat)
    }

    /// Kick off lazy loads for the selected workspace.
    pub fn ensure_workspace_loaded(&mut self, workspace_id: &str) {
        if !self.sessions.contains_key(workspace_id) {
            self.sessions.insert(workspace_id.to_string(), Vec::new());
            if !crate::prefetch::open(self, workspace_id) {
                self.send(Command::LoadSessions {
                    workspace_id: workspace_id.to_string(),
                });
            }
        }
        // A chat remembered from the last run waits for the list, which says
        // whether it still exists and which worktree it belongs to.
        if let Some(cs) = self.active_session.get(workspace_id).cloned()
            && self.sessions[workspace_id].iter().any(|c| c.id == cs)
        {
            self.ensure_transcript(&cs);
        }
        if self.is_archived(workspace_id) {
            self.ensure_repo_loaded(workspace_id);
            return;
        }
        if self.terminals.loaded.insert(workspace_id.to_string()) {
            self.send(Command::LoadTerminalTabs {
                workspace_id: workspace_id.to_string(),
            });
        }
        self.ensure_repo_loaded(workspace_id);
        let worktree = self
            .workspace(workspace_id)
            .and_then(|w| w.worktree_path.clone());
        if let Some(worktree) = worktree {
            if !self.file_lists.contains_key(workspace_id) {
                crate::workspace_refresh::request_files(self, workspace_id, worktree);
            }
            if !self.changes.contains_key(workspace_id) {
                self.refresh_changes(workspace_id);
            }
            if !self.agents.slash.contains_key(workspace_id) {
                self.agents
                    .slash
                    .insert(workspace_id.to_string(), Vec::new());
                self.send(Command::LoadSlashCommands {
                    workspace_id: workspace_id.to_string(),
                    worktree: self
                        .workspace(workspace_id)
                        .and_then(|w| w.worktree_path.clone())
                        .unwrap_or_default(),
                });
            }
        }
    }

    /// Repo-scoped lookups for the workspace chrome, fetched once per repo.
    fn ensure_repo_loaded(&mut self, workspace_id: &str) {
        let Some(repo_id) = self
            .workspace(workspace_id)
            .map(|w| w.repository_id.clone())
        else {
            return;
        };
        if !self.pinned_prompts.contains_key(&repo_id) {
            self.pinned_prompts.insert(repo_id.clone(), Vec::new());
            self.send(Command::LoadPinnedPrompts {
                repo_id: repo_id.clone(),
            });
        }
        if !self.base_branches.contains_key(&repo_id) {
            // Placeholder until resolved, so the lookup runs once.
            self.base_branches.insert(repo_id.clone(), String::new());
            self.send(Command::ResolveBaseBranch { repo_id });
        }
    }

    /// Apply the hydrated `view:state` (the persisted layout).
    pub fn apply_view_state(&mut self) {
        let g = |k: &str| self.settings.get(k).map(String::as_str);
        let v = crate::view_state::parse(
            g("view:state"),
            g("view:sidebar_width"),
            g("view:right_sidebar_width"),
        );
        self.editor_prefs =
            crate::editor::EditorPrefs::from_settings(|k| self.settings.get(k).cloned());
        if let Some(w) = v.sidebar_width {
            self.sidebar_width = w;
        }
        if let Some(w) = v.right_sidebar_width {
            self.right_sidebar_width = w;
        }
        if let Some(h) = v.composer_height {
            self.composer_height = h;
        }
        self.widths_dirty = true;
        if let Some(open) = v.sidebar_visible {
            self.left_open = open;
        }
        if let Some(open) = v.right_sidebar_visible {
            self.right_open = open;
        }
        for (ws, tabs) in v.file_tabs {
            self.file_tabs.entry(ws).or_insert(tabs);
        }
        crate::workspace_tabs::restore(self);
        for (ws, dirs) in v.expanded_dirs {
            self.expanded_dirs.entry(ws).or_default().extend(dirs);
        }
        for (ws, p) in v.selected_path {
            self.selected_file.entry(ws).or_insert(p);
        }
        self.collapsed_repos.extend(v.collapsed_repos);
        self.sidebar.prefs = crate::views::sidebar::Preferences::restore(self);
    }

    /// Persist sidebar widths after a resize drag ends: rewrite the widths in
    /// `view:state` (keeping its other keys) plus the legacy keys.
    pub fn persist_widths(&mut self, left: f32, right: f32) {
        self.sidebar_width = left;
        self.right_sidebar_width = right;
        let updated = crate::view_state::with_widths(
            self.settings.get("view:state").map(String::as_str),
            left,
            right,
        );
        if let Some(json) = updated {
            self.settings.insert("view:state".into(), json.clone());
            self.send(Command::SaveSetting {
                key: "view:state".into(),
                value: json,
            });
        }
        for (k, v) in [
            ("view:sidebar_width", left),
            ("view:right_sidebar_width", right),
        ] {
            let v = format!("{}", v.round() as i64);
            self.settings.insert(k.into(), v.clone());
            self.send(Command::SaveSetting {
                key: k.into(),
                value: v,
            });
        }
    }

    /// Open `path` as a file tab (`F1`) and reveal it in the Files tree
    /// (`F3`): expand every ancestor directory and select the row.
    pub fn open_file_tab(&mut self, workspace_id: &str, path: &str) {
        let tabs = self.file_tabs.entry(workspace_id.to_string()).or_default();
        if !tabs.iter().any(|p| p == path) {
            tabs.push(path.to_string());
            crate::workspace_tabs::save(self, workspace_id);
        }
        self.expanded_dirs
            .entry(workspace_id.to_string())
            .or_default();
        if crate::explorer::follows(self) {
            crate::explorer::reveal(self, workspace_id, path);
        }
    }

    /// Close a file tab. When it was showing, the tab now at its index (else
    /// the last file tab) takes over; with no
    /// file tabs left the workspace falls back to its chat.
    pub fn close_file_tab(&mut self, workspace_id: &str, path: &str) {
        let key = crate::editor::key(workspace_id, path);
        if self.docs.get(&key).is_some_and(|d| d.is_dirty()) {
            self.confirm = Some(crate::ui::modal::Confirm {
                title: crate::i18n::t("modals", "discard_unsaved_title").into(),
                body: format!(
                    "{} {}",
                    crate::i18n::tf("modals", "discard_unsaved_message", &[("count", &1)]),
                    crate::i18n::t("modals", "discard_unsaved_irreversible"),
                ),
                confirm: crate::i18n::t("modals", "discard_unsaved_confirm").into(),
                danger: true,
                action: Action::DiscardFileTab {
                    workspace_id: workspace_id.to_string(),
                    path: path.to_string(),
                },
            });
            return;
        }
        self.docs.remove(&key);
        let mut neighbor = None;
        if let Some(tabs) = self.file_tabs.get_mut(workspace_id)
            && let Some(idx) = tabs.iter().position(|p| p == path)
        {
            tabs.remove(idx);
            neighbor = tabs.get(idx).or(tabs.last()).cloned();
            crate::workspace_tabs::forget(
                self,
                workspace_id,
                &crate::workspace_tabs::Tab::File { path: path.into() },
            );
        }
        if matches!(self.panes.get(workspace_id), Some(Pane::File { path: p }) if p == path) {
            match neighbor {
                Some(next) => self.act(Action::OpenFile {
                    workspace_id: workspace_id.to_string(),
                    path: next,
                }),
                None => {
                    self.panes.insert(workspace_id.to_string(), Pane::Chat);
                }
            }
        }
    }

    pub fn refresh_changes(&mut self, workspace_id: &str) {
        let entry = self.changes.entry(workspace_id.to_string()).or_default();
        entry.loading = true;
        let history = entry.history.clone();
        self.send(Command::LoadChanges {
            history,
            workspace_id: workspace_id.to_string(),
        });
    }

    pub fn ensure_transcript(&mut self, chat_session_id: &str) {
        let read = crate::prefetch::reads(self, chat_session_id);
        let t = self
            .transcripts
            .entry(chat_session_id.to_string())
            .or_default();
        if !t.loaded && !t.loading {
            t.loading = true;
            if !read {
                self.outbox.push(Command::LoadMessages {
                    chat_session_id: chat_session_id.to_string(),
                    before_message_id: None,
                });
            }
            self.outbox.push(Command::LoadSubagents {
                chat_session_id: chat_session_id.to_string(),
            });
            let worktree = self
                .workspace_of_session(chat_session_id)
                .and_then(|w| w.worktree_path.clone());
            if let Some(worktree) = worktree {
                self.outbox.push(Command::SessionDirs {
                    chat_session_id: chat_session_id.to_string(),
                    worktree,
                    op: crate::backend::DirOp::Load,
                });
            }
        }
    }

    pub fn workspace_of_session(&self, chat_session_id: &str) -> Option<&Workspace> {
        let ws = self
            .sessions
            .iter()
            .find(|(_, list)| list.iter().any(|c| c.id == chat_session_id))
            .map(|(ws, _)| ws.clone())?;
        self.workspace(&ws)
    }

    /// Fold one backend event into state.
    pub fn apply_event(&mut self, event: Event) {
        let Some(event) = crate::prefetch::intercept(self, event) else {
            return;
        };
        let Some(event) = crate::diff_ahead::intercept(self, event) else {
            return;
        };
        match event {
            Event::Environment(message) => crate::env_state::apply(self, *message),
            Event::Hydrated(h) => {
                let initial = !self.hydrated;
                self.hydrated = true;
                self.repos = h.repositories;
                self.workspaces = h.workspaces;
                self.last_messages = h
                    .last_messages
                    .into_iter()
                    .map(|m| (m.workspace_id.clone(), m))
                    .collect();
                self.pr = h.scm_pr;
                self.scm.links.clear();
                for link in h.scm_links {
                    self.scm
                        .links
                        .entry(link.repo_id.clone())
                        .or_default()
                        .push(link);
                }
                self.settings = h.settings;
                self.metrics = h.metrics;
                for (cs, c) in &mut self.composers {
                    if !c.dirty_options {
                        c.options = TurnOptions::for_composer(&self.settings, cs);
                    }
                }
                self.apply_view_state();
                if initial {
                    crate::view_state::saved::reopen(self);
                }
                self.send(Command::LoadBackends { initial });
                self.send(Command::Factory(
                    crate::backend::factory::FactoryCmd::LoadMemberships,
                ));
            }
            Event::RepoDefaults(found) => {
                self.repo_defaults_known = true;
                for f in found {
                    if let Some(r) = self.repos.iter_mut().find(|r| r.id == f.repo_id) {
                        r.default_remote = r.default_remote.take().or(f.remote);
                        r.base_branch = r.base_branch.take().or(f.branch);
                    }
                }
            }
            Event::HydrateFailed(e) => {
                self.hydrated = true;
                self.hydrate_error = Some(e.clone());
                self.toasts
                    .push(ToastKind::Error, format!("Failed to load data: {e}"));
            }
            Event::BranchResolved {
                workspace_id,
                branch,
            } => crate::scm_state::branches::resolved(self, workspace_id, branch),
            Event::Diagnostics(d) => self.diagnostics = d,
            Event::Grammars(catalog) => catalog.apply(self),
            Event::Metrics(m) => {
                self.metrics = Some(*m);
                self.metrics_pending = false;
            }
            Event::SessionUsage { serial, snapshot } => self.usage.session.accept(serial, snapshot),
            Event::UsageProviders(p) => self.usage.providers = p,
            Event::Usage { provider, usage } => self.usage.apply(provider, usage),
            Event::SessionListFailed(ws) => {
                // Stop the initial spinner. A revisit can retry the read.
                if self.sessions.get(&ws).is_some_and(Vec::is_empty) {
                    self.sessions.remove(&ws);
                    self.recent_sessions.insert(ws, Vec::new());
                }
            }
            Event::Sessions {
                workspace_id,
                sessions,
                recent,
            } => {
                let active = crate::prefetch::shown(self, &workspace_id, &sessions);
                self.sessions.insert(workspace_id.clone(), sessions);
                if let Some(id) = active {
                    self.recent_sessions.remove(&workspace_id);
                    self.active_session.insert(workspace_id, id.clone());
                    self.ensure_transcript(&id);
                } else {
                    self.active_session.remove(&workspace_id);
                    self.recent_sessions.insert(workspace_id, recent);
                }
            }
            Event::AgentConclusion(card) => {
                if let Some(t) = self.transcripts.get_mut(&card.chat_session_id) {
                    t.gallery.present(*card);
                }
            }
            Event::Messages {
                chat_session_id,
                conclusions,
                messages,
                attachments,
                turns,
                checkpoints,
                prepended,
                has_more,
            } => {
                if !prepended
                    && !self.agents.context_tokens.contains_key(&chat_session_id)
                    && self
                        .sessions
                        .values()
                        .flatten()
                        .any(|chat| chat.id == chat_session_id && chat.turn_count > 0)
                    && let Some(usage) =
                        crate::backend::turn::usage::Context::from_history(&messages)
                {
                    self.agents
                        .context_tokens
                        .insert(chat_session_id.clone(), usage);
                }
                if !prepended {
                    self.agents.restore_cards(&chat_session_id, &turns);
                }
                let t = self.transcripts.entry(chat_session_id).or_default();
                t.loading = false;
                t.loaded = true;
                t.has_more = has_more;
                if prepended {
                    let mut older = messages;
                    older.append(&mut t.messages);
                    t.messages = older;
                } else {
                    t.messages = messages;
                    t.turns = turns;
                }
                t.history.page(&t.messages, has_more, checkpoints);
                t.gallery
                    .page(&t.messages, attachments, conclusions, prepended);
            }
            Event::MessagesFailed {
                chat_session_id,
                error,
            } => {
                // Opening the chat again tries again.
                if let Some(t) = self.transcripts.get_mut(&chat_session_id) {
                    t.loading = false;
                }
                self.toasts.push(
                    ToastKind::Error,
                    format!("Failed to load messages: {error}"),
                );
            }
            Event::ConfigureSession {
                chat_session_id,
                launch,
            } => crate::chat_state::launch::configure(self, &chat_session_id, *launch),
            Event::SessionOpened {
                workspace_id,
                chat_session_id,
                result,
            } => crate::chat_state::launch::opened(self, workspace_id, chat_session_id, result),
            Event::SessionInvocation {
                workspace_id,
                chat_session_id,
                line,
            } => {
                if let Some(session) = self
                    .sessions
                    .get_mut(&workspace_id)
                    .and_then(|rows| rows.iter_mut().find(|s| s.id == chat_session_id))
                {
                    session.cli_invocation.get_or_insert(line);
                }
            }
            Event::SessionCreated(session) => {
                let ws = session.workspace_id.clone();
                self.recent_sessions.remove(&ws);
                let id = session.id.clone();
                let list = self.sessions.entry(ws.clone()).or_default();
                list.retain(|s| s.id != id);
                list.push(session);
                self.active_session.insert(ws.clone(), id.clone());
                self.transcripts.insert(
                    id,
                    Transcript {
                        loaded: true,
                        ..Transcript::default()
                    },
                );
                self.panes.insert(ws, Pane::Chat);
            }
            Event::SessionArchived {
                workspace_id,
                chat_session_id,
                replacement,
            } => {
                self.setup.remove_session(&chat_session_id);
                self.agents.remote_controls.remove(&chat_session_id);
                crate::workspace_tabs::forget(
                    self,
                    &workspace_id,
                    &crate::workspace_tabs::Tab::Session {
                        session_id: chat_session_id.clone(),
                    },
                );
                let list = self.sessions.entry(workspace_id.clone()).or_default();
                let closed = list.iter().position(|s| s.id == chat_session_id);
                list.retain(|s| s.id != chat_session_id);
                if let Some(r) = replacement
                    && !list.iter().any(|s| s.id == r.id)
                {
                    list.push(r);
                }
                if list.is_empty() {
                    self.active_session.remove(&workspace_id);
                    self.recent_sessions.remove(&workspace_id);
                    self.send(Command::LoadSessions { workspace_id });
                } else if self.active_session.get(&workspace_id) == Some(&chat_session_id) {
                    // The tab to the left, else the one that took its place.
                    let index = closed.unwrap_or(0).saturating_sub(1);
                    let next = list[index.min(list.len() - 1)].id.clone();
                    self.active_session.insert(workspace_id, next.clone());
                    self.ensure_transcript(&next);
                }
            }
            Event::TurnRolledBack { req, result } => {
                crate::chat_state::history::complete(self, req, result)
            }
            Event::Forked { source, result } => {
                crate::chat_state::history::forked(self, &source, result)
            }
            Event::WorkspaceCreated {
                workspace,
                default_session_id,
                name_message,
            } => {
                let id = workspace.id.clone();
                let created_at = workspace.created_at.clone();
                let tr = self
                    .transcripts
                    .entry(default_session_id.clone())
                    .or_default();
                tr.loaded = true;
                if let Some(note) = name_message {
                    tr.add_local_note(note);
                }
                self.workspaces.push(*workspace);
                self.sessions.insert(
                    id.clone(),
                    vec![claudette::model::ChatSession {
                        id: default_session_id.clone(),
                        workspace_id: id.clone(),
                        session_id: None,
                        name: "New chat".to_string(),
                        name_edited: false,
                        turn_count: 0,
                        sort_order: 0,
                        status: claudette::model::SessionStatus::Active,
                        created_at,
                        archived_at: None,
                        cli_invocation: None,
                        agent_status: claudette::model::AgentStatus::Idle,
                        needs_attention: false,
                        attention_kind: None,
                    }],
                );
                self.recent_sessions.insert(id.clone(), Vec::new());
                self.terminals.loaded.insert(id.clone());
                self.active_session.insert(id.clone(), default_session_id);
                self.select_workspace(&id);
            }
            Event::WorkspaceRestoreFailed(id) => self.restore_finished(&id),
            Event::WorkspaceRestored(ws) => {
                let id = ws.id.clone();
                self.restore_finished(&id);
                crate::views::chat::worktree_recovered(self, &id);
                if let Some(slot) = self.workspaces.iter_mut().find(|w| w.id == id) {
                    *slot = *ws;
                }
                self.file_lists.remove(&id);
                self.changes.remove(&id);
                if self.selected_workspace.as_deref() == Some(&id) {
                    self.ensure_workspace_loaded(&id);
                }
            }
            Event::FileOp(c) => crate::explorer::complete(self, c),
            Event::FileList {
                workspace_id,
                started,
                files,
            } => {
                crate::workspace_refresh::apply_files(self, &workspace_id, started, files);
            }
            Event::Changes {
                workspace_id,
                result,
            } => {
                let c = self.changes.entry(workspace_id.clone()).or_default();
                c.loading = false;
                c.refreshed = Some(Instant::now());
                match result {
                    Ok(snap) => {
                        c.merge_base = Some(snap.merge_base);
                        let old = c.files.replace(Ok(snap.files));
                        let (old, new) = (old.as_ref(), c.files.as_ref());
                        self.language.on_changes(&workspace_id, old, new);
                        c.tab_status = snap
                            .staged
                            .as_ref()
                            .map(crate::file_tree::tab_status)
                            .unwrap_or_default();
                        c.staged = snap.staged;
                        c.history = snap.history;
                        crate::views::review::sync_diff_layer(self, &workspace_id);
                        crate::workspace_tabs::resume(self, &workspace_id);
                    }
                    Err(e) => c.files = Some(Err(e)),
                }
            }
            Event::DiffText {
                workspace_id,
                request,
                preview,
                result,
                cut,
            } => {
                use crate::views::diff_viewer::{cut_preview, receive_text};
                receive_text(self, &workspace_id, request, preview, result);
                if preview {
                    cut_preview(self, &workspace_id, request, cut);
                }
            }
            Event::FileDiff {
                workspace_id,
                request,
                result,
            } => {
                // Ignore stale results for a pane the user has since replaced.
                if let Some(Pane::Diff(d)) = self.panes.get_mut(&workspace_id)
                    && d.request == request
                {
                    d.set_diff(result);
                }
            }
            Event::DiffContext {
                workspace_id,
                request,
                result,
            } => {
                if let Some(Pane::Diff(d)) = self.panes.get_mut(&workspace_id)
                    && d.request == request
                {
                    let context = Some(result.map(std::sync::Arc::new));
                    if d.context != context {
                        d.context = context;
                        d.rows = None;
                    }
                }
            }
            Event::WorktreeFileChanged { workspace_id, path } => {
                if self.selected_workspace.as_ref() == Some(&workspace_id)
                    && self.view == View::Workspace
                    && self.workspace(&workspace_id).is_some_and(|w| !w.sleeping)
                {
                    crate::editor::refresh(self, &workspace_id, &path);
                }
            }
            Event::FileContent {
                request,
                workspace_id,
                path,
                result,
            } => crate::editor::on_content(self, &workspace_id, &path, request, result),
            Event::FileSaved {
                request,
                workspace_id,
                path,
                content_id,
                result,
            } => crate::editor::on_saved(self, &workspace_id, &path, content_id, request, result),
            Event::Language(update) => crate::editor::intel::on_update(self, *update),
            Event::LanguageServers(found) => self.language.installed = Some(found),
            Event::GutterBase {
                workspace_id,
                path,
                revision,
                result,
            } => crate::editor::on_gutter_base(self, &workspace_id, &path, &revision, result),
            Event::GutterMarks {
                workspace_id,
                path,
                version,
                marks,
            } => crate::editor::on_gutter_marks(self, &workspace_id, &path, version, marks),
            Event::GitOpDone {
                workspace_id,
                paths,
                op,
                ok,
            } => crate::views::review::on_git_op_done(self, &workspace_id, &paths, op, ok),
            Event::Checkpoints {
                workspace_id,
                chat_session_id,
                result,
            } => {
                let c = self.changes.entry(workspace_id).or_default();
                c.checkpoints = Some(result);
                c.checkpoints_scope = chat_session_id;
            }
            Event::CheckpointSummary {
                workspace_id,
                checkpoint_id,
                result,
            } => {
                if let Some(Pane::Checkpoint(c)) = self.panes.get_mut(&workspace_id)
                    && c.id == checkpoint_id
                {
                    c.summary = Some(result);
                }
            }
            Event::CheckpointRestored {
                workspace_id,
                checkpoint_id,
                chat_session_id,
                ok,
            } => crate::views::review::on_restored(
                self,
                &workspace_id,
                &checkpoint_id,
                chat_session_id.as_deref(),
                ok,
            ),
            Event::Steered {
                chat_session_id,
                id,
                result,
            } => {
                self.finish_steer(&chat_session_id, id, result);
            }
            Event::AgentAttachment {
                chat_session_id,
                file,
            } => {
                if let Some(t) = self.transcripts.get_mut(&chat_session_id) {
                    t.gallery.append(vec![file]);
                }
            }
            Event::SystemMessage(msg) => {
                if let Some(t) = self.transcripts.get_mut(&msg.chat_session_id)
                    && t.loaded
                    && !t.messages.iter().any(|m| m.id == msg.id)
                {
                    t.messages.push(msg);
                }
            }
            Event::UserMessagePersisted {
                msg,
                steering,
                attachments,
            } => {
                self.transcripts
                    .entry(msg.chat_session_id.clone())
                    .or_default()
                    .gallery
                    .append(attachments);
                self.last_messages
                    .insert(msg.workspace_id.clone(), msg.clone());
                if !steering && let Some(live) = self.live.get_mut(&msg.chat_session_id) {
                    live.pending_send = None;
                }
                crate::remote_state::settled(self, &msg.chat_session_id, false);
                if steering && let Some(live) = self.live.get_mut(&msg.chat_session_id) {
                    live.segments.push(LiveSegment::Steering {
                        id: msg.id,
                        text: msg.content,
                    });
                    return;
                }
                let t = self
                    .transcripts
                    .entry(msg.chat_session_id.clone())
                    .or_default();
                if !t.messages.iter().any(|m| m.id == msg.id) {
                    t.messages.push(msg);
                }
            }
            Event::SessionAdvanced {
                chat_session_id,
                session_id,
                turns,
            } => {
                if let Some(chat) = self
                    .sessions
                    .values_mut()
                    .flatten()
                    .find(|c| c.id == chat_session_id)
                {
                    chat.session_id = Some(session_id);
                    chat.turn_count = turns;
                }
            }
            Event::SessionReset(id) => {
                self.agents.remote_controls.remove(&id);
                self.agents.slash_registry.forget_session(&id);
                self.agents.prompts.remove(&id);
                self.agents.context_tokens.remove(&id);
                self.failed_turns.remove(&id);
                self.live.remove(&id);
                if let Some(chat) = self.sessions.values_mut().flatten().find(|c| c.id == id) {
                    chat.session_id = None;
                    chat.turn_count = 0;
                    chat.needs_attention = false;
                    chat.attention_kind = None;
                    chat.agent_status = claudette::model::AgentStatus::Idle;
                }
            }
            Event::SendDeferred {
                chat_session_id,
                send,
            } => self.defer_send(&chat_session_id, *send),
            Event::TurnStarted {
                workspace_id,
                chat_session_id,
                pid,
                turn_id,
            } => self.on_turn_started(workspace_id, chat_session_id, pid, turn_id),
            Event::Turn {
                chat_session_id,
                update,
            } => self.apply_turn(chat_session_id, update),
            Event::Toast { kind, message } => self.toasts.push(kind, message),
            Event::WorkspaceSubmitted(result) => match result {
                Ok(()) => {
                    if let Some(branch) = self.new_workspace.take().and_then(|st| st.pr_head) {
                        self.toasts.push(
                            ToastKind::Info,
                            crate::i18n::tf(
                                "common",
                                "repo_pr_workspace_ready",
                                &[("branch", &branch)],
                            ),
                        );
                    }
                }
                Err(error) => {
                    if let Some(nw) = self.new_workspace.as_mut() {
                        nw.submitting = false;
                        nw.started = None;
                        if nw.inputs.is_empty() {
                            nw.quick = false;
                        }
                    }
                    self.toasts.push(
                        ToastKind::Error,
                        crate::i18n::tf("sidebar", "create_workspace_failed", &[("error", &error)]),
                    );
                }
            },
            Event::TerminalTabs {
                workspace_id,
                result,
            } => crate::terminal::actions::on_tabs_loaded(self, workspace_id, result),
            Event::BackgroundTask(task) => {
                crate::terminal::actions::on_transcript(self, task.tab, false)
            }
            Event::SetupTerminal(tab) => crate::terminal::actions::on_transcript(self, *tab, true),
            Event::ShellJobs(jobs) => self.terminals.jobs = jobs,
            Event::TerminalTabCreated {
                workspace_id,
                result,
            } => crate::terminal::actions::on_tab_created(self, workspace_id, result),
            Event::PinnedPrompts { repo_id, prompts } => {
                self.pinned_prompts.insert(repo_id, prompts);
            }
            Event::BaseBranch { repo_id, branch } => {
                self.base_branches.insert(repo_id, branch);
            }
            Event::Factory(u) => crate::factory_state::apply_update(self, *u),
            Event::Documents(u) => crate::documents_state::apply_update(self, *u),
            Event::Scheduler(u) => crate::scheduler_state::apply_update(self, *u),
            Event::Settings(u) => crate::views::settings::apply_update(self, *u),
            Event::MetricDetail(u) => crate::views::metrics_modal::apply_update(self, *u),
            Event::Cleanup(update) => crate::cleanup::apply(self, *update),
            Event::Lifecycle(u) => crate::workspace_ops::apply_update(self, *u),
            Event::Repo(u) => crate::repo_ops::apply_update(self, *u),
            Event::Setup(u) => crate::setup_state::apply(self, *u),
            Event::Guard(u) => crate::guards::apply_update(self, *u),
            Event::Scm(u) => crate::scm_state::apply_update(self, *u),
            Event::Review(u) => crate::review_state::apply_review(self, *u),
            Event::Trust(u) => crate::review_state::apply_trust(self, *u),
            Event::SettingsWritten(changes) => {
                crate::review_state::settings_written(self, changes);
            }
            Event::Remote(u) => crate::views::remote::apply_update(self, *u),
            Event::Voice(u) => crate::backend::voice::apply_update(self, *u),
            Event::Updater(u) => crate::backend::updater::apply_update(self, *u),
            // Played by the OS layer (`os::observe`), no UI state.
            Event::Notify(_) | Event::FactoryNotify { .. } => {}
            Event::ShareFile(path) => self.act(Action::Os(crate::os::OsAction::Share(path))),
            Event::Prompt {
                workspace_id,
                chat_session_id,
                prompt,
            } => {
                if prompt.kind == crate::backend::PromptKind::Plan
                    && crate::chat_state::direct_plan(&prompt.input).is_none()
                    && let Some(path) = crate::chat_state::plan_path(
                        self.live.get(&chat_session_id),
                        self.transcripts.get(&chat_session_id),
                    )
                {
                    self.agents
                        .forms
                        .entry(prompt.tool_use_id.clone())
                        .or_default()
                        .plan_path = Some(path);
                }
                self.agents
                    .add_prompt(workspace_id, chat_session_id, prompt);
            }
            Event::SettingSaveFailed { key, previous } => match previous {
                Some(v) => {
                    self.settings.insert(key, v);
                }
                None => {
                    self.settings.remove(&key);
                }
            },
            Event::ReplyFailed { tool_use_id } => {
                crate::plan_replies::failed(self, &tool_use_id);
                if let Some(form) = self.agents.forms.get_mut(&tool_use_id) {
                    form.submitted = false;
                }
            }
            Event::PlanApproved {
                chat_session_id,
                accept_edits,
            } => {
                crate::views::chat::set_plan_mode(self, &chat_session_id, false);
                if accept_edits {
                    let options = &mut self.composer(&chat_session_id).options;
                    options.permission_level = "standard".into();
                }
            }
            Event::SyntheticPlanAnswered {
                chat_session_id,
                tool_use_id,
                approved,
                feedback,
            } => {
                crate::plan_replies::answered_remotely(
                    self,
                    &chat_session_id,
                    &tool_use_id,
                    approved,
                    feedback,
                );
            }
            Event::PromptResolved {
                chat_session_id,
                tool_use_id,
            } => {
                self.agents.resolve_prompt(&chat_session_id, &tool_use_id);
                crate::plan_replies::resolved(self, &tool_use_id);
                self.dispatch_queued(&chat_session_id);
            }
            Event::TaskCard {
                chat_session_id,
                tool_use_id,
                card,
            } => {
                self.agents
                    .cards
                    .entry(chat_session_id)
                    .or_default()
                    .insert(tool_use_id, *card);
            }
            Event::ChildProcesses(snapshot) => {
                if snapshot.processes.is_empty() {
                    self.agents.descendants.remove(&snapshot.chat_session_id);
                } else {
                    self.agents
                        .descendants
                        .insert(snapshot.chat_session_id.clone(), snapshot);
                }
            }
            Event::SubagentRun(run) => self.agents.upsert_subagent(run),
            Event::SubagentRuns {
                chat_session_id,
                runs,
                children,
            } => {
                self.agents.subagents.insert(chat_session_id.clone(), runs);
                self.agents.children.insert(chat_session_id, children);
            }
            Event::TaskHistory {
                workspace_id,
                asked,
                rows,
            } => crate::tasks::loaded(self, &workspace_id, asked, rows),
            Event::ClaudeRemote { chat, status } => {
                crate::chat_state::remote_control::apply(self, chat, status)
            }
            Event::Backends { backends, gates } => {
                self.agents.models.take();
                self.agents.backends = backends;
                self.agents.gates = Some(gates);
            }
            Event::SlashResult(result) => crate::state_send::slash::apply(self, result),
            Event::SlashCommands {
                workspace_id,
                mut commands,
                usage,
            } => {
                if let Some(list) = self.agents.slash.get_mut(&workspace_id) {
                    self.agents
                        .slash_registry
                        .update(&workspace_id, &mut commands, usage);
                    *list = commands;
                }
            }
            Event::SessionDirs {
                chat_session_id,
                dirs,
            } => {
                self.agents.session_dirs.insert(chat_session_id, dirs);
            }
            Event::AttachmentsAdded {
                chat_session_id,
                files,
            } => {
                let draft = self.composer(&chat_session_id);
                let available = crate::backend::attachments::input::MAX_FILES
                    .saturating_sub(draft.attachments.len());
                let overflow = files.len() > available;
                draft.attachments.extend(files.into_iter().take(available));
                if overflow {
                    self.toasts
                        .push(ToastKind::Info, "Up to five attachments per message");
                }
            }
            Event::SessionRenamed {
                chat_session_id,
                name,
            } => {
                for list in self.sessions.values_mut() {
                    if let Some(c) = list.iter_mut().find(|c| c.id == chat_session_id) {
                        c.name = name.clone();
                    }
                }
            }
        }
    }

    fn apply_turn(&mut self, chat_session_id: String, update: TurnUpdate) {
        match update {
            TurnUpdate::Finished {
                turn_id,
                cost_usd,
                duration_ms,
                input_tokens,
                output_tokens,
                context_tokens,
                error,
            } => {
                // A paired machine can report one end twice (Stop, then exit).
                if crate::backend::remote::ids::is_remote(&chat_session_id)
                    && !self.live.contains_key(&chat_session_id)
                {
                    return crate::remote_state::settled(self, &chat_session_id, error.is_some());
                }
                // Ignore a stale `Finished` (e.g. from an earlier turn or a
                // rejected concurrent start) if a different turn owns `live`.
                let stale = turn_id.is_some()
                    && self
                        .live
                        .get(&chat_session_id)
                        .and_then(|l| l.turn_id)
                        .is_some_and(|cur| Some(cur) != turn_id);
                if stale {
                    if let Some(e) = error {
                        let first = e.lines().next().unwrap_or("Agent turn failed").to_string();
                        self.toasts.push(ToastKind::Error, first);
                    }
                    return;
                }
                if error.is_none() || input_tokens.is_some() || output_tokens.is_some() {
                    self.usage.session.finished(&chat_session_id);
                }
                if let Some(c) = context_tokens {
                    self.agents
                        .context_tokens
                        .insert(chat_session_id.clone(), c);
                } else if error.is_none() {
                    self.agents.context_tokens.remove(&chat_session_id);
                }
                tracing::info!(
                    session = %chat_session_id,
                    ?cost_usd,
                    ?duration_ms,
                    ?input_tokens,
                    ?output_tokens,
                    failed = error.is_some(),
                    "agent turn finished"
                );
                let mut removed = self.live.remove(&chat_session_id);
                if error.is_some()
                    && let Some(input) = removed.as_mut().and_then(|l| l.pending_send.take())
                {
                    input.restore(self, &chat_session_id);
                }
                let stopped_for_queue = removed.as_ref().is_some_and(|l| l.stopping);
                let ws = removed.map(|l| l.workspace_id);
                let flush_queue = error.is_none() && !stopped_for_queue;
                if !flush_queue && let Some(c) = self.composers.get_mut(&chat_session_id) {
                    c.queue.paused = true;
                }
                match error {
                    Some(e)
                        if stopped_for_queue && e.lines().next() == Some("Agent was stopped") =>
                    {
                        self.failed_turns.remove(&chat_session_id);
                    }
                    Some(e) => {
                        self.failed_turns.insert(chat_session_id.clone(), e.clone());
                        let first = e.lines().next().unwrap_or("Agent turn failed").to_string();
                        self.toasts.push(ToastKind::Error, first);
                    }
                    None => {
                        self.failed_turns.remove(&chat_session_id);
                        if let Some(ws) = &ws {
                            crate::unread::finished(self, ws);
                        }
                    }
                }
                // Reload from the DB: persisted assistant rows + tool activities.
                if let Some(t) = self.transcripts.get_mut(&chat_session_id) {
                    t.loading = true;
                }
                self.send(Command::LoadMessages {
                    chat_session_id: chat_session_id.clone(),
                    before_message_id: None,
                });
                if let Some(ws) = ws {
                    self.workspace_totals.invalidate(&ws);
                    self.refresh_changes(&ws);
                    // Agent edits land in clean editor buffers.
                    crate::editor::reload_clean(self, &ws);
                }
                self.send(Command::RefreshMetrics {
                    range: Some(self.metrics_range),
                });
                if flush_queue {
                    self.dispatch_queued(&chat_session_id);
                }
                crate::chat_state::remote_control::after_turn(self, &chat_session_id, flush_queue);
            }
            TurnUpdate::AssistantPersisted(msg) => {
                if let Some(live) = self.live.get_mut(&chat_session_id) {
                    live.persisted_text(&msg.content);
                }
                self.last_messages.insert(msg.workspace_id.clone(), msg);
            }
            TurnUpdate::PlanMode(on) => {
                crate::views::chat::set_plan_mode(self, &chat_session_id, on);
            }
            other => {
                let Some(live) = self.live.get_mut(&chat_session_id) else {
                    return;
                };
                match other {
                    TurnUpdate::PlanMode(_) => {}
                    TurnUpdate::Context(context) => {
                        self.agents
                            .context_tokens
                            .insert(chat_session_id.clone(), context);
                    }
                    TurnUpdate::Started { pid, harness } => {
                        live.pid = Some(pid);
                        self.agents.harness.insert(chat_session_id.clone(), harness);
                    }
                    TurnUpdate::Advisor {
                        tool_use_id,
                        text,
                        error,
                    } => {
                        self.agents
                            .advisors
                            .insert(tool_use_id, crate::chat_state::AdvisorNote { text, error });
                    }
                    TurnUpdate::Compacting(on) => live.compacting = on,
                    TurnUpdate::Note(msg) => {
                        live.compacting = false;
                        live.segments.push(LiveSegment::Note(msg.content));
                        if let Some(after) = msg.cache_read_tokens.filter(|n| *n > 0) {
                            self.agents.compacted(&chat_session_id, after as u64);
                        }
                    }
                    TurnUpdate::TextDelta(d) => live.push_text(&d, false),
                    TurnUpdate::ThinkingDelta(d) => live.push_text(&d, true),
                    TurnUpdate::ToolStart { id, name } => {
                        live.segments.push(LiveSegment::Tool(ToolCall {
                            id,
                            name,
                            input: String::new(),
                            result: None,
                            is_error: false,
                        }))
                    }
                    TurnUpdate::ToolInputDelta { id, partial_json } => {
                        if let Some(t) = live.tool_mut(&id) {
                            t.input.push_str(&partial_json);
                        }
                    }
                    TurnUpdate::ToolResult {
                        id,
                        content,
                        is_error,
                    } => {
                        if let Some(t) = live.tool_mut(&id) {
                            t.result = Some(content);
                            t.is_error = is_error;
                        }
                    }
                    TurnUpdate::Stderr(line) => {
                        tracing::debug!(session = %chat_session_id, "agent stderr: {line}")
                    }
                    TurnUpdate::AssistantPersisted(_) | TurnUpdate::Finished { .. } => {}
                }
            }
        }
    }

    pub fn select_workspace(&mut self, id: &str) {
        self.selected_workspace = Some(id.to_string());
        self.view = View::Workspace;
        self.sidebar.project = None;
        self.sidebar.reveal = Some(id.to_owned());
        self.unseen_done.remove(id);
        if self.is_archived(id) {
            self.panes.insert(id.to_string(), Pane::Chat);
            self.ensure_workspace_loaded(id);
            return;
        }
        crate::workspace_ops::wake_on_select(self, id);
        self.ensure_workspace_loaded(id);
        crate::workspace_tabs::resume(self, id);
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use claudette::model::{AgentStatus, ChatSession, Repository, Workspace, WorkspaceStatus};

    pub fn repository(id: &str) -> Repository {
        Repository {
            id: id.into(),
            name: format!("{id}-name"),
            path: format!("/tmp/{id}"),
            path_slug: id.into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        }
    }

    pub fn workspace(id: &str) -> Workspace {
        Workspace {
            id: id.into(),
            repository_id: "r".into(),
            name: id.into(),
            branch_name: "main".into(),
            worktree_path: Some("/tmp/x".into()),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        }
    }

    pub fn session(id: &str, workspace_id: &str) -> ChatSession {
        ChatSession {
            id: id.into(),
            workspace_id: workspace_id.into(),
            session_id: None,
            name: id.into(),
            name_edited: false,
            turn_count: 0,
            sort_order: 0,
            status: claudette::model::SessionStatus::Active,
            created_at: String::new(),
            archived_at: None,
            cli_invocation: None,
            agent_status: AgentStatus::Idle,
            needs_attention: false,
            attention_kind: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: &str) -> Workspace {
        Workspace {
            id: id.into(),
            repository_id: "r".into(),
            name: id.into(),
            branch_name: "main".into(),
            worktree_path: Some("/tmp/x".into()),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        }
    }

    #[test]
    fn completed_assistant_messages_are_visible_live_without_duplicating_deltas() {
        let mut turn = LiveTurn::new("ws".into());
        turn.persisted_text("A plan file");
        turn.push_text("Part ", false);
        turn.push_text("two", false);
        turn.persisted_text("Part two");
        turn.persisted_text("Finished");
        assert_eq!(
            turn.segments,
            ["A plan file", "Part two", "Finished"].map(|s| LiveSegment::Text(s.into()))
        );
    }

    #[test]
    fn live_turn_streams_text_thinking_and_tools() {
        let mut s = AppState::default();
        s.workspaces.push(ws("w"));
        s.composer("c").text = "hi".into();
        assert!(s.start_turn("w", "c"));
        assert!(!s.start_turn("w", "c"), "a session runs one turn at a time");
        assert_eq!(s.workspace_state(&ws("w")), AgentState::Running);
        let up = |s: &mut AppState, u| {
            s.apply_event(Event::Turn {
                chat_session_id: "c".into(),
                update: u,
            })
        };
        up(
            &mut s,
            TurnUpdate::Context(crate::backend::turn::usage::Context::new(425)),
        );
        assert_eq!(s.agents.context_tokens["c"].tokens, 425);
        up(&mut s, TurnUpdate::ThinkingDelta("hm".into()));
        up(&mut s, TurnUpdate::TextDelta("Hel".into()));
        up(&mut s, TurnUpdate::TextDelta("lo".into()));
        up(
            &mut s,
            TurnUpdate::ToolStart {
                id: "t1".into(),
                name: "Bash".into(),
            },
        );
        up(
            &mut s,
            TurnUpdate::ToolInputDelta {
                id: "t1".into(),
                partial_json: "{\"c\":1}".into(),
            },
        );
        up(
            &mut s,
            TurnUpdate::ToolResult {
                id: "t1".into(),
                content: "ok".into(),
                is_error: false,
            },
        );
        let live = &s.live["c"];
        assert_eq!(live.segments.len(), 3);
        assert_eq!(live.segments[1], LiveSegment::Text("Hello".into()));
        match &live.segments[2] {
            LiveSegment::Tool(t) => {
                assert_eq!(t.input, "{\"c\":1}");
                assert_eq!(t.result.as_deref(), Some("ok"));
            }
            other => panic!("unexpected {other:?}"),
        }
        up(
            &mut s,
            TurnUpdate::Finished {
                turn_id: None,
                cost_usd: Some(0.1),
                duration_ms: Some(10),
                input_tokens: None,
                output_tokens: None,
                context_tokens: None,
                error: None,
            },
        );
        assert!(s.live.is_empty());
        assert!(!s.agents.context_tokens.contains_key("c"));
        assert!(
            s.unseen_done.contains("w"),
            "finished off-screen shows done"
        );
        assert!(
            s.outbox
                .iter()
                .any(|c| matches!(c, Command::LoadMessages { .. }))
        );
    }

    #[test]
    fn file_tree_groups_dirs_first() {
        let paths: Vec<String> = ["src/b.rs", "README.md", "src/ui/a.rs", "src/a.rs"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let tree = DirNode::build(&paths);
        assert_eq!(
            tree.files,
            vec![("README.md".to_string(), "README.md".to_string())]
        );
        assert_eq!(tree.dirs[0].name, "src");
        assert_eq!(tree.dirs[0].dirs[0].path, "src/ui");
        assert_eq!(tree.dirs[0].files[0].1, "src/a.rs");
    }

    #[test]
    fn closing_the_active_file_tab_opens_its_neighbor() {
        let mut s = AppState::default();
        for p in ["a.rs", "b.rs", "c.rs"] {
            s.open_file_tab("w", p);
        }
        assert!(s.expanded_dirs["w"].is_empty());
        s.panes.insert(
            "w".into(),
            Pane::File {
                path: "c.rs".into(),
            },
        );
        s.close_file_tab("w", "c.rs");
        assert_eq!(s.file_tabs["w"], ["a.rs", "b.rs"]);
        assert!(matches!(&s.actions[..], [Action::OpenFile { path, .. }] if path == "b.rs"));
        s.open_file_tab("w", "src/ui/x.rs");
        assert!(s.expanded_dirs["w"].contains("src") && s.expanded_dirs["w"].contains("src/ui"));
        assert_eq!(s.selected_file["w"], "src/ui/x.rs");
    }

    #[test]
    fn closing_a_dirty_file_tab_asks_first() {
        let mut s = AppState::default();
        s.open_file_tab("w", "a.rs");
        let mut d = crate::editor::Doc::new("w", "a.rs");
        d.load("x");
        d.insert("y", true);
        s.docs.insert(crate::editor::key("w", "a.rs"), d);
        s.close_file_tab("w", "a.rs");
        assert_eq!(s.file_tabs["w"], ["a.rs"], "kept until confirmed");
        let c = s.confirm.take().expect("discard prompt");
        assert!(matches!(c.action, Action::DiscardFileTab { .. }));
        // Confirming drops the buffer, then the close goes through.
        s.docs.remove(&crate::editor::key("w", "a.rs"));
        s.close_file_tab("w", "a.rs");
        assert!(s.file_tabs["w"].is_empty());
    }

    #[test]
    fn editor_prefs_hydrate_from_settings() {
        let mut s = AppState::default();
        s.settings
            .insert("editor_minimap_enabled".into(), "true".into());
        s.settings.insert("editor_font_zoom".into(), "1.20".into());
        s.apply_view_state();
        assert!(s.editor_prefs.minimap);
        assert!(s.editor_prefs.word_wrap);
        assert!((s.editor_prefs.font_zoom - 1.2).abs() < 1e-6);
    }

    #[test]
    fn tree_sorts_like_locale_compare() {
        let paths: Vec<String> = ["relay.rs", "relay_lifetime.rs", "Lib.rs", ".hidden", "2.rs"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let tree = DirNode::build(&paths);
        let names: Vec<&str> = tree.files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(
            names,
            [".hidden", "2.rs", "Lib.rs", "relay_lifetime.rs", "relay.rs"]
        );
    }

    #[test]
    fn reset_preserves_chat_history_and_other_sessions() {
        let mut s = AppState::default();
        let mut chat = tests_support::session("cs", "w");
        chat.session_id = Some("resume".into());
        chat.turn_count = 3;
        let mut other = chat.clone();
        other.id = "other".into();
        s.sessions.insert("w".into(), vec![chat, other]);
        s.transcripts.entry("cs".into()).or_default();
        s.apply_event(Event::SessionReset("cs".into()));
        assert!(s.transcripts.contains_key("cs"));
        assert_eq!(s.sessions["w"][0].turn_count, 0);
        assert!(s.sessions["w"][0].session_id.is_none());
        assert_eq!(s.sessions["w"][1].session_id.as_deref(), Some("resume"));
    }

    #[test]
    fn failed_turn_marks_session_stopped() {
        let mut s = AppState::default();
        s.composer("c").text = "x".into();
        s.start_turn("w", "c");
        s.apply_event(Event::Turn {
            chat_session_id: "c".into(),
            update: TurnUpdate::Finished {
                turn_id: None,
                cost_usd: None,
                duration_ms: None,
                input_tokens: None,
                output_tokens: None,
                context_tokens: None,
                error: Some("boom".into()),
            },
        });
        assert_eq!(s.session_state("c"), AgentState::Stopped);
        assert!(!s.toasts.is_empty());
    }

    #[test]
    fn archiving_active_session_picks_next() {
        let mut s = AppState::default();
        let mk = |id: &str| ChatSession {
            id: id.into(),
            workspace_id: "w".into(),
            session_id: None,
            name: id.into(),
            name_edited: false,
            turn_count: 0,
            sort_order: 0,
            status: claudette::model::SessionStatus::Active,
            created_at: String::new(),
            archived_at: None,
            cli_invocation: None,
            agent_status: AgentStatus::Idle,
            needs_attention: false,
            attention_kind: None,
        };
        s.apply_event(Event::Sessions {
            workspace_id: "w".into(),
            sessions: vec![mk("a"), mk("b")],
            recent: vec![],
        });
        assert_eq!(s.active_session_id("w"), Some("a"));
        s.apply_event(Event::SessionArchived {
            workspace_id: "w".into(),
            chat_session_id: "a".into(),
            replacement: None,
        });
        assert_eq!(s.active_session_id("w"), Some("b"));
        // A tab with a neighbour to its left selects that one.
        s.sessions.insert(
            "w".into(),
            ["a", "b", "c"]
                .map(|id| tests_support::session(id, "w"))
                .into(),
        );
        s.active_session.insert("w".into(), "c".into());
        s.apply_event(Event::SessionArchived {
            workspace_id: "w".into(),
            chat_session_id: "c".into(),
            replacement: None,
        });
        assert_eq!(s.active_session_id("w"), Some("b"));
        s.settings
            .insert("show_sidebar_running_commands".into(), "true".into());
        s.apply_event(Event::SettingSaveFailed {
            key: "show_sidebar_running_commands".into(),
            previous: Some("false".into()),
        });
        assert_eq!(s.settings["show_sidebar_running_commands"], "false");
        // A second stale failure with the same stored value does not flip it back.
        s.apply_event(Event::SettingSaveFailed {
            key: "show_sidebar_running_commands".into(),
            previous: Some("false".into()),
        });
        assert_eq!(s.settings["show_sidebar_running_commands"], "false");
        s.apply_event(Event::Sessions {
            workspace_id: "w".into(),
            sessions: vec![],
            recent: vec![],
        });
        assert_eq!(s.active_session_id("w"), None);
    }

    #[test]
    fn workspace_created_seeds_default_session_and_loaded_transcript_immediately() {
        let mut s = AppState::default();
        s.repos.push(tests_support::repository("r"));
        let mut ws = tests_support::workspace("w-new");
        ws.repository_id = "r".into();
        s.apply_event(Event::WorkspaceCreated {
            workspace: Box::new(ws),
            default_session_id: "s-new".into(),
            name_message: None,
        });
        assert_eq!(s.selected_workspace.as_deref(), Some("w-new"));
        assert_eq!(s.active_session_id("w-new"), Some("s-new"));
        let sessions = s.sessions.get("w-new").expect("default session seeded");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "s-new");
        assert_eq!(sessions[0].name, "New chat");
        assert!(
            s.transcripts.get("s-new").is_some_and(|t| t.loaded),
            "brand-new transcript should be immediately marked loaded"
        );
        assert!(
            !s.outbox.iter().any(|c| matches!(
                c,
                Command::LoadSessions { workspace_id } if workspace_id == "w-new"
            )),
            "no LoadSessions round-trip needed for a brand-new workspace"
        );
        assert!(
            !s.outbox.iter().any(|c| matches!(
                c,
                Command::LoadMessages { chat_session_id, .. } if chat_session_id == "s-new"
            )),
            "no LoadMessages round-trip needed for a brand-new workspace"
        );
    }
}
