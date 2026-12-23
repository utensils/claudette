//! The palette's command catalogue: (stable ids, names, descriptions, categories, icons, shortcuts, keywords
//! and order) mapped onto `Action`s. Workspace-specific actions target the active chat.

use egui::Color32;

use crate::backend::{ToastKind, TurnOptions};
use crate::state::{Action, AppState};
use crate::theme::{ThemeRegistry, UI_FONT_SIZE_DEFAULT};
use crate::views::chat::{self, model_picker};

/// The palette's page: the main command list or one of its sub-menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Main,
    Files,
    Theme,
    Model,
    Effort,
}

/// A command's category, in `CATEGORY_ORDER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    General,
    Ui,
    Agent,
    Theme,
    Workspace,
    Navigation,
    Settings,
}

impl Category {
    pub const ORDER: [Category; 7] = [
        Category::General,
        Category::Ui,
        Category::Agent,
        Category::Theme,
        Category::Workspace,
        Category::Navigation,
        Category::Settings,
    ];

    /// `palette_category_*`.
    pub fn label(self) -> &'static str {
        tr(match self {
            Category::General => "palette_category_general",
            Category::Ui => "palette_category_ui",
            Category::Agent => "palette_category_agent",
            Category::Theme => "palette_category_theme",
            Category::Workspace => "palette_category_workspace",
            Category::Navigation => "palette_category_navigation",
            Category::Settings => "palette_category_settings",
        })
    }
}

