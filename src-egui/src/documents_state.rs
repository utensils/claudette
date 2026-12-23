//! Documents UI state: the library's filters and results, the
//! Decisions view, the document readers (the library's full view and the
//! workspace's docked pane), and the composer pills per chat
//! session. `apply` handles the actions views emit; `apply_update` folds in
//! what `backend::documents` sends back.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use claudette::model::{DiffKind, DocumentDiff, DocumentStatus};

use crate::backend::documents::{Decisions, DocsCmd, DocsUpdate, Library, LibraryQuery, Opened};
use crate::backend::{Command, ToastKind};
use crate::doc_refs::{self, AddResult, ChoiceRef, DocRef, MessageRef};
use crate::state::{AppState, View};
use crate::views::documents::html_preview::Preview;

/// Re-read a visible library this often (agents publish from other processes).
pub const LIBRARY_POLL: Duration = Duration::from_secs(30);
/// The docked pane's width range and default.
pub const PANE_MIN: f32 = 320.0;
pub const PANE_MAX: f32 = 900.0;
pub const PANE_DEFAULT: f32 = 480.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryTab {
    #[default]
    Documents,
    Decisions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryLayout {
    #[default]
    Grid,
    List,
}

/// Where a document reader is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The library's full view.
    Library,
    /// The docked pane beside a workspace's chat.
    Pane,
}

#[derive(Debug, Clone)]
pub struct Loadable<T> {
    pub data: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
    pub request: u64,
}

impl<T> Default for Loadable<T> {
    fn default() -> Self {
        Self {
            data: None,
            loading: false,
            error: None,
            request: 0,
        }
    }
}

impl<T> Loadable<T> {
    fn start(&mut self, request: u64) {
        self.loading = true;
        self.request = request;
    }

