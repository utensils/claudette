//! UI-thread factory state:
//! loaded snapshots, the open tab per factory, the task drawer, inline
//! forms, the setup sheet and recipe drafts, plus the reducer for
//! [`FactoryUpdate`]s and the [`FactoryAction`]s views emit.
//!
//! Nothing here is persisted: tabs, drafts and forms are UI-only, as the
//! root `AGENTS.md` requires.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use claudette::model::factory_proposal::FactoryProposal;
use claudette::model::{DeliveryMode, FactoryPermissions, MembershipRole, Recipe, TaskRisk};

use crate::backend::factory::{
    FactoryCmd, FactoryUpdate, Member, Portfolio, SetupDefaults, Snapshot, TaskDetail,
};
use crate::backend::{Command, ToastKind};
use crate::state::{AppState, View};

/// How often a visible factory re-reads while open.
pub const REFRESH: Duration = Duration::from_secs(15);
/// The portfolio's poll.
pub const PORTFOLIO_REFRESH: Duration = Duration::from_secs(30);

/// The factory frame's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FactoryTab {
    #[default]
    Overview,
    Board,
    Tracks,
    ReviewLoop,
    Proposals,
    Recipe,
    Report,
    Chat,
}

impl FactoryTab {
    pub const ALL: [FactoryTab; 8] = [
        FactoryTab::Overview,
        FactoryTab::Board,
        FactoryTab::Tracks,
        FactoryTab::ReviewLoop,
        FactoryTab::Proposals,
        FactoryTab::Recipe,
        FactoryTab::Report,
        FactoryTab::Chat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => crate::i18n::t("factory", "tabs.overview"),
            Self::Board => crate::i18n::t("factory", "tabs.board"),
            Self::Tracks => crate::i18n::t("factory", "tabs.tracks"),
            Self::ReviewLoop => crate::i18n::t("factoryLoop", "title"),
            Self::Proposals => "Proposals",
            Self::Recipe => crate::i18n::t("factory", "create.recipe"),
            Self::Report => crate::i18n::t("factory", "tabs.dashboard"),
            Self::Chat => crate::i18n::t("factory", "tabs.chat"),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Board => "board",
            Self::Tracks => "tracks",
            Self::ReviewLoop => "review_loop",
            Self::Proposals => "proposals",
            Self::Recipe => "recipe",
            Self::Report => "report",
            Self::Chat => "chat",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == s)
    }
}

/// A read that may be loading, failed, or loaded (keeping the last good
/// data across a failed refresh).
#[derive(Debug, Clone)]
pub struct Loaded<T> {
    pub data: Option<T>,
    pub error: Option<String>,
    pub loading: bool,
    pub at: Option<Instant>,
    refresh_after_load: bool,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self {
            data: None,
            error: None,
            loading: false,
            at: None,
            refresh_after_load: false,
        }
    }
}

impl<T> Loaded<T> {
    /// Due for a (re)load: never loaded, or older than `every`.
    pub fn due(&self, every: Duration) -> bool {
        !self.loading && self.at.is_none_or(|at| at.elapsed() >= every)
    }

    fn invalidate(&mut self) {
        self.at = None;
        self.refresh_after_load = self.loading;
    }

    fn settle(&mut self, result: Result<T, String>) {
        self.loading = false;
        self.at = (!std::mem::take(&mut self.refresh_after_load)).then(Instant::now);
        match result {
            Ok(d) => {
                self.data = Some(d);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }
}

/// The slide-over task drawer.
#[derive(Debug, Clone, Default)]
pub struct Drawer {
    pub factory_id: String,
    pub task_id: String,
    pub detail: Loaded<Box<TaskDetail>>,
    pub change_note: String,
    pub changes_open: bool,
    pub restart_reason: String,
    pub restart_open: bool,
    pub editing: Option<TaskEdit>,
}

/// The drawer's backlog edit form.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskEdit {
    pub title: String,
    pub spec: String,
    pub acceptance: String,
    pub out_of_scope: String,
    pub hot_files: String,
    pub risk: Option<TaskRisk>,
}

/// The new-task form.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewTaskDraft {
    pub title: String,
    pub spec: String,
    pub acceptance: String,
    pub risky: bool,
}