/// What choosing a command does.
#[derive(Debug, Clone)]
pub enum Effect {
    Run(Action),
    /// Open a sub-menu; the palette stays open.
    Mode(Mode),
    Toast(&'static str),
    TogglePlan(String),
    ToggleFast(String),
    ToggleThinking(String),
    RepositorySettings(String),
    /// A command of the editor, for the file it shows.
    Editor {
        workspace_id: String,
        path: String,
        cmd: crate::editor::menu::MenuCmd,
    },
    SetModel {
        chat_session_id: String,
        model: model_picker::PickerModel,
    },
    SetEffort {
        chat_session_id: String,
        effort: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Command {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: Category,
    pub icon: &'static str,
    /// A binding in keymap syntax (`mod+shift+=`); the live
    /// (remapped) binding for commands tied to a hotkey action.
    pub shortcut: Option<String>,
    pub keywords: Vec<String>,
    pub effect: Effect,
    /// Theme rows show the theme's accent instead of an icon.
    pub swatch: Option<Color32>,
    /// The active theme (the `current` badge).
    pub current: bool,
}

impl Command {
    fn new(
        id: &str,
        name: impl Into<String>,
        category: Category,
        icon: &'static str,
        effect: Effect,
    ) -> Self {
        Self {
            id: id.to_string(),
            name: name.into(),
            description: None,
            category,
            icon,
            shortcut: None,
            keywords: Vec::new(),
            effect,
            swatch: None,
            current: false,
        }
    }

    fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    fn desc(mut self, d: impl Into<String>) -> Self {
        self.description = Some(d.into());
        self
    }

    fn keys(mut self, binding: &'static str) -> Self {
        self.shortcut = Some(binding.to_string());
        self
    }

    fn kw(mut self, words: &[&str]) -> Self {
        self.keywords = words.iter().map(|w| w.to_string()).collect();
        self
    }

    pub fn score(&self, query: &str) -> u32 {
        crate::fuzzy::score_command(
            &self.name,
            self.description.as_deref(),
            &self.keywords,
            query,
        )
    }
}

/// Everything the catalogue reads besides `AppState`.
pub struct Inputs<'a> {
    pub themes: &'a ThemeRegistry,
    pub ui_font_size: f32,
    pub current_theme: &'a str,
    pub dark_slot: bool,
}

/// Split a binding into keycap labels. On macOS the
/// palette joins them into one keycap (`⌘⇧=`); elsewhere each part is its own.
pub fn keycaps(binding: &str, mac: bool) -> Vec<String> {
    let parts =
        crate::views::settings::sections::workspace::hotkeys::binding_parts(Some(binding), mac);
    if mac { vec![parts.concat()] } else { parts }
}

/// Palette command id → the hotkey action whose live binding it shows
const LIVE_SHORTCUTS: &[(&str, &str)] = &[
    ("toggle-sidebar", "global.toggle-sidebar"),
    ("toggle-terminal", "global.toggle-terminal-panel"),
    ("toggle-changes", "global.toggle-right-sidebar"),
    ("zoom-in", "global.increase-ui-font"),
    ("zoom-out", "global.decrease-ui-font"),
    ("terminal-zoom-in", "global.increase-terminal-font"),
    ("terminal-zoom-out", "global.decrease-terminal-font"),
    ("toggle-plan", "global.toggle-plan-mode"),
    ("open-file", "global.open-command-palette-file-mode"),
    ("switch-workspace", "global.toggle-fuzzy-finder"),
    ("format-document", "file-viewer.format-document"),
    ("go-to-symbol", "file-viewer.go-to-symbol"),
    ("go-to-definition", "file-viewer.go-to-definition"),
    ("find-references", "file-viewer.find-references"),
    ("rename-symbol", "file-viewer.rename-symbol"),
    ("quick-fix", "file-viewer.quick-fix"),
    ("next-problem", "file-viewer.next-problem"),
    ("previous-problem", "file-viewer.previous-problem"),
    ("open-settings", "global.open-settings"),
    ("keyboard-shortcuts", "global.show-keyboard-shortcuts"),
];

/// Swap the catalogue defaults for the live keymap's bindings.
fn apply_live_shortcuts(cmds: &mut [Command], keymap: &crate::keymap::Keymap) {
    if keymap.effective.is_empty() {
        return;
    }
    for c in cmds.iter_mut() {
        if let Some((_, action)) = LIVE_SHORTCUTS.iter().find(|(id, _)| *id == c.id) {
            c.shortcut = keymap.effective_of(action).map(str::to_string);
        }
    }
}

fn workspace_session(s: &AppState, ws: &str) -> Option<String> {
    s.active_session_id(ws).map(str::to_string).or_else(|| {
        s.sessions
            .get(ws)
            .and_then(|v| v.first())
            .map(|c| c.id.clone())
    })
}

fn options(s: &AppState, cs: &str) -> TurnOptions {
    s.composers
        .get(cs)
        .map(|c| c.options.clone())
        .unwrap_or_else(|| TurnOptions::for_composer(&s.settings, cs))
}

fn tr(key: &'static str) -> &'static str {
    crate::i18n::t("common", key)
}

fn currently(value: &str) -> String {
    crate::i18n::tf("common", "palette_cmd_currently", &[("value", &value)])
}

/// Every command, in display order.
pub fn build_commands(s: &AppState, cx: &Inputs) -> Vec<Command> {
    use Category as C;
    let ws = s.selected_workspace.clone().filter(|id| !s.is_archived(id));
    let repo_id = s
        .selected_local()
        .filter(|_| ws.is_some())
        .map(|w| w.repository_id.clone());

    let ui = |size: f32| Effect::Run(Action::SetUiFontSize(size));
    let term = |size: f32| {
        Effect::Run(Action::Terminal(crate::terminal::TermAction::SetFontSize(
            size,
        )))
    };
    let term_size = s.terminals.font_size();
    let mut cmds = Vec::new();

    // -- The open file --
    if let Some(ws) = &ws
        && let crate::state::Pane::File { path } = s.pane(ws)
        && let Some(doc) = s.docs.get(&crate::editor::key(ws, path))
        && doc.source_visible()
    {
        use crate::editor::intel::Do;
        use crate::editor::menu::MenuCmd;
        let run = |cmd| Effect::Editor {
            workspace_id: ws.clone(),
            path: path.clone(),
            cmd,
        };
        let name = crate::i18n::t("chat", "editor_menu_go_to_symbol");
        cmds.push(
            Command::new(
                "go-to-symbol",
                name,
                C::General,
                "list-tree",
                run(MenuCmd::GoToSymbol),
            )
            .kw(&["outline", "function", "class", "heading", "editor"]),
        );
        if doc.can_format() {
            let name = crate::i18n::t("chat", "editor_menu_edit_format");
            cmds.push(
                Command::new(
                    "format-document",
                    name,
                    C::General,
                    "lines",
                    run(MenuCmd::Format),
                )
                .kw(&["format", "indent", "pretty", "code", "editor"]),
            );
        }
        for what in Do::ALL.into_iter().filter(|d| d.offered(doc)) {
            let name = crate::i18n::t("chat", what.label());
            let id = what.hotkey().trim_start_matches("file-viewer.");
            cmds.push(
                Command::new(id, name, C::General, "code", run(MenuCmd::Code(what)))
                    .kw(&["code", "language", "editor"]),
            );
        }
    }

    // -- UI --
    cmds.push(
        Command::new(
            "toggle-sidebar",
            tr("palette_cmd_toggle_sidebar"),
            C::Ui,
            "sidebar",
            Effect::Run(Action::ToggleLeft),
        )
        .keys("mod+b")
        .kw(&["panel", "left", "hide", "show"]),
    );
    cmds.push(
        Command::new(
            "toggle-terminal",
            tr("palette_cmd_toggle_terminal"),
            C::Ui,
            "terminal",
            match &ws {
                Some(ws) => Effect::Run(Action::Terminal(crate::terminal::TermAction::Toggle(
                    ws.clone(),
                ))),
                None => Effect::Toast("Open a workspace to use its terminal."),
            },
        )
        .keys("mod+`")
        .kw(&["shell", "console", "pty"]),
    );
    // Default on: only an explicit "false" hides it.
    let claudette_terminal = s
        .settings
        .get("claudette_terminal_enabled")
        .map(String::as_str)
        != Some("false");
    if let Some(workspace) = &ws
        && claudette_terminal
    {
        cmds.push(
            Command::new(
                "show-claudette-terminal",
                tr("palette_cmd_show_claudette_terminal"),
                C::Ui,
                "terminal",
                Effect::Run(Action::Terminal(
                    crate::terminal::TermAction::ShowTranscript(workspace.clone()),
                )),
            )
            .kw(&[
                "setup",
                "provisioning",
                "environment",
                "transcript",
                "output",
            ]),
        );
    }
    if s.selected_workspace.is_none() || ws.is_some() {
        cmds.push(
            Command::new(
                "toggle-changes",
                tr("palette_cmd_toggle_changes"),
                C::Ui,
                "compare",
                Effect::Run(Action::ToggleRight),
            )
            .keys("mod+d")
            .kw(&["diff", "files", "right sidebar"]),
        );
    }
    cmds.push(
        Command::new(
            "zoom-in",
            tr("palette_cmd_zoom_in"),
            C::Ui,
            "zoom-in",
            ui(cx.ui_font_size + 1.0),
        )
        .desc(tr("palette_cmd_zoom_in_desc"))
        .keys("mod+=")
        .kw(&["zoom", "larger", "bigger", "font", "size"]),
    );
    cmds.push(
        Command::new(
            "zoom-out",
            tr("palette_cmd_zoom_out"),
            C::Ui,
            "zoom-out",
            ui(cx.ui_font_size - 1.0),
        )
        .desc(tr("palette_cmd_zoom_out_desc"))
        .keys("mod+-")
        .kw(&["zoom", "smaller", "font", "size"]),
    );
    cmds.push(
        Command::new(
            "reset-zoom",
            tr("palette_cmd_reset_zoom"),
            C::Ui,
            "zoom-in",
            ui(UI_FONT_SIZE_DEFAULT),
        )
        .desc(tr("palette_cmd_reset_zoom_desc"))
        .kw(&["zoom", "reset", "actual", "default", "font", "size"]),
    );
    cmds.push(
        Command::new(
            "terminal-zoom-in",
            tr("palette_cmd_terminal_zoom_in"),
            C::Ui,
            "zoom-in",
            term(term_size + 1.0),
        )
        .desc(tr("palette_cmd_terminal_zoom_in_desc"))
        .keys("mod+shift+=")
        .kw(&["terminal", "zoom", "larger", "bigger", "font", "size"]),
    );
    cmds.push(
        Command::new(
            "terminal-zoom-out",
            tr("palette_cmd_terminal_zoom_out"),
            C::Ui,
            "zoom-out",
            term(term_size - 1.0),
        )
        .desc(tr("palette_cmd_terminal_zoom_out_desc"))
        .keys("mod+shift+-")
        .kw(&["terminal", "zoom", "smaller", "font", "size"]),
    );
    cmds.push(
        Command::new(
            "terminal-reset-zoom",
            tr("palette_cmd_terminal_reset_zoom"),
            C::Ui,
            "reset",
            term(crate::terminal::FONT_SIZE_DEFAULT),
        )
        .desc(tr("palette_cmd_terminal_reset_zoom_desc"))
        .kw(&[
            "terminal", "zoom", "reset", "actual", "default", "font", "size",
        ]),
    );

    // -- Agent (only with an active session) --
    if let Some(cs) = ws.as_deref().and_then(|w| workspace_session(s, w)) {
        let opts = options(s, &cs);
        let models = s.agents.models();
        let current =
            model_picker::find(&models, opts.model.as_deref(), opts.backend_id.as_deref());
        if !is_codex(current, &opts) {
            cmds.push(
                Command::new(
                    "toggle-thinking",
                    if opts.thinking {
                        tr("palette_cmd_disable_thinking")
                    } else {
                        tr("palette_cmd_enable_thinking")
                    },
                    C::Agent,
                    "thinking",
                    Effect::ToggleThinking(cs.clone()),
                )
                .kw(&["think", "reasoning", "extended"]),
            );
        }
        cmds.push(
            Command::new(
                "toggle-plan",
                if opts.plan_mode {
                    tr("palette_cmd_disable_plan")
                } else {
                    tr("palette_cmd_enable_plan")
                },
                C::Agent,
                "docs",
                Effect::TogglePlan(cs.clone()),
            )
            .keys("shift+tab")
            .kw(&["planning", "architect"]),
        );
        if current.is_some_and(|m| m.caps.fast) {
            cmds.push(
                Command::new(
                    "toggle-fast",
                    if opts.fast {
                        tr("palette_cmd_disable_fast")
                    } else {
                        tr("palette_cmd_enable_fast")
                    },
                    C::Agent,
                    "fast",
                    Effect::ToggleFast(cs.clone()),
                )
                .kw(&["speed", "quick"]),
            );
        }
        let model = opts.model.clone().unwrap_or_else(|| "opus".to_string());
        cmds.push(
            Command::new(
                "change-model",
                tr("palette_cmd_change_model"),
                C::Agent,
                "generate",
                Effect::Mode(Mode::Model),
            )
            .desc(currently(&model))
            .kw(&["model", "opus", "sonnet", "haiku", "switch"]),
        );
        if !model_picker::efforts(current).is_empty() {
            let effort = opts.effort.clone().unwrap_or_else(|| "auto".to_string());
            cmds.push(
                Command::new(
                    "set-effort",
                    tr("palette_cmd_set_effort"),
                    C::Agent,
                    "usage",
                    Effect::Mode(Mode::Effort),
                )
                .desc(currently(&effort))
                .kw(&["effort", "reasoning", "depth", "budget"]),
            );
        }
        cmds.push(
            Command::new(
                "stop-agent",
                tr("palette_cmd_stop_agent"),
                C::Agent,
                "stop",
                Effect::Run(Action::Stop(cs.clone())),
            )
            .desc(tr("palette_cmd_stop_agent_desc"))
            .kw(&["kill", "cancel", "abort"]),
        );
        if let Some(ws) = s.selected_local().map(|w| w.id.clone()) {
            cmds.push(
                Command::new(
                    "fork-workspace",
                    "Fork Workspace",
                    C::Agent,
                    "fork",
                    Effect::Run(Action::Fork {
                        workspace_id: ws,
                        chat_session_id: None,
                    }),
                )
                .desc("Copy this workspace and its conversation at the latest turn")
                .kw(&["fork", "branch", "copy", "duplicate"]),
            );
        }
        cmds.push(
            Command::new(
                "reset-session",
                tr("palette_cmd_reset_session"),
                C::Agent,
                "reset",
                Effect::Run(Action::ResetSession(cs)),
            )
            .desc(tr("palette_cmd_reset_session_desc"))
            .kw(&["restart", "new", "clear"]),
        );
    }

    // -- Theme (one entry; opens the sub-menu) --
    cmds.push(
        Command::new(
            "change-theme",
            tr("palette_cmd_change_theme"),
            C::Theme,
            "theme",
            Effect::Mode(Mode::Theme),
        )
        .desc(crate::i18n::tf(
            "common",
            "palette_cmd_themes_available",
            &[("count", &cx.themes.choices().len())],
        ))
        .kw(&["theme", "color", "appearance", "dark", "light"]),
    );

    // -- Workspace --
    if let Some(repo) = &repo_id {
        cmds.push(
            Command::new(
                "create-workspace",
                tr("palette_cmd_create_workspace"),
                C::Workspace,
                "add",
                Effect::Run(Action::ShowNewWorkspace(Some(repo.clone()))),
            )
            .desc(tr("palette_cmd_create_workspace_desc"))
            .kw(&["new", "add", "worktree"]),
        );
    }
    cmds.push(
        Command::new(
            "new-factory",
            crate::i18n::t("factory", "create.menu"),
            C::Workspace,
            "workflow",
            Effect::Run(Action::Factory(
                crate::factory_state::FactoryAction::ShowSetup(repo_id.clone()),
            )),
        )
        .kw(&["factory", "lead", "agents", "board", "tasks", "new"]),
    );
    // -- Navigation --
    if ws.is_some() {
        cmds.push(
            Command::new(
                "open-file",
                tr("palette_cmd_open_file"),
                C::Navigation,
                "folder-open",
                Effect::Mode(Mode::Files),
            )
            .desc(tr("palette_cmd_open_file_desc"))
            .keys("mod+p")
            .kw(&["file", "open", "browse", "search", "viewer", "editor"]),
        );
    }
    cmds.push(
        Command::new(
            "switch-workspace",
            tr("palette_cmd_switch_workspace"),
            C::Navigation,
            "layers",
            Effect::Run(Action::OpenWorkspaceFinder),
        )
        .keys("mod+k")
        .kw(&["find", "search", "fuzzy"]),
    );
    // The repository's factories (also reachable from the
    // sidebar's factory group header).
    if let Some(repo) = repo_id
        .clone()
        .or_else(|| s.repos.first().map(|r| r.id.clone()))
    {
        cmds.push(
            Command::new(
                "open-portfolio",
                "Open Portfolio",
                C::Navigation,
                "workflow",
                Effect::Run(Action::Factory(
                    crate::factory_state::FactoryAction::OpenPortfolio(repo),
                )),
            )
            .desc("All factories in the current repository")
            .kw(&["factory", "factories", "portfolio", "board", "lead"]),
        );
    }
    // Every factory, by name (egui-only).
    let mut seen = std::collections::HashSet::new();
    for m in s.factory.members.values() {
        if m.role != claudette::model::MembershipRole::Lead || !seen.insert(m.factory_id.clone()) {
            continue;
        }
        cmds.push(
            Command::new(
                &format!("open-factory-{}", m.factory_id),
                format!("Open factory: {}", m.factory_name),
                C::Navigation,
                "workflow",
                Effect::Run(Action::Factory(
                    crate::factory_state::FactoryAction::OpenFactory {
                        factory_id: m.factory_id.clone(),
                        lead_workspace_id: m.lead_workspace_id.clone(),
                        tab: crate::factory_state::FactoryTab::Overview,
                    },
                )),
            )
            .kw(&["factory", "overview", "board"]),
        );
    }
    // egui-only: kept from the Phase 1 launcher (⌘T does the same).
    if let Some(ws) = &ws {
        cmds.push(
            Command::new(
                "new-chat",
                "New Chat Session",
                C::Workspace,
                "chat-new",
                Effect::Run(Action::NewSession(ws.clone())),
            )
            .kw(&["chat", "session", "tab", "new"]),
        );
    }

    // egui-only: SCM (`scm_state`).
    if let Some(repo) = repo_id
        .clone()
        .or_else(|| s.repos.first().map(|r| r.id.clone()))
    {
        let open = Action::Scm(crate::scm_state::ScmAction::OpenView(repo));
        cmds.push(
            Command::new(
                "open-issues-prs",
                "Open Issues & Pull Requests",
                C::Navigation,
                "issue",
                Effect::Run(open),
            )
            .desc("Open issues and pull requests in the current repository")
            .kw(&[
                "issues",
                "pull requests",
                "pr",
                "github",
                "gitlab",
                "project",
            ]),
        );
    }
    if let Some(ws) = &ws {
        use crate::scm_state::ScmAction;
        let pr = s.pr.get(ws);
        let live = pr.is_some_and(|p| matches!(p.state.as_deref(), Some("open" | "draft")));
        cmds.push(
            Command::new(
                "scm-refresh",
                "Refresh Pull Request Status",
                C::Workspace,
                "refresh",
                Effect::Run(Action::Scm(ScmAction::Refresh(ws.clone()))),
            )
            .kw(&["pr", "ci", "checks", "scm", "refresh"]),
        );
        if !live {
            cmds.push(
                Command::new(
                    "scm-create-pr",
                    "Create Pull Request",
                    C::Workspace,
                    "pull-request",
                    Effect::Run(Action::Scm(ScmAction::OpenCreate(ws.clone()))),
                )
                .kw(&["pr", "pull request", "merge request", "open"]),
            );
        }
        if pr.is_some_and(crate::backend::scm::mergeable) {
            cmds.push(
                Command::new(
                    "scm-merge-pr",
                    "Merge Pull Request",
                    C::Workspace,
                    "merge",
                    Effect::Run(Action::Scm(ScmAction::AskMerge(ws.clone()))),
                )
                .kw(&["pr", "merge", "land"]),
            );
        }
    }

    // egui-only: the dashboard has no other keyboard route.
    cmds.push(
        Command::new(
            "go-dashboard",
            "Go to Dashboard",
            C::Navigation,
            "dashboard",
            Effect::Run(Action::OpenDashboard),
        )
        .kw(&["home", "overview", "metrics"]),
    );
    {
        use crate::documents_state::{DocsAction, LibraryTab};
        cmds.push(
            Command::new(
                "open-documents",
                "Open Documents",
                C::Navigation,
                "docs",
                Effect::Run(Action::Documents(DocsAction::OpenLibrary(
                    LibraryTab::Documents,
                ))),
            )
            .kw(&["documents", "docs", "library", "pages", "reports"]),
        );
        cmds.push(
            Command::new(
                "open-decisions",
                "Open Decisions",
                C::Navigation,
                "check",
                Effect::Run(Action::Documents(DocsAction::OpenLibrary(
                    LibraryTab::Decisions,
                ))),
            )
            .kw(&["decisions", "decided", "adr", "documents"]),
        );
        cmds.push(
            Command::new(
                "open-scheduler",
                "Open Loops and Schedules",
                C::Navigation,
                "clock",
                Effect::Run(Action::Scheduler(crate::scheduler_state::SchedAction::Open)),
            )
            .kw(&[
                "loops",
                "schedules",
                "scheduler",
                "cron",
                "wakeup",
                "routines",
            ]),
        );
        if s.documents.pane.is_some() {
            cmds.push(
                Command::new(
                    "close-document-pane",
                    "Close Document",
                    C::Navigation,
                    "close",
                    Effect::Run(Action::Documents(DocsAction::Close(
                        crate::documents_state::Target::Pane,
                    ))),
                )
                .kw(&["document", "pane", "close"]),
            );
        }
    }

    // -- Settings --
    cmds.push(
        Command::new(
            "open-settings",
            tr("palette_cmd_open_settings"),
            C::Settings,
            "settings",
            Effect::Run(Action::OpenSettings),
        )
        .keys("mod+,")
        .kw(&["preferences", "config", "options"]),
    );
    cmds.push(
        Command::new(
            "open-usage",
            tr("palette_cmd_open_usage"),
            C::Settings,
            "usage",
            Effect::Run(Action::OpenUsage),
        )
        .kw(&[
            "usage",
            "limits",
            "quota",
            "plan",
            "codex",
            "antigravity",
            "claude",
        ]),
    );
    if let Some(repo) = repo_id {
        cmds.push(
            Command::new(
                "repo-settings",
                tr("palette_cmd_repo_settings"),
                C::Settings,
                "tools",
                Effect::RepositorySettings(repo),
            )
            .kw(&["repo", "project", "config"]),
        );
    }
    cmds.push(
        Command::new(
            "add-repository",
            tr("palette_cmd_add_repository"),
            C::Settings,
            "folder-new",
            Effect::Run(Action::Repo(crate::repo_ops::RepoAction::ShowAdd)),
        )
        .kw(&["repo", "project", "import"]),
    );
    cmds.push(
        Command::new(
            "add-remote",
            tr("palette_cmd_add_remote"),
            C::Settings,
            "web",
            Effect::Run(Action::Remote(
                crate::views::remote::RemoteAction::OpenRemote,
            )),
        )
        .kw(&["server", "remote", "connect"]),
    );
    // egui-only: the Help menu's Keyboard Shortcuts….
    cmds.push(
        Command::new(
            "keyboard-shortcuts",
            "Keyboard Shortcuts",
            C::Settings,
            "keyboard",
            Effect::Run(Action::Os(crate::os::OsAction::ShowShortcuts)),
        )
        .desc("Show every shortcut and its current binding")
        .keys("mod+/")
        .kw(&["keyboard", "shortcuts", "hotkeys", "keybindings", "help"]),
    );
    apply_live_shortcuts(&mut cmds, &s.os.keymap);
    cmds
}

/// A user theme credits its author in place of a description.
fn theme_description(author: Option<&str>, description: Option<String>) -> Option<String> {
    match author.filter(|a| !a.is_empty()) {
        Some(author) => Some(crate::i18n::tf(
            "common",
            "palette_theme_by_author",
            &[("author", &author)],
        )),
        None => description,
    }
}

/// One command per theme.
pub fn theme_commands(cx: &Inputs) -> Vec<Command> {
    cx.themes
        .choices()
        .into_iter()
        .map(|m| {
            let mut kw = vec!["theme".to_string(), "color".into(), "appearance".into()];
            kw.extend(m.name.to_lowercase().split_whitespace().map(str::to_string));
            Command {
                swatch: Some(cx.themes.get(&m.id).c.accent_primary),
                current: m.id == cx.current_theme,
                keywords: kw,
                description: theme_description(m.author.as_deref(), m.description),
                ..Command::new(
                    &format!("theme:{}", m.id),
                    m.name,
                    Category::Theme,
                    "theme",
                    Effect::Run(Action::SetThemeSlot {
                        dark: cx.dark_slot,
                        id: m.id,
                    }),
                )
            }
        })
        .collect()
}

/// One command per composer model.
pub fn model_commands(s: &AppState) -> Vec<Command> {
    let Some(cs) = s
        .selected_workspace
        .as_deref()
        .and_then(|w| workspace_session(s, w))
    else {
        return Vec::new();
    };
    let opts = options(s, &cs);
    let models = s.agents.models();
    let current = model_picker::find(&models, opts.model.as_deref(), opts.backend_id.as_deref());
    models
        .iter()
        .filter(|m| m.available())
        .map(|m| {
            let (id, label) = if let Some(provider) = &m.backend_id {
                (
                    format!("{provider}:{}", m.id),
                    format!("{} / {}", m.group, m.label),
                )
            } else {
                (m.id.clone(), m.label.clone())
            };
            let extra = m.extra_usage();
            let cmd = Command::new(
                &format!("model:{id}"),
                &label,
                Category::Agent,
                if extra { "cost" } else { "generate" },
                Effect::SetModel {
                    chat_session_id: cs.clone(),
                    model: m.clone(),
                },
            )
            .current(Some(m) == current)
            .kw(&["model", &label.to_lowercase()]);
            if extra {
                cmd.desc(tr("palette_extra_usage"))
            } else {
                cmd
            }
        })
        .collect()
}

fn is_codex(model: Option<&model_picker::PickerModel>, opts: &TurnOptions) -> bool {
    model.is_some_and(|m| m.group == "Codex")
        || matches!(
            opts.backend_id.as_deref(),
            Some("codex" | "experimental-codex")
        )
}

fn codex_level_key(id: &str) -> &'static str {
    match id {
        "low" => "effort_level_low",
        "medium" => "effort_level_medium",
        "high" => "effort_level_high",
        _ => "effort_level_xhigh",
    }
}

/// One command per effort level the composer sends.
pub fn effort_commands(s: &AppState) -> Vec<Command> {
    let Some(cs) = s
        .selected_workspace
        .as_deref()
        .and_then(|w| workspace_session(s, w))
    else {
        return Vec::new();
    };
    let opts = options(s, &cs);
    let models = s.agents.models();
    let model = model_picker::find(&models, opts.model.as_deref(), opts.backend_id.as_deref());
    let allowed = model_picker::efforts(model);
    let codex = is_codex(model, &opts);
    let current = opts
        .effort
        .as_deref()
        .filter(|e| allowed.contains(e))
        .unwrap_or(if codex { "high" } else { "auto" });
    let levels = [
        ("auto", "palette_effort_auto", "palette_effort_auto_desc"),
        ("low", "palette_effort_low", "palette_effort_low_desc"),
        (
            "medium",
            "palette_effort_medium",
            "palette_effort_medium_desc",
        ),
        ("high", "palette_effort_high", "palette_effort_high_desc"),
        ("xhigh", "palette_effort_xhigh", "palette_effort_xhigh_desc"),
        ("max", "palette_effort_max", "palette_effort_max_desc"),
    ];
    levels
        .iter()
        .filter(|(id, _, _)| {
            if *id == "auto" {
                !codex
            } else {
                allowed.contains(id)
            }
        })
        .map(|(id, label, desc)| {
            // Codex names its levels like the composer does, under "Intelligence".
            let (label, desc, kw) = if codex {
                let label = crate::i18n::t("chat", codex_level_key(id));
                let group = crate::i18n::t("chat", "codex_reasoning_effort");
                let set = crate::i18n::t("chat", "codex_set_reasoning_effort");
                let kw = vec![
                    group.to_lowercase(),
                    set.to_lowercase(),
                    "reasoning".into(),
                    label.to_lowercase(),
                ];
                (label, format!("{group}: {label}"), kw)
            } else {
                let label = tr(label);
                let kw = vec!["effort".into(), "reasoning".into(), label.to_lowercase()];
                (label, tr(desc).to_string(), kw)
            };
            let mut cmd = Command::new(
                &format!("effort:{id}"),
                label,
                Category::Agent,
                "usage",
                Effect::SetEffort {
                    chat_session_id: cs.clone(),
                    effort: (*id != "auto").then(|| id.to_string()),
                },
            )
            .current(*id == current)
            .desc(desc);
            cmd.keywords = kw;
            cmd
        })
        .collect()
}

/// The commands for `mode`, filtered by `query`.
pub fn filtered(s: &AppState, cx: &Inputs, mode: Mode, query: &str) -> Vec<Command> {
    let all = match mode {
        Mode::Main => build_commands(s, cx),
        Mode::Files => Vec::new(), // The file index has its own ranking and rows.
        Mode::Theme => theme_commands(cx),
        Mode::Model => model_commands(s),
        Mode::Effort => effort_commands(s),
    };
    if query.trim().is_empty() {
        return all;
    }
    crate::fuzzy::rank_commands(all, query, |c, q| c.score(q))
}

/// `grouped`: category sections for the unfiltered main list, one
/// "Results" section while searching, and a single unlabelled section in
/// sub-menus (whose headers the palette hides).
pub fn grouped(cmds: Vec<Command>, mode: Mode, query: &str) -> Vec<(String, Vec<Command>)> {
    if cmds.is_empty() {
        return Vec::new();
    }
    if mode == Mode::Theme {
        return vec![(tr("palette_select_theme").to_string(), cmds)];
    }
    if mode != Mode::Main {
        return vec![(String::new(), cmds)];
    }
    if !query.trim().is_empty() {
        return vec![(tr("palette_results").to_string(), cmds)];
    }
    Category::ORDER
        .iter()
        .filter_map(|cat| {
            let group: Vec<Command> = cmds
                .iter()
                .filter(|c| c.category == *cat)
                .cloned()
                .collect();
            (!group.is_empty()).then(|| (cat.label().to_string(), group))
        })
        .collect()
}

/// Apply a chosen command's effect.
pub fn run(s: &mut AppState, effect: Effect) {
    match effect {
        Effect::Run(a) => s.act(a),
        Effect::Mode(_) => {}
        Effect::Toast(msg) => s.toasts.push(ToastKind::Info, msg),
        Effect::RepositorySettings(repo) => crate::views::settings::open_at(
            s,
            &format!(
                "{}{repo}",
                crate::views::settings::registry::REPO_SECTION_PREFIX
            ),
        ),
        Effect::Editor {
            workspace_id,
            path,
            cmd,
        } => {
            let key = crate::editor::key(&workspace_id, &path);
            if let Some(doc) = s.docs.get_mut(&key) {
                doc.asked = Some(cmd);
            }
        }
        Effect::ToggleThinking(cs) => crate::views::chat::toggle_thinking(s, &cs),
        Effect::TogglePlan(cs) => chat::toggle_plan(s, &cs),
        Effect::ToggleFast(cs) => chat::toggle_fast(s, &cs),
        Effect::SetModel {
            chat_session_id,
            model,
        } => chat::set_model(s, &chat_session_id, &model),
        Effect::SetEffort {
            chat_session_id,
            effort,
        } => chat::set_effort(s, &chat_session_id, effort),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(reg: &ThemeRegistry) -> Inputs<'_> {
        Inputs {
            themes: reg,
            ui_font_size: 13.0,
            current_theme: "brink",
            dark_slot: true,
        }
    }

    #[test]
    fn default_view_starts_with_interface() {
        let s = AppState::default();
        let reg = ThemeRegistry::load();
        let groups = grouped(filtered(&s, &inputs(&reg), Mode::Main, ""), Mode::Main, "");
        let labels: Vec<&str> = groups.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(
            labels,
            ["Interface", "Theme", "Workspaces", "Navigation", "Settings"]
        );
        let ui: Vec<&str> = groups[0].1.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            ui,
            [
                "Toggle Sidebar",
                "Toggle Terminal",
                "Toggle Changes Panel",
                "Zoom In",
                "Zoom Out",
                "Reset Zoom",
                "Terminal: Zoom In",
                "Terminal: Zoom Out",
                "Terminal: Reset Zoom",
            ]
        );
        assert_eq!(groups[0].1[0].shortcut.as_deref(), Some("mod+b"));
    }

    #[test]
    fn search_is_flat_and_ranked() {
        let s = AppState::default();
        let reg = ThemeRegistry::load();
        let cmds = filtered(&s, &inputs(&reg), Mode::Main, "zoom");
        assert_eq!(cmds[0].name, "Zoom In");
        assert!(cmds.iter().all(|c| c.score("zoom") > 0));
        let groups = grouped(cmds, Mode::Main, "zoom");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, "Results");
        assert!(filtered(&s, &inputs(&reg), Mode::Main, "qqqq").is_empty());
    }