    fn finish(&mut self, request: u64, result: Result<T, String>) -> bool {
        if request != self.request {
            return false;
        }
        self.loading = false;
        match result {
            Ok(d) => {
                self.data = Some(d);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        true
    }
}

/// One open document.
#[derive(Debug, Clone)]
pub struct Reader {
    pub doc_id: String,
    /// The docked pane's workspace; `None` in the library.
    pub workspace_id: Option<String>,
    /// The version asked for; `None` follows the current one.
    pub number: Option<u32>,
    pub opened: Loadable<Box<Opened>>,
    /// The parsed preview of the shown version, by version id.
    pub preview: Option<(String, Arc<Preview>)>,
    pub show_diff: bool,
    pub diff_from: Option<u32>,
    pub diff_kind: DiffKind,
    pub side_by_side: bool,
    pub older: Loadable<Box<Opened>>,
    pub diff: Loadable<Box<DocumentDiff>>,
    /// For an empty visible-text diff: whether the HTML differs.
    pub html_changed: Option<bool>,
    pub show_source: bool,
    /// The preview section the user clicked ("Ask about this").
    pub selected: Option<usize>,
}

impl Reader {
    pub fn new(doc_id: String, workspace_id: Option<String>, number: Option<u32>) -> Self {
        Self {
            doc_id,
            workspace_id,
            number,
            opened: Loadable::default(),
            preview: None,
            show_diff: false,
            diff_from: None,
            diff_kind: DiffKind::Text,
            side_by_side: false,
            older: Loadable::default(),
            diff: Loadable::default(),
            html_changed: None,
            show_source: false,
            selected: None,
        }
    }

    /// The version number on screen, once loaded.
    pub fn shown(&self) -> Option<u32> {
        self.opened.data.as_ref().map(|o| o.content.version.number)
    }

    pub fn latest(&self) -> Option<u32> {
        self.opened
            .data
            .as_ref()
            .map(|o| o.document.current_version)
    }

    /// The default "from" of a diff: the version before the shown one.
    pub fn diff_base(&self) -> Option<u32> {
        let shown = self.shown()?;
        self.diff_from
            .filter(|f| *f != shown)
            .or_else(|| (shown > 1).then(|| shown - 1))
    }
}

#[derive(Debug)]
pub struct DocsUi {
    #[cfg(debug_assertions)]
    pub probes: crate::debug_documents::probes::Probes,
    pub tab: LibraryTab,
    pub layout: LibraryLayout,
    pub query: LibraryQuery,
    pub library: Loadable<Arc<Library>>,
    pub thumbnails: crate::views::documents::thumbnail::Cache,
    /// What the transcript's document cards looked up.
    pub cards: crate::views::chat::doc_card::Cards,
    pub return_card: Option<String>,
    /// Documents whose "Mark accepted" is still on its way.
    pub accepting: std::collections::HashSet<String>,
    pub restoring: std::collections::HashSet<String>,
    pub total: u64,
    count_checked: Option<Instant>,
    previous: Option<View>,
    pub library_loaded_at: Option<Instant>,
    pub decision_status: Option<DocumentStatus>,
    pub decisions_this_repo: bool,
    pub decisions: Loadable<Box<Decisions>>,
    /// The library's full view of one document.
    pub reader: Option<Reader>,
    /// The workspace's docked pane.
    pub pane: Option<Reader>,
    pub pane_width: f32,
    /// Composer pills per chat session (never persisted).
    pub refs: HashMap<String, Vec<MessageRef>>,
    /// The pills a command was sent past, per chat session.
    pub held: HashMap<String, Vec<MessageRef>>,
    next_request: u64,
}

impl Default for DocsUi {
    fn default() -> Self {
        Self {
            #[cfg(debug_assertions)]
            probes: Default::default(),
            cards: Default::default(),
            tab: LibraryTab::default(),
            layout: LibraryLayout::default(),
            query: LibraryQuery::default(),
            library: Loadable::default(),
            thumbnails: Default::default(),
            return_card: None,
            accepting: Default::default(),
            restoring: Default::default(),
            total: 0,
            count_checked: None,
            previous: None,
            library_loaded_at: None,
            decision_status: None,
            decisions_this_repo: false,
            decisions: Loadable::default(),
            reader: None,
            pane: None,
            pane_width: PANE_DEFAULT,
            refs: HashMap::new(),
            held: HashMap::new(),
            next_request: 0,
        }
    }
}

impl DocsUi {
    /// A command goes out without this chat's pills.
    pub fn hold(&mut self, cs: &str) {
        if let Some(refs) = self.refs.get(cs) {
            self.held.insert(cs.to_owned(), refs.clone());
        }
    }

    fn request(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    pub fn reader_mut(&mut self, target: &Target) -> Option<&mut Reader> {
        match target {
            Target::Library => self.reader.as_mut(),
            Target::Pane => self.pane.as_mut(),
        }
    }

    pub fn reader(&self, target: &Target) -> Option<&Reader> {
        match target {
            Target::Library => self.reader.as_ref(),
            Target::Pane => self.pane.as_ref(),
        }
    }

    /// The pane to dock beside `workspace_id`'s chat, if one is open there.
    pub fn pane_for(&self, workspace_id: &str) -> Option<&Reader> {
        self.pane
            .as_ref()
            .filter(|p| p.workspace_id.as_deref() == Some(workspace_id))
    }

    /// Whether any filter narrows the library (the empty state's wording).
    pub fn filtered(&self) -> bool {
        let q = &self.query;
        !q.query.trim().is_empty()
            || q.status.is_some()
            || q.archived
            || q.pinned_only
            || q.repository_id.is_some()
            || q.workspace_id.is_some()
            || q.harness.is_some()
            || q.tag.is_some()
            || q.updated_days.is_some()
    }
}

#[derive(Debug, Clone)]
pub enum DocsAction {
    ToggleLibrary,
    /// Confirmed from a card's "Allow host".
    AllowHost(String),
    OpenLibrary(LibraryTab),
    SetTab(LibraryTab),
    SetLayout(LibraryLayout),
    /// Re-read the library (after the search box or a filter changed).
    Refresh,
    SetStatusFilter(Option<DocumentStatus>),
    ToggleArchived,
    TogglePinnedOnly,
    ClearFilters,
    SetDecisionStatus(Option<DocumentStatus>),
    ToggleDecisionsThisRepo,
    /// Open a document: in the selected workspace's pane when one is
    /// selected and `prefer_pane`, else in the library's full view.
    Open {
        id: String,
        number: Option<u32>,
        prefer_pane: bool,
    },
    /// Move the library's full view into the selected workspace's pane.
    OpenBesideChat,
    SelectVersion {
        target: Target,
        number: u32,
    },
    ReviewVersion {
        number: u32,
        compare: bool,
    },
    ToggleDiff(Target),
    SetDiffFrom {
        target: Target,
        from: u32,
    },
    SideBySide(Target),
    SetDiffKind {
        target: Target,
        kind: DiffKind,
    },
    ToggleSource(Target),
    Select {
        target: Target,
        section: Option<usize>,
    },
    Close(Target),
    SetStatus {
        id: String,
        status: DocumentStatus,
        expected_version: u32,
    },
    SetPinned {
        id: String,
        pinned: bool,
    },
    SetArchived {
        id: String,
        archived: bool,
    },
    Restore {
        reader_request: u64,
        id: String,
        number: u32,
        base_version: u32,
    },
    Export {
        id: String,
        number: u32,
    },
    SetTags {
        id: String,
        previous: Vec<String>,
        tags: Vec<String>,
    },
    OpenInBrowser {
        id: String,
        number: Option<u32>,
    },
    /// "Ask about this": a document pill (with the quoted section, if any)
    /// in the selected session's composer.
    AskAbout {
        doc_id: String,
        title: String,
        version: u32,
        quote: Option<String>,
    },
    /// Choose in a choice block: a choice pill in `chat_session_id`'s composer.
    Choose {
        chat_session_id: String,
        choice: ChoiceRef,
    },
    /// Put text at the end of a session's draft (Accept in reply).
    InsertText {
        chat_session_id: String,
        text: String,
    },
    RemoveRef {
        chat_session_id: String,
        index: usize,
    },
}

fn load_library(s: &mut AppState) {
    let request = s.documents.request();
    s.documents.library.start(request);
    s.documents.library_loaded_at = Some(Instant::now());
    let query = Box::new(s.documents.query.clone());
    s.send(Command::Documents(DocsCmd::LoadLibrary { request, query }));
}

/// The repository the "This repo" toggle and the library default to.
pub fn current_repo(s: &AppState) -> Option<String> {
    s.selected_local().map(|w| w.repository_id.clone())
}

fn load_decisions(s: &mut AppState) {
    let request = s.documents.request();
    s.documents.decisions.start(request);
    let repo = s
        .documents
        .decisions_this_repo
        .then(|| current_repo(s))
        .flatten();
    let filter = Box::new(crate::backend::documents::decision_filter(
        s.documents.decision_status,
        repo,
    ));
    s.send(Command::Documents(DocsCmd::LoadDecisions {
        request,
        filter,
    }));
}

fn load_reader(s: &mut AppState, target: &Target) {
    let request = s.documents.request();
    let Some(r) = s.documents.reader_mut(target) else {
        return;
    };
    r.opened.start(request);
    let (id, number) = (r.doc_id.clone(), r.number);
    s.send(Command::Documents(DocsCmd::Open {
        request,
        id,
        number,
    }));
}

fn load_diff(s: &mut AppState, target: &Target) {
    let request = s.documents.request();
    let Some(r) = s.documents.reader_mut(target) else {
        return;
    };
    let (Some(to), Some(from)) = (r.shown(), r.diff_base()) else {
        r.diff = Loadable::default();
        return;
    };
    if r.side_by_side {
        if r.older
            .data
            .as_ref()
            .is_some_and(|o| o.content.version.number == from)
        {
            return;
        }
        r.older = Loadable::default();
        r.older.start(request);
        let id = r.doc_id.clone();
        s.send(Command::Documents(DocsCmd::Open {
            request,
            id,
            number: Some(from),
        }));
        return;
    }
    r.diff = Loadable::default();
    r.diff.start(request);
    let (id, kind) = (r.doc_id.clone(), r.diff_kind);
    s.send(Command::Documents(DocsCmd::Diff {
        request,
        id,
        from,
        to,
        kind,
    }));
}

/// HistoryRail: a third pick replaces the older side. Deselecting
/// either version retains its partner. Always compare older to newer.
fn review_selection(shown: u32, base: Option<u32>, pick: u32, compare: bool) -> (u32, Option<u32>) {
    if !compare {
        return (pick, None);
    }
    if Some(pick) == base {
        return (shown, None);
    }
    if shown == pick {
        return (base.unwrap_or(shown), None);
    }
    (pick.max(shown), Some(pick.min(shown)))
}

/// The selected workspace's active chat session.
fn active_session(s: &AppState) -> Option<String> {
    let ws = s.selected_workspace.as_deref()?;
    s.active_session_id(ws).map(str::to_string)
}

pub(crate) fn report(s: &mut AppState, result: AddResult) {
    match result {
        AddResult::Added => {}
        AddResult::Duplicate => s.toasts.push(
            ToastKind::Info,
            crate::i18n::t("documents", "ask.already_attached"),
        ),
        AddResult::Full => s.toasts.push(
            ToastKind::Info,
            crate::i18n::t("documents", "ask.too_many").to_string(),
        ),
        AddResult::Invalid => s
            .toasts
            .push(ToastKind::Error, "That can't be added to a message."),
    }
}

/// The sidebar only needs a count. Do not read HTML or construct a
/// full search result in the background.
pub fn sidebar_count(s: &mut AppState) -> u64 {
    if s.view != View::Documents
        && s.documents
            .count_checked
            .is_none_or(|i| i.elapsed() >= LIBRARY_POLL)
    {
        s.documents.count_checked = Some(Instant::now());
        let request = s.documents.request();
        s.send(Command::Documents(DocsCmd::Count { request }));
    }
    s.documents.total
}

/// Poll a visible library; called once per frame by the library view.
pub fn tick(s: &mut AppState) {
    if s.view != View::Documents {
        return;
    }
    let stale = s
        .documents
        .library_loaded_at
        .is_none_or(|t| t.elapsed() >= LIBRARY_POLL);
    if stale && !s.documents.library.loading {
        load_library(s);
        if s.documents.tab == LibraryTab::Decisions {
            load_decisions(s);
        }
    }
}

pub fn apply(s: &mut AppState, a: DocsAction) {
    match a {
        DocsAction::AllowHost(host) => s.send(Command::Documents(DocsCmd::AllowHost { host })),
        DocsAction::ToggleLibrary => {
            if s.view == View::Documents {
                s.documents.reader = None;
                s.view = s
                    .documents
                    .previous
                    .take()
                    .unwrap_or(if s.selected_workspace.is_some() {
                        View::Workspace
                    } else {
                        View::Dashboard
                    });
            } else {
                apply(s, DocsAction::OpenLibrary(s.documents.tab));
            }
        }
        DocsAction::OpenLibrary(tab) => {
            if s.view != View::Documents {
                s.documents.previous = Some(s.view);
            }
            s.documents.return_card = None;
            s.view = View::Documents;
            s.documents.tab = tab;
            s.documents.reader = None;
            load_library(s);
            if tab == LibraryTab::Decisions {
                load_decisions(s);
            }
        }
        DocsAction::SetTab(tab) => {
            s.documents.tab = tab;
            if tab == LibraryTab::Decisions {
                load_decisions(s);
            }
        }
        DocsAction::SetLayout(l) => s.documents.layout = l,
        DocsAction::Refresh => load_library(s),
        DocsAction::SetStatusFilter(st) => {
            s.documents.query.status = st;
            load_library(s);
        }
        DocsAction::ToggleArchived => {
            s.documents.query.archived = !s.documents.query.archived;
            load_library(s);
        }
        DocsAction::TogglePinnedOnly => {
            s.documents.query.pinned_only = !s.documents.query.pinned_only;
            load_library(s);
        }
        DocsAction::ClearFilters => {
            s.documents.query = LibraryQuery::default();
            load_library(s);
        }
        DocsAction::SetDecisionStatus(st) => {
            s.documents.decision_status = st;
            load_decisions(s);
        }
        DocsAction::ToggleDecisionsThisRepo => {
            s.documents.decisions_this_repo = !s.documents.decisions_this_repo;
            load_decisions(s);
        }
        DocsAction::Open {
            id,
            number,
            prefer_pane,
        } => {
            let ws = s.selected_workspace.clone().filter(|_| prefer_pane);
            match ws {
                Some(ws) => {
                    s.documents.pane = Some(Reader::new(id, Some(ws), number));
                    s.view = View::Workspace;
                    load_reader(s, &Target::Pane);
                }
                None => {
                    s.documents.reader = Some(Reader::new(id, None, number));
                    s.view = View::Documents;
                    load_reader(s, &Target::Library);
                }
            }
        }
        DocsAction::OpenBesideChat => {
            let (Some(ws), Some(mut r)) = (s.selected_workspace.clone(), s.documents.reader.take())
            else {
                return;
            };
            r.workspace_id = Some(ws);
            s.documents.pane = Some(r);
            s.view = View::Workspace;
        }
        DocsAction::SelectVersion { target, number } => {
            if let Some(r) = s.documents.reader_mut(&target) {
                r.number = Some(number);
                if target == Target::Library {
                    r.show_diff = false;
                    r.diff_from = None;
                }
                r.selected = None;
                load_reader(s, &target);
            }
        }
        DocsAction::ReviewVersion { number, compare } => {
            if let Some(r) = s.documents.reader.as_mut()
                && let Some(shown) = r.shown()
            {
                let base = if r.show_diff { r.diff_base() } else { None };
                let (to, from) = review_selection(shown, base, number, compare);
                r.selected = None;
                r.number = Some(to);
                r.show_source = false;
                r.show_diff = from.is_some();
                r.diff_from = from;
                r.diff = Loadable::default();
                if to != shown || r.opened.loading {
                    load_reader(s, &Target::Library);
                } else if from.is_some() {
                    load_diff(s, &Target::Library);
                }
            }
        }
        DocsAction::ToggleDiff(target) => {
            if target == Target::Library
                && let Some(r) = s.documents.reader.as_ref()
                && !r.show_diff
                && r.shown() == Some(1)
                && r.latest().is_some_and(|n| n > 1)
            {
                apply(
                    s,
                    DocsAction::ReviewVersion {
                        number: 2,
                        compare: true,
                    },
                );
                return;
            }
            let on = match s.documents.reader_mut(&target) {
                Some(r) => {
                    r.show_source = false;
                    r.show_diff = !r.show_diff;
                    r.show_diff
                }
                None => return,
            };
            if on {
                load_diff(s, &target);
            }
        }
        DocsAction::SetDiffFrom { target, from } => {
            if target == Target::Library
                && s.documents
                    .reader
                    .as_ref()
                    .and_then(Reader::shown)
                    .is_some_and(|n| from > n)
            {
                apply(
                    s,
                    DocsAction::ReviewVersion {
                        number: from,
                        compare: true,
                    },
                );
                return;
            }
            if let Some(r) = s.documents.reader_mut(&target) {
                r.diff_from = Some(from);
                load_diff(s, &target);
            }
        }
        DocsAction::SideBySide(target) => {
            if let Some(r) = s.documents.reader_mut(&target) {
                r.side_by_side = true;
                load_diff(s, &target);
            }
        }
        DocsAction::SetDiffKind { target, kind } => {
            if let Some(r) = s.documents.reader_mut(&target) {
                r.side_by_side = false;
                r.older = Loadable::default();
                r.diff_kind = kind;
                load_diff(s, &target);
            }
        }
        DocsAction::ToggleSource(target) => {
            if let Some(r) = s.documents.reader_mut(&target) {
                r.show_diff = false;
                r.show_source = !r.show_source;
            }
        }
        DocsAction::Select { target, section } => {
            if let Some(r) = s.documents.reader_mut(&target) {
                r.selected = section;
            }
        }
        DocsAction::Close(target) => match target {
            Target::Library => {
                s.documents.return_card = s.documents.reader.take().map(|r| r.doc_id)
            }
            Target::Pane => s.documents.pane = None,
        },
        DocsAction::SetStatus {
            id,
            status,
            expected_version,
        } => {
            if status == DocumentStatus::Accepted && !s.documents.accepting.insert(id.clone()) {
                return;
            }
            s.send(Command::Documents(DocsCmd::SetStatus {
                id,
                status,
                expected_version,
            }))
        }
        DocsAction::SetPinned { id, pinned } => {
            s.send(Command::Documents(DocsCmd::SetPinned { id, pinned }))
        }
        DocsAction::SetArchived { id, archived } => {
            s.send(Command::Documents(DocsCmd::SetArchived { id, archived }))
        }
        DocsAction::Restore {
            reader_request,
            id,
            number,
            base_version,
        } => {
            if s.documents.restoring.insert(id.clone()) {
                s.send(Command::Documents(DocsCmd::Restore {
                    reader_request,
                    id,
                    number,
                    base_version,
                }));
            }
        }
        DocsAction::Export { id, number } => {
            s.send(Command::Documents(DocsCmd::Export { id, number }))
        }
        DocsAction::SetTags { id, previous, tags } => {
            if let Some(r) = s.documents.reader.as_mut()
                && r.doc_id == id
                && !r.opened.loading
            {
                r.opened.loading = true;
                s.send(Command::Documents(DocsCmd::SetTags { id, previous, tags }));
            }
        }
        DocsAction::OpenInBrowser { id, number } => {
            s.send(Command::Documents(DocsCmd::OpenInBrowser { id, number }))
        }
        DocsAction::AskAbout {
            doc_id,
            title,
            version,
            quote,
        } => {
            let Some(cs) = active_session(s) else {
                s.toasts.push(
                    ToastKind::Info,
                    "Open a workspace chat to ask about a document.",
                );
                return;
            };
            let r = DocRef {
                document_id: doc_id,
                title,
                version,
                quote,
            };
            let result = doc_refs::add_doc_ref(s.documents.refs.entry(cs).or_default(), r);
            report(s, result);
        }
        DocsAction::Choose {
            chat_session_id,
            choice,
        } => {
            let result =
                doc_refs::add_choice(s.documents.refs.entry(chat_session_id).or_default(), choice);
            report(s, result);
        }
        DocsAction::InsertText {
            chat_session_id,
            text,
        } => {
            let c = s.composer(&chat_session_id);
            if !c.text.trim().is_empty() {
                c.text.push_str("\n\n");
            }
            c.text.push_str(&text);
        }
        DocsAction::RemoveRef {
            chat_session_id,
            index,
        } => {
            if let Some(list) = s.documents.refs.get_mut(&chat_session_id)
                && index < list.len()
            {
                list.remove(index);
            }
        }
    }
}

/// The library's and readers' answer to a block intent.
pub fn apply_block_intent(s: &mut AppState, intent: crate::ui::blocks::BlockIntent) {
    use crate::ui::blocks::BlockIntent;
    match intent {
        BlockIntent::Choose {
            chat_session_id,
            document,
            option_id,
            option_name,
            caption,
        } => {
            let doc = document.as_ref().map(|(id, v)| (id.as_str(), *v));
            match doc_refs::make_choice_ref(&option_id, &option_name, &caption, doc) {
                Some(choice) => apply(
                    s,
                    DocsAction::Choose {
                        chat_session_id,
                        choice,
                    },
                ),
                None => report(s, AddResult::Invalid),
            }
        }
        BlockIntent::ExternalFile(file) => s.confirm = Some(file.confirm()),
        BlockIntent::FileLink {
            workspace_id,
            target,
            edited,
        } => s.act(target.action(s, workspace_id, edited)),
        BlockIntent::OpenFile {
            workspace_id,
            path,
            line,
        } => s.act(crate::state::Action::OpenFileAt {
            workspace_id,
            path,
            jump: crate::editor::Jump::Caret(line),
        }),
        BlockIntent::AcceptDecision {
            chat_session_id,
            document,
            decided,
        } => {
            let text = match document {
                Some((id, v)) => {
                    format!("I accept the decision in document {id} (v{v}): {decided}")
                }
                None => format!("I accept this decision: {decided}"),
            };
            apply(
                s,
                DocsAction::InsertText {
                    chat_session_id,
                    text,
                },
            );
        }
    }
}

fn reader_targets(s: &AppState, ids: &[String]) -> Vec<Target> {
    let mut out = Vec::new();
    if s.documents
        .reader
        .as_ref()
        .is_some_and(|r| ids.contains(&r.doc_id))
    {
        out.push(Target::Library);
    }
    if s.documents
        .pane
        .as_ref()
        .is_some_and(|r| ids.contains(&r.doc_id))
    {
        out.push(Target::Pane);
    }
    out
}

pub fn apply_update(s: &mut AppState, u: DocsUpdate) {
    match u {
        DocsUpdate::Mentions {
            chat_session_id,
            query,
            hits,
        } => {
            if let Some(c) = s.composers.get_mut(&chat_session_id) {
                c.input.mention.found(&query, hits);
            }
        }
        DocsUpdate::Count { request, total } => {
            if request > s.documents.library.request
                && let Some(n) = total
            {
                s.documents.total = n;
            }
        }
        DocsUpdate::Thumbnail { id, number, page } => {
            s.documents.thumbnails.loaded(id, number, page)
        }
        DocsUpdate::Library { request, result } => {
            if s.documents.library.finish(request, result.map(Arc::from))
                && let Some(lib) = &s.documents.library.data
            {
                s.documents.total = lib.total;
                s.documents.count_checked = Some(Instant::now());
                s.documents.thumbnails.retain(&lib.hits);
            }
        }
        DocsUpdate::Decisions { request, result } => {
            s.documents.decisions.finish(request, result);
        }
        DocsUpdate::Opened {
            request,
            id,
            result,
        } => {
            for target in [Target::Library, Target::Pane] {
                let Some(r) = s.documents.reader_mut(&target) else {
                    continue;
                };
                if r.doc_id != id {
                    continue;
                }
                if r.older.request == request && r.older.loading {
                    r.older.finish(request, result);
                    break;
                }
                if r.opened.request != request {
                    continue;
                }
                r.opened.finish(request, result);
                let version_id = r.opened.data.as_ref().map(|o| &o.content.version.id);
                if r.preview.as_ref().map(|(v, _)| v) != version_id {
                    r.preview = r
                        .opened
                        .data
                        .as_ref()
                        .map(|o| (o.content.version.id.clone(), o.preview.clone()));
                    r.selected = None;
                }
                let reload_diff = r.show_diff;
                if reload_diff {
                    load_diff(s, &target);
                }
                break;
            }
        }
        DocsUpdate::HtmlChanged { request, changed } => {
            for target in [Target::Library, Target::Pane] {
                if let Some(r) = s.documents.reader_mut(&target)
                    && r.diff.request == request
                {
                    r.html_changed = changed;
                    break;
                }
            }
        }
        DocsUpdate::Diff { request, result } => {
            for target in [Target::Library, Target::Pane] {
                if let Some(r) = s.documents.reader_mut(&target)
                    && r.diff.request == request
                {
                    r.diff.finish(request, result);
                    break;
                }
            }
        }
        DocsUpdate::Restored { id, reader_request } => {
            s.documents.restoring.remove(&id);
            // Follow the new head only in the reader that requested it.
            // A different version opened in the meantime keeps its selection.
            for r in [&mut s.documents.reader, &mut s.documents.pane]
                .into_iter()
                .flatten()
            {
                if r.doc_id == id && r.opened.request == reader_request {
                    r.number = None;
                    r.selected = None;
                    r.show_source = false;
                    r.show_diff = false;
                    r.diff_from = None;
                    r.side_by_side = false;
                    r.older = Loadable::default();
                    r.diff = Loadable::default();
                }
            }
            apply_update(
                s,
                DocsUpdate::Changed {
                    ids: vec![id],
                    notice: None,
                },
            );
        }
        DocsUpdate::Record { id, document } => {
            s.documents.cards.records.insert(id, document.map(|d| *d));
        }
        DocsUpdate::HostAllowed { host, result } => {
            s.documents.cards.allowed.insert(host, result);
        }
        DocsUpdate::Changed { ids, notice } => {
            for id in &ids {
                s.documents.accepting.remove(id);
                s.documents.cards.records.remove(id);
                s.documents.cards.requested.remove(id);
            }
            if let Some(n) = notice {
                tracing::debug!(target: "claudette_egui::documents", notice = %n, "document change notice");
            }
            for target in reader_targets(s, &ids) {
                load_reader(s, &target);
            }
            if s.documents.library.data.is_some() || s.view == View::Documents {
                load_library(s);
            }
            if s.documents.decisions.data.is_some() {
                load_decisions(s);
            }
        }
        DocsUpdate::Failed { id, error } => {
            tracing::debug!(target: "claudette_egui::documents", %id, %error, "document action failed");
            s.documents.accepting.remove(&id);
            s.documents.restoring.remove(&id);
            // A refused accept (a newer version landed) shows the newest one.
            for target in reader_targets(s, &[id]) {
                load_reader(s, &target);
            }
        }
    }
}

#[cfg(test)]
#[path = "documents_state_tests.rs"]
mod tests;