impl NewTaskDraft {
    /// `create_factory_task` input: trimmed title, acceptance one per line.
    pub fn to_new_task(&self, factory_id: &str) -> claudette::factory::state::NewTask {
        claudette::factory::state::NewTask {
            factory_id: factory_id.to_string(),
            title: self.title.trim().to_string(),
            spec: self.spec.clone(),
            acceptance: lines(&self.acceptance),
            risk: Some(if self.risky {
                TaskRisk::Risky
            } else {
                TaskRisk::Routine
            }),
            ..Default::default()
        }
    }
}

/// Non-empty trimmed lines.
pub fn lines(s: &str) -> Vec<String> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

mod draft;

pub use claudette::factory::state::NewTask as DraftTask;

/// The setup sheet.
#[derive(Debug, Clone, Default)]
pub struct SetupSheet {
    estimate: draft::EstimateCache,
    pub focus_name: bool,
    pub validation_step: Option<usize>,
    pub step: usize,
    pub repo_id: Option<String>,
    pub name: String,
    pub goal: String,
    pub tasks: Vec<DraftTask>,
    pub new_task: String,
    pub max_workers: String,
    pub budget: String,
    pub delivery: DeliveryMode,
    pub integration_branch: String,
    pub permissions: FactoryPermissions,
    pub defaults: Loaded<Box<SetupDefaults>>,
    /// `None` until the user edits it: the defaults' recipe is used.
    pub recipe: Option<Recipe>,
    pub recipe_label: Option<String>,
    pub show_recipe: bool,
    pub proposal_id: Option<String>,
    pub source_chat_session_id: Option<String>,
    pub submitting: bool,
    pub error: Option<String>,
}

impl SetupSheet {
    pub fn new(repo_id: Option<String>) -> Self {
        Self {
            repo_id,
            focus_name: true,
            max_workers: String::new(),
            ..Default::default()
        }
    }

    /// Prefill from an agent's `propose_factory` card.
    pub fn from_proposal(p: &FactoryProposal) -> Self {
        let mut s = Self::new(Some(p.repository_id.clone()));
        s.name = p.payload.name.clone().unwrap_or_default();
        s.goal = p.payload.goal.clone();
        s.tasks = claudette::factory::proposal::proposed_tasks(&p.payload);
        if let Some(n) = p.payload.max_workers {
            s.max_workers = n.to_string();
        }
        s.proposal_id = Some(p.id.clone());
        s.source_chat_session_id = Some(p.chat_session_id.clone());
        s
    }

    /// The recipe the factory would get.
    pub fn effective_recipe(&self) -> Option<&Recipe> {
        self.recipe
            .as_ref()
            .or_else(|| self.defaults.data.as_ref().map(|d| &d.recipe))
    }

    /// Field problems, in step order (`validate_factory_setup`'s field
    /// errors). Each is `(step, message)`.
    pub fn problems(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        if self.repo_id.is_none() {
            out.push((
                0,
                crate::i18n::t("factory", "create.error_no_project").to_string(),
            ));
        }
        if self.name.trim().is_empty() {
            out.push((
                0,
                crate::i18n::t("factory", "create.error_name").to_string(),
            ));
        }
        for issue in claudette::factory::setup::task_issues(&self.kept_tasks()) {
            out.push((1, issue.message));
        }
        if self.workers().is_none() {
            out.push((
                2,
                crate::i18n::t("factory", "create.error_workers").to_string(),
            ));
        }
        if self.budget_usd().is_err() {
            out.push((
                2,
                crate::i18n::t("factory", "create.error_budget_zero").to_string(),
            ));
        }
        if self.delivery == DeliveryMode::IntegrationBranch
            && !self.integration_branch.trim().is_empty()
            && let Err(e) = claudette::factory::state::check_delivery_options(
                self.delivery,
                Some(self.integration_branch.trim()),
                self.defaults
                    .data
                    .as_ref()
                    .and_then(|d| d.base_branch.as_deref()),
            )
        {
            out.push((2, e.to_string()));
        }
        if let Some(r) = self.effective_recipe() {
            for issue in claudette::factory::recipe::validate_recipe(r) {
                if !issue.is_warning() {
                    out.push((2, crate::views::factory::model::recipe_issue_text(&issue)));
                }
            }
        }
        out
    }