    #[test]
    fn theme_menu_lists_all_themes_and_marks_current() {
        let reg = ThemeRegistry::load();
        let cmds = theme_commands(&inputs(&reg));
        assert_eq!(cmds.len(), 14);
        assert_eq!(cmds.iter().filter(|c| c.current).count(), 1);
        let s = AppState::default();
        let ranked = filtered(&s, &inputs(&reg), Mode::Theme, "rosé pine dawn");
        assert_eq!(ranked[0].name, "Rosé Pine Dawn");
    }

    #[test]
    fn theme_menu_includes_user_themes() {
        let mut reg = ThemeRegistry::load();
        let ocean = crate::theme::user::parse_theme_file(
            r##"{"id":"ocean","name":"Ocean","description":"Seaside","colors":{"color-scheme":"dark","app-bg":"#102030","sidebar-bg":"#203040","text-primary":"#f0f0f0","accent-primary":"#ff8800"}}"##, "ocean").unwrap();
        reg.set_user_themes(vec![ocean]);
        let cmds = theme_commands(&inputs(&reg));
        let command = cmds.iter().find(|cmd| cmd.name == "Ocean").unwrap();
        assert_eq!(command.description.as_deref(), Some("Seaside"));
        let cx = Inputs {
            dark_slot: false,
            ..inputs(&reg)
        };
        let ocean = theme_commands(&cx).pop().unwrap();
        assert!(
            matches!(ocean.effect, Effect::Run(Action::SetThemeSlot { dark: false, id }) if id == "ocean")
        );
    }

    #[test]
    fn theme_rows_credit_the_author_and_carry_a_header() {
        let credited = theme_description(Some("Ada"), Some("d".into()));
        assert_eq!(credited.as_deref(), Some("by Ada"));
        assert_eq!(
            theme_description(None, Some("d".into())).as_deref(),
            Some("d")
        );
        let reg = ThemeRegistry::load();
        let groups = grouped(theme_commands(&inputs(&reg)), Mode::Theme, "");
        assert_eq!(groups[0].0, "Select a Theme");
    }

    #[test]
    fn keycaps_follow_format_binding_parts() {
        assert_eq!(keycaps("mod+shift+=", true), ["⌘⇧="]);
        assert_eq!(keycaps("mod+`", true), ["⌘`"]);
        assert_eq!(keycaps("mod+b", false), ["Ctrl", "B"]);
        assert_eq!(keycaps("shift+tab", true), ["⇧Tab"]);
    }

    #[test]
    fn workspace_actions_dispatch_to_the_selected_chat_and_terminal() {
        let mut s = AppState {
            selected_workspace: Some("ws".into()),
            ..Default::default()
        };
        s.sessions.insert(
            "ws".into(),
            vec![crate::state::tests_support::session("cs", "ws")],
        );
        let reg = ThemeRegistry::load();
        let commands = build_commands(&s, &inputs(&reg));
        let effect = |id: &str| &commands.iter().find(|c| c.id == id).unwrap().effect;
        assert!(
            matches!(effect("reset-session"), Effect::Run(Action::ResetSession(id)) if id=="cs")
        );
        assert!(
            matches!(effect("show-claudette-terminal"),Effect::Run(Action::Terminal(crate::terminal::TermAction::ShowTranscript(id))) if id=="ws")
        );
        s.settings
            .insert("claudette_terminal_enabled".into(), "false".into());
        assert!(
            !build_commands(&s, &inputs(&reg))
                .iter()
                .any(|c| c.id == "show-claudette-terminal")
        );
    }

    #[test]
    fn palette_and_composer_share_models_capabilities_and_persistence() {
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        s.sessions.insert(
            "w".into(),
            vec![crate::state::tests_support::session("cs", "w")],
        );
        let reg = ThemeRegistry::load();
        let fast = |s: &AppState| {
            build_commands(s, &inputs(&reg))
                .into_iter()
                .find(|c| c.id == "toggle-fast")
        };
        assert!(fast(&s).is_none());
        assert!(effort_commands(&s).iter().any(|c| c.id == "effort:max"));
        let pinned = model_commands(&s)
            .into_iter()
            .find(|c| c.id == "model:claude-opus-5-5")
            .unwrap()
            .effect;
        run(&mut s, pinned);
        let toggle = fast(&s).unwrap().effect;
        run(&mut s, toggle);
        assert!(fast(&s).is_some());
        assert_eq!(s.settings["fast_mode:cs"], "true");
        assert!(effort_commands(&s).iter().any(|c| c.id == "effort:max"));
        let select = |s: &AppState, id: &str| {
            model_commands(s)
                .into_iter()
                .find(|c| c.id == id)
                .unwrap()
                .effect
        };
        let fable = select(&s, "model:claude-fable-5-2");
        run(&mut s, fable);
        assert_eq!(s.settings["model:cs"], "claude-fable-5-2");
        assert_eq!(
            model_commands(&s)
                .into_iter()
                .find(|cmd| cmd.current)
                .unwrap()
                .id,
            "model:claude-fable-5-2"
        );
        let haiku = select(&s, "model:haiku");
        run(&mut s, haiku);
        assert!(
            !build_commands(&s, &inputs(&reg))
                .iter()
                .any(|c| c.id == "set-effort")
        );
        assert!(fast(&s).is_none());
        assert_eq!(s.settings["fast_mode:cs"], "false");
        assert_eq!(effort_commands(&s).len(), 1);
        assert_eq!(effort_commands(&s)[0].id, "effort:auto");
    }

    #[test]
    fn effects_apply_to_state() {
        let mut s = AppState::default();
        run(&mut s, Effect::RepositorySettings("fixture".into()));
        assert_eq!(s.view, crate::state::View::Settings);
        assert_eq!(s.settings_ui.section, "repo:fixture");
        let before = s.composer("cs").options.thinking;
        run(&mut s, Effect::ToggleThinking("cs".into()));
        assert_eq!(s.composer("cs").options.thinking, !before);
        assert!(s.composer("cs").dirty_options);
        assert_eq!(s.settings["thinking_enabled:cs"], (!before).to_string());
        run(&mut s, Effect::TogglePlan("cs".into()));
        assert!(s.composer("cs").options.plan_mode);
        assert_eq!(s.settings["plan_mode:cs"], "true");
        run(
            &mut s,
            Effect::SetEffort {
                chat_session_id: "cs".into(),
                effort: Some("high".into()),
            },
        );
        assert_eq!(s.composer("cs").options.effort.as_deref(), Some("high"));
        assert_eq!(s.settings["effort_level:cs"], "high");
        run(
            &mut s,
            Effect::Toast("Open a workspace to use its terminal."),
        );
        assert!(!s.toasts.is_empty());
        run(&mut s, Effect::Run(Action::ToggleLeft));
        assert!(matches!(s.actions.last(), Some(Action::ToggleLeft)));
    }

    #[test]
    fn navigation_leads_with_its_commands_and_opens_the_fuzzy_finder() {
        let s = AppState {
            selected_workspace: Some("ws".into()),
            ..Default::default()
        };
        let reg = ThemeRegistry::load();
        let cmds = build_commands(&s, &inputs(&reg));
        let nav: Vec<&Command> = cmds
            .iter()
            .filter(|c| c.category == Category::Navigation)
            .collect();
        assert_eq!(
            (&*nav[0].id, &*nav[1].id),
            ("open-file", "switch-workspace")
        );
        assert!(matches!(
            nav[1].effect,
            Effect::Run(Action::OpenWorkspaceFinder)
        ));
    }

    #[test]
    fn codex_sessions_hide_thinking_and_name_levels_as_intelligence() {
        let mut s = AppState {
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        s.sessions.insert(
            "w".into(),
            vec![crate::state::tests_support::session("cs", "w")],
        );
        s.composer("cs").options.backend_id = Some("codex".into());
        let reg = ThemeRegistry::load();
        let cmds = build_commands(&s, &inputs(&reg));
        assert!(!cmds.iter().any(|c| c.id == "toggle-thinking"));
        let levels = effort_commands(&s);
        let high = levels.iter().find(|c| c.id == "effort:high").unwrap();
        assert!(high.current);
        assert_eq!(high.description.as_deref(), Some("Intelligence: High"));
        assert!(high.keywords.iter().any(|k| k == "intelligence"));
        assert!(!levels.iter().any(|c| c.id == "effort:auto"));
    }
}