    pub fn workers(&self) -> Option<i64> {
        let raw = self.max_workers.trim();
        if raw.is_empty() {
            return Some(
                self.defaults
                    .data
                    .as_ref()
                    .map(|d| d.max_workers)
                    .unwrap_or(crate::backend::factory::create::DEFAULT_MAX_WORKERS),
            );
        }
        raw.parse::<i64>().ok().filter(|n| *n >= 1)
    }

    pub fn budget_usd(&self) -> Result<Option<f64>, ()> {
        let raw = self.budget.trim().trim_start_matches('$');
        if raw.is_empty() {
            return Ok(None);
        }
        match raw.parse::<f64>() {
            Ok(v) if v.is_finite() && v >= 0.0 => Ok(Some(v)),
            _ => Err(()),
        }
    }

    /// The creation input, or the first problem.
    pub fn to_input(
        &self,
        start: bool,
    ) -> Result<crate::backend::factory::CreateInput, (usize, String)> {
        if let Some(p) = self.problems().into_iter().next() {
            return Err(p);
        }
        let recipe = self
            .effective_recipe()
            .cloned()
            .ok_or((2, "The recipe is still loading.".to_string()))?;
        let tasks = self.kept_tasks();
        Ok(crate::backend::factory::CreateInput {
            repo_id: self.repo_id.clone().unwrap_or_default(),
            name: self.name.trim().to_string(),
            goal: self.goal.trim().to_string(),
            recipe,
            max_workers: self.workers().unwrap_or(1),
            budget_usd: self.budget_usd().ok().flatten(),
            permissions: self.permissions.clone(),
            delivery_mode: self.delivery,
            integration_branch: Some(self.integration_branch.trim().to_string())
                .filter(|b| !b.is_empty() && self.delivery == DeliveryMode::IntegrationBranch),
            tasks,
            proposal_id: self.proposal_id.clone(),
            source_chat_session_id: self.source_chat_session_id.clone(),
            start,
        })
    }
}

/// An unsaved recipe edit (`recipeDrafts[factoryId]`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeDraft {
    pub recipe: Recipe,
    /// The factory recipe the draft started from, to spot a change made
    /// elsewhere while editing.
    pub base: Recipe,
    pub template_name: String,
    pub permissions: FactoryPermissions,
    pub max_workers: String,
    pub budget: String,
    pub notice: Option<String>,
}

impl RecipeDraft {
    pub fn from_factory(f: &claudette::model::Factory) -> Self {
        Self {
            recipe: f.recipe.clone(),
            base: f.recipe.clone(),
            template_name: String::new(),
            permissions: f.permissions.clone(),
            max_workers: f.max_workers.to_string(),
            budget: f.budget_usd.map(|b| b.to_string()).unwrap_or_default(),
            notice: None,
        }
    }

    /// The settings patch for what changed, or the first field problem.
    pub fn patch(
        &self,
        f: &claudette::model::Factory,
    ) -> Result<claudette::factory::state::FactorySettingsPatch, String> {
        let mut p = claudette::factory::state::FactorySettingsPatch::default();
        if self.recipe != f.recipe {
            p.recipe = Some(self.recipe.clone());
        }
        if self.permissions != f.permissions {
            p.permissions = Some(self.permissions.clone());
        }
        let workers = self
            .max_workers
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 1)
            .ok_or(crate::i18n::t("factory", "create.error_workers"))?;
        if workers != f.max_workers {
            p.max_workers = Some(workers);
        }
        let raw = self.budget.trim().trim_start_matches('$');
        let budget = if raw.is_empty() {
            None
        } else {
            Some(
                raw.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .ok_or(crate::i18n::t("factory", "create.error_budget_zero"))?,
            )
        };
        if budget != f.budget_usd {
            p.budget_usd = Some(budget);
        }
        Ok(p)
    }

    pub fn dirty(&self, f: &claudette::model::Factory) -> bool {
        self.patch(f)
            .map(|p| p != claudette::factory::state::FactorySettingsPatch::default())
            .unwrap_or(true)
    }
}

/// Inline owner forms keyed by need item / task (request changes, notes).
#[derive(Debug, Clone, Default)]
pub struct InlineNote {
    pub open: bool,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct FactoryUi {
    /// Workspace id → factory membership.
    pub members: HashMap<String, Member>,
    /// Chat sessions that have (or had) a review or merge-review run.
    pub review_sessions: HashSet<String>,
    /// The repository the Portfolio view shows.
    pub portfolio_repo: Option<String>,
    pub portfolios: HashMap<String, Loaded<Arc<Portfolio>>>,
    pub dashboard: Loaded<Arc<Portfolio>>,
    pub snapshots: HashMap<String, Loaded<Arc<Snapshot>>>,
    pub tabs: HashMap<String, FactoryTab>,
    pub drawer: Option<Drawer>,
    /// Factory id → open "New task" form.
    pub new_task: HashMap<String, NewTaskDraft>,
    pub setup: Option<SetupSheet>,
    pub recipe_drafts: HashMap<String, RecipeDraft>,
    /// What a new factory in each repository would start from, for the
    /// recipe's origin line.
    pub repo_recipes: HashMap<String, (Recipe, crate::backend::factory::RecipeSource)>,
    pub notes: HashMap<String, InlineNote>,
    /// Factory id → the last refused owner action.
    pub refused: HashMap<String, String>,
    pub done_expanded: HashSet<String>,
    /// The Tracks layout: by task (true) or by worker, the default.
    pub tracks_by_task: bool,
    /// Factory id → the open "Link PR" field's text.
    pub link_pr: HashMap<String, String>,
    pub prompts: prompts::Editors,
    /// The proposal cards in chats.
    pub chat: crate::views::chat::proposal_card::Proposals,
}

pub mod prompts;

impl FactoryUi {
    pub fn member(&self, workspace_id: &str) -> Option<&Member> {
        self.members.get(workspace_id)
    }

    pub fn tab(&self, factory_id: &str) -> FactoryTab {
        self.tabs.get(factory_id).copied().unwrap_or_default()
    }

    /// Shared, so that a view's copy for the frame costs nothing.
    pub fn snapshot(&self, factory_id: &str) -> Option<&Arc<Snapshot>> {
        self.snapshots.get(factory_id)?.data.as_ref()
    }

    /// Ask for a snapshot if it is missing or stale.
    pub fn want_snapshot(&mut self, factory_id: &str, every: Duration) -> Option<Command> {
        let l = self.snapshots.entry(factory_id.to_string()).or_default();
        if !l.due(every) {
            return None;
        }
        l.loading = true;
        Some(Command::Factory(FactoryCmd::LoadFactory {
            factory_id: factory_id.to_string(),
        }))
    }

    /// A lead's workspace opens on Overview by default. Jumps to a
    /// pending chat must also select the lead's chat tab.
    pub fn reveal_chat(&mut self, ws: &str, expanded: &mut HashSet<String>) {
        if let Some(m) = self.members.get(ws) {
            if m.role == MembershipRole::Lead {
                self.tabs.insert(m.factory_id.clone(), FactoryTab::Chat);
            } else {
                expanded.insert(m.factory_id.clone());
            }
        }
    }

    pub fn has_live_factories(&self) -> bool {
        use claudette::model::FactoryStatus::{Active, Paused};
        self.members
            .values()
            .any(|m| matches!(m.status, Active | Paused))
    }

    fn portfolio_mut(&mut self, repo_id: Option<&str>) -> &mut Loaded<Arc<Portfolio>> {
        match repo_id {
            Some(id) => self.portfolios.entry(id.to_owned()).or_default(),
            None => &mut self.dashboard,
        }
    }

    pub fn want_portfolio(&mut self, repo_id: Option<&str>, every: Duration) -> Option<Command> {
        let l = self.portfolio_mut(repo_id);
        if !l.due(every) {
            return None;
        }
        l.loading = true;
        Some(Command::Factory(FactoryCmd::LoadPortfolio {
            repo_id: repo_id.map(str::to_owned),
        }))
    }

    /// Worker workspaces of a factory (for the worker chat switcher).
    pub fn workers_of(&self, factory_id: &str) -> Vec<(&String, &Member)> {
        let mut v: Vec<_> = self
            .members
            .iter()
            .filter(|(_, m)| m.factory_id == factory_id && m.role == MembershipRole::Worker)
            .collect();
        v.sort_by(|a, b| a.1.task_title.cmp(&b.1.task_title));
        v
    }
}

/// What views ask for; folded by [`apply`].
#[derive(Debug, Clone)]
pub enum FactoryAction {
    OpenPortfolio(String),
    /// Select the factory's lead workspace on `tab`.
    OpenFactory {
        factory_id: String,
        lead_workspace_id: String,
        tab: FactoryTab,
    },
    SetTab {
        factory_id: String,
        tab: FactoryTab,
    },
    OpenTask {
        factory_id: String,
        task_id: String,
    },
    CloseDrawer,
    /// Jump to a worker's (or the lead's) chat.
    OpenSession {
        workspace_id: String,
        chat_session_id: Option<String>,
    },
    /// Open a chat by session id alone (resolved through loaded sessions).
    OpenSessionById(String),
    ShowSetup(Option<String>),
    AcceptProposal(Box<FactoryProposal>),
    /// A factory mutation or read, sent as-is.
    Run(FactoryCmd),
    Refresh(String),
}

/// Fold a view action into state.
pub fn apply(s: &mut AppState, a: FactoryAction) {
    match a {
        FactoryAction::OpenPortfolio(repo_id) => {
            s.factory.portfolio_repo = Some(repo_id.clone());
            s.view = View::Portfolio;
            s.selected_workspace = None;
            s.factory.drawer = None;
            if let Some(c) = s.factory.want_portfolio(Some(&repo_id), Duration::ZERO) {
                s.send(c);
            }
        }
        FactoryAction::OpenFactory {
            factory_id,
            lead_workspace_id,
            tab,
        } => {
            s.factory.tabs.insert(factory_id.clone(), tab);
            // Opening a factory unfolds its group in the sidebar.
            s.sidebar.expanded.insert(factory_id.clone());
            if s.workspace(&lead_workspace_id).is_some() {
                s.select_workspace(&lead_workspace_id);
            } else {
                s.toasts.push(
                    ToastKind::Error,
                    "The factory's lead workspace is not loaded here.",
                );
            }
            if let Some(c) = s.factory.want_snapshot(&factory_id, Duration::ZERO) {
                s.send(c);
            }
        }
        FactoryAction::SetTab { factory_id, tab } => {
            s.factory.tabs.insert(factory_id.clone(), tab);
            if let Some(c) = s.factory.want_snapshot(&factory_id, REFRESH) {
                s.send(c);
            }
        }
        FactoryAction::OpenTask {
            factory_id,
            task_id,
        } => {
            let mut d = Drawer {
                factory_id: factory_id.clone(),
                task_id: task_id.clone(),
                ..Default::default()
            };
            d.detail.loading = true;
            s.factory.drawer = Some(d);
            s.send(Command::Factory(FactoryCmd::LoadTask {
                factory_id,
                task_id,
            }));
        }
        FactoryAction::CloseDrawer => s.factory.drawer = None,
        FactoryAction::OpenSession {
            workspace_id,
            chat_session_id,
        } => {
            if s.workspace(&workspace_id).is_none() {
                s.toasts.push(
                    ToastKind::Info,
                    crate::i18n::t("factoryOverview", "needs.no_session"),
                );
                return;
            }
            if let Some(m) = s.factory.members.get(&workspace_id).cloned()
                && m.role == MembershipRole::Lead
            {
                s.factory.tabs.insert(m.factory_id, FactoryTab::Chat);
            }
            s.select_workspace(&workspace_id);
            if let Some(cs) = chat_session_id {
                s.act(crate::state::Action::SelectSession {
                    workspace_id,
                    chat_session_id: cs,
                });
            }
        }
        FactoryAction::OpenSessionById(cs) => {
            let ws = s
                .sessions
                .iter()
                .find(|(_, v)| v.iter().any(|c| c.id == cs))
                .map(|(w, _)| w.clone());
            match ws {
                Some(workspace_id) => apply(
                    s,
                    FactoryAction::OpenSession {
                        workspace_id,
                        chat_session_id: Some(cs),
                    },
                ),
                None => s.toasts.push(
                    ToastKind::Info,
                    crate::i18n::t("factoryOverview", "needs.no_session"),
                ),
            }
        }
        FactoryAction::ShowSetup(repo_id) => {
            let repo_id = repo_id
                .or_else(|| {
                    s.factory
                        .portfolio_repo
                        .clone()
                        .filter(|_| s.view == View::Portfolio)
                })
                .or_else(|| {
                    s.selected_local()
                        .map(|w| w.repository_id.clone())
                        .or_else(|| s.repos.first().map(|r| r.id.clone()))
                });
            open_setup(s, SetupSheet::new(repo_id));
        }
        FactoryAction::AcceptProposal(p) => open_setup(s, SetupSheet::from_proposal(&p)),
        FactoryAction::Run(cmd) => {
            if let FactoryCmd::Create(_) = &cmd
                && let Some(sheet) = &mut s.factory.setup
            {
                sheet.submitting = true;
                sheet.error = None;
            }
            s.send(Command::Factory(cmd));
        }
        FactoryAction::Refresh(factory_id) => {
            if let Some(c) = s.factory.want_snapshot(&factory_id, Duration::ZERO) {
                s.send(c);
            }
        }
    }
}

fn open_setup(s: &mut AppState, mut sheet: SetupSheet) {
    s.factory.prompts.forget("setup");
    if let Some(repo) = &sheet.repo_id {
        sheet.defaults.loading = true;
        s.send(Command::Factory(FactoryCmd::LoadSetup {
            repo_id: repo.clone(),
        }));
    }
    s.factory.setup = Some(sheet);
}

/// Fold one backend update into state.
pub fn apply_update(s: &mut AppState, u: FactoryUpdate) {
    match u {
        FactoryUpdate::Memberships(m) => {
            if s.factory.members != m {
                s.factory.dashboard.invalidate();
                s.factory.members = m;
            }
        }
        FactoryUpdate::ReviewSessions(ids) => s.factory.review_sessions = ids,
        FactoryUpdate::Portfolio { repo_id, result } => {
            s.factory.portfolio_mut(repo_id.as_deref()).settle(result);
        }
        FactoryUpdate::Snapshot { factory_id, result } => {
            // A generic factory change can be a run or task update. Advance the
            // recipe baseline only once the backend reflects the edited recipe.
            if let Ok(snap) = &result
                && let Some(d) = s.factory.recipe_drafts.get_mut(&factory_id)
                && d.recipe == snap.factory.recipe
            {
                d.base.clone_from(&d.recipe);
                if !d.dirty(&snap.factory) && d.template_name.is_empty() {
                    s.factory.recipe_drafts.remove(&factory_id);
                }
            }
            s.factory
                .snapshots
                .entry(factory_id)
                .or_default()
                .settle(result.map(Arc::from));
        }
        FactoryUpdate::Task {
            factory_id,
            task_id,
            result,
        } => {
            if let Some(d) = &mut s.factory.drawer
                && d.factory_id == factory_id
                && d.task_id == task_id
            {
                d.detail.settle(result);
            }
        }
        FactoryUpdate::Setup { repo_id, result } => {
            if let Ok(d) = &result {
                s.factory
                    .repo_recipes
                    .insert(repo_id.clone(), (d.recipe.clone(), d.source));
            }
            if let Some(sheet) = &mut s.factory.setup
                && sheet.repo_id.as_deref() == Some(repo_id.as_str())
            {
                if let Ok(d) = &result {
                    if sheet.max_workers.is_empty() {
                        sheet.max_workers = d.max_workers.to_string();
                    }
                    sheet.delivery = d.delivery_mode;
                    s.settings_ui.workspace.factories.templates = Some(d.templates.clone());
                }
                sheet.estimate = Default::default();
                sheet.defaults.settle(result);
            }
        }
        FactoryUpdate::Created {
            factory, workspace, ..
        } => {
            s.factory.setup = None;
            if s.workspace(&workspace.id).is_none() {
                s.workspaces.push(*workspace.clone());
            }
            s.send(Command::Factory(FactoryCmd::LoadMemberships));
            if let Some(repo) = s.factory.portfolio_repo.clone() {
                s.factory.portfolios.entry(repo.clone()).or_default().at = None;
            }
            apply(
                s,
                FactoryAction::OpenFactory {
                    factory_id: factory.id.clone(),
                    lead_workspace_id: workspace.id.clone(),
                    tab: FactoryTab::Overview,
                },
            );
        }
        FactoryUpdate::CreateFailed(e) => {
            if let Some(sheet) = &mut s.factory.setup {
                sheet.submitting = false;
                sheet.error = Some(e);
            } else {
                s.toasts.push(ToastKind::Error, e);
            }
        }
        FactoryUpdate::Changed { factory_id } => {
            s.factory.dashboard.invalidate();
            s.factory.refused.remove(&factory_id);
            if let Some(c) = s.factory.want_snapshot(&factory_id, Duration::ZERO) {
                s.send(c);
            } else if let Some(l) = s.factory.snapshots.get_mut(&factory_id) {
                // A load is in flight from before the change: read again
                // once it lands.
                l.invalidate();
            }
            let mut reload_task = None;
            if let Some(d) = &mut s.factory.drawer
                && d.factory_id == factory_id
            {
                d.changes_open = false;
                d.change_note.clear();
                d.restart_open = false;
                d.restart_reason.clear();
                d.editing = None;
                reload_task = Some(d.task_id.clone());
            }
            if let Some(task_id) = reload_task {
                s.send(Command::Factory(FactoryCmd::LoadTask {
                    factory_id: factory_id.clone(),
                    task_id,
                }));
            }
            s.factory.notes.retain(|k, _| !k.starts_with(&factory_id));
            s.send(Command::Factory(FactoryCmd::LoadMemberships));
            if let Some(repo) = s.factory.portfolio_repo.clone()
                && let Some(c) = s.factory.want_portfolio(Some(&repo), Duration::ZERO)
            {
                s.send(c);
            }
        }
        FactoryUpdate::Refused { factory_id, error } => {
            if let Some(id) = factory_id {
                s.factory.refused.insert(id, error);
            }
        }
        FactoryUpdate::Templates(list) => s.settings_ui.workspace.factories.templates = Some(list),
        FactoryUpdate::PromptsChecked {
            editor,
            ticket,
            result,
        } => s.factory.prompts.settle(&editor, ticket, result),
        FactoryUpdate::ChatProposals {
            chat_session_id,
            list,
        } => {
            s.factory.chat.lists.insert(chat_session_id, list);
        }
        FactoryUpdate::ProposalDismissed { repo_id, id } => {
            s.factory.chat.requested.clear();
            if let Some(p) = s
                .factory
                .portfolios
                .get_mut(&repo_id)
                .and_then(|l| l.data.as_mut())
            {
                Arc::make_mut(p).proposals.retain(|x| x.id != id);
            }
            for l in s.factory.snapshots.values_mut() {
                if let Some(d) = l.data.as_mut() {
                    Arc::make_mut(d).proposals.retain(|x| x.id != id);
                }
            }
            s.toasts.push(ToastKind::Info, "Proposal dismissed");
        }
        FactoryUpdate::ProposalChanged(p) => {
            s.factory.chat.requested.remove(&p.chat_session_id);
            // Re-read the portfolio that lists the repository's proposals.
            if s.factory.portfolio_repo.as_deref() == Some(p.repository_id.as_str())
                && let Some(c) = s
                    .factory
                    .want_portfolio(Some(&p.repository_id), Duration::ZERO)
            {
                s.send(c);
            }
        }
    }
}

#[cfg(test)]
mod tests;
