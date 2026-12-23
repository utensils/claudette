//! What the Pull requests tab derives from the fetched lists. Built when an
//! input changes, so a repaint costs what is on screen and not what was
//! fetched.

use std::collections::HashSet;
use std::sync::Arc;

use claudette::model::WorkspaceStatus;
use claudette::scm::types::{PullRequest, PullRequestScope};
use egui::Ui;

use crate::backend::scm::{ListKind, ListPayload};
use crate::i18n::t as tr;
use crate::project::pulls::{self, Filter, PersonOption, Query, label_options, person_options};
use crate::state::AppState;
use crate::theme::fonts::{Weight, mono, sans};

/// Rows shown before "Show all". Pull requests that have a workspace always
/// show.
const DEFAULT_VISIBLE: usize = 10;

type Payload = Option<Arc<ListPayload>>;

#[derive(Debug, PartialEq)]
struct Inputs {
    filter: Filter,
    query: Query,
    show_all: bool,
    /// Pull requests with a workspace of this machine.
    linked: Vec<i64>,
    /// Ages ("2h") move with the clock.
    minute: i64,
    /// What text widths depend on.
    scale: u32,
    language: &'static str,
    font_size: Option<String>,
    fonts: [Option<String>; 2],
    /// The faces really loaded: a chosen family arrives frames after its name.
    faces: Faces,
}

/// One line laid out in each face. egui keeps handing back the same galley
/// until the fonts are replaced.
#[derive(Debug)]
struct Faces([Arc<egui::Galley>; 2]);

impl Faces {
    fn now(ui: &Ui) -> Self {
        Self(
            [sans(13.0, Weight::Regular), mono(13.0, Weight::Regular)].map(|font| {
                ui.painter()
                    .layout_no_wrap("Mm0".to_owned(), font, egui::Color32::WHITE)
            }),
        )
    }
}

impl PartialEq for Faces {
    fn eq(&self, other: &Self) -> bool {
        self.0.iter().zip(&other.0).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

#[derive(Debug)]
pub struct View {
    inputs: Inputs,
    lists: [Payload; 3],
    pub open: Payload,
    pub user: Option<String>,
    /// The list the filter reads.
    pub source: Payload,
    /// How many rows the filter has before the search, label and person.
    pub rows: usize,
    pub matches: usize,
    /// Positions in `source` of the rows the table shows.
    pub visible: Vec<usize>,
    pub counts: [Option<String>; 3],
    pub labels: Vec<String>,
    pub people: Vec<PersonOption>,
    pub in_review: HashSet<u64>,
    /// Natural widths of the table's middle columns.
    pub natural: [f32; 4],
    /// The label and person selects, each as wide as its longest choice.
    pub selects: [f32; 2],
    /// Every fetched pull request and its head, for the new-commit counts.
    pub listed: Vec<(u64, Option<String>)>,
    /// When the counts are due again: a head moved, or a list was refreshed.
    pub heads_key: String,
}

fn all(p: &Payload) -> &[PullRequest] {
    p.as_deref().map_or(&[], |p| &p.pull_requests)
}

fn same(a: &Payload, b: &Payload) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn payload(s: &AppState, repo: &str, scope: PullRequestScope) -> Payload {
    s.scm
        .lists
        .get(&(repo.to_owned(), ListKind::Prs(scope)))
        .cloned()
}

fn linked(s: &AppState, repo: &str) -> Vec<i64> {
    let live: HashSet<&str> = s
        .workspaces
        .iter()
        .filter(|w| w.status != WorkspaceStatus::Archived)
        .map(|w| w.id.as_str())
        .collect();
    let mut numbers: Vec<i64> = s
        .scm
        .links
        .get(repo)
        .into_iter()
        .flatten()
        .filter(|l| l.kind == "pr" && live.contains(l.workspace_id.as_str()))
        .map(|l| l.number)
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// The login the provider reports, from whichever list has it.
pub(super) fn current_user(
    open: Option<&ListPayload>,
    review: Option<&ListPayload>,
) -> Option<String> {
    open.and_then(|p| p.current_user.clone())
        .or_else(|| review.and_then(|p| p.current_user.clone()))
}

fn count_of(payload: Option<&ListPayload>, rows: usize) -> Option<String> {
    let p = payload?;
    crate::project::page::pull_request_count_label(
        rows,
        p.unsupported,
        p.error.is_some(),
        p.hit_limit,
    )
}

/// The view of `repo`'s lists, the one built last while nothing it reads has
/// changed.
pub(super) fn get(ui: &Ui, s: &mut AppState, repo: &str) -> Arc<View> {
    let lists = [
        payload(s, repo, PullRequestScope::Open),
        payload(s, repo, PullRequestScope::ReviewRequested),
        payload(s, repo, PullRequestScope::Mine),
    ];
    let setting = |key: &str| s.settings.get(key).cloned();
    let inputs = Inputs {
        filter: s.project_page.filter,
        query: s.project_page.query.clone(),
        show_all: s.project_page.show_all,
        linked: linked(s, repo),
        minute: chrono::Utc::now().timestamp() / 60,
        scale: ui.ctx().pixels_per_point().to_bits(),
        language: crate::i18n::language(),
        font_size: setting("ui_font_size"),
        fonts: [setting("font_family_sans"), setting("font_family_mono")],
        faces: Faces::now(ui),
    };
    if let Some(view) = &s.project_page.view
        && view.inputs == inputs
        && view.lists.iter().zip(&lists).all(|(a, b)| same(a, b))
    {
        return view.clone();
    }
    let view = Arc::new(build(ui, inputs, lists));
    s.project_page.view = Some(view.clone());
    view
}

/// Text inset, arrow and border around the longest choice, up to the old
/// select's largest width.
fn select_width(ui: &Ui, choices: impl Iterator<Item = String>) -> f32 {
    let text = choices
        .map(|c| {
            ui.painter()
                .layout_no_wrap(c, sans(13.0, Weight::Regular), egui::Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    (text + 40.0).ceil().min(160.0)
}

fn build(ui: &Ui, inputs: Inputs, lists: [Payload; 3]) -> View {
    let [open, review, mine] = lists.clone();
    let user = current_user(open.as_deref(), review.as_deref());
    let is_mine = |p: &PullRequest| {
        user.as_deref()
            .is_some_and(|u| pulls::is_same_login(&p.author, Some(u)))
    };
    let my_count = match &user {
        Some(_) => all(&open).iter().filter(|p| is_mine(p)).count(),
        None => all(&mine).len(),
    };
    let source = match inputs.filter {
        Filter::Review => review.clone(),
        Filter::Mine if user.is_none() => mine.clone(),
        _ => open.clone(),
    };
    let only_mine = inputs.filter == Filter::Mine && user.is_some();
    let rows: Vec<(usize, &PullRequest)> = all(&source)
        .iter()
        .enumerate()
        .filter(|(_, p)| !only_mine || is_mine(p))
        .collect();
    let matching: Vec<(usize, &PullRequest)> = rows
        .iter()
        .copied()
        .filter(|(_, p)| pulls::matches(p, &inputs.query))
        .collect();
    let visible: Vec<usize> = matching
        .iter()
        .enumerate()
        .filter(|(i, (_, p))| {
            inputs.show_all
                || *i < DEFAULT_VISIBLE
                || inputs.linked.binary_search(&(p.number as i64)).is_ok()
        })
        .map(|(_, (at, _))| *at)
        .collect();
    let counts = [
        count_of(open.as_deref(), all(&open).len()),
        count_of(review.as_deref(), all(&review).len()),
        count_of(
            if user.is_some() { &open } else { &mine }.as_deref(),
            my_count,
        ),
    ];
    let in_review: HashSet<u64> = all(&review).iter().map(|p| p.number).collect();
    let shown: Vec<&PullRequest> = visible.iter().map(|&i| &all(&source)[i]).collect();
    let natural = super::table::natural_widths(ui, &shown, user.as_deref(), &in_review);
    let mine_rows = all(if user.is_some() { &open } else { &mine })
        .iter()
        .filter(|p| user.is_none() || is_mine(p));
    let mut listed: Vec<(u64, Option<String>)> = all(&open)
        .iter()
        .chain(all(&review))
        .chain(mine_rows)
        .map(|p| (p.number, p.head_sha.clone()))
        .collect();
    listed.sort();
    listed.dedup_by_key(|p| p.0);
    let fetched = |p: &Payload| {
        p.as_deref()
            .and_then(|p| p.fetched_at.clone())
            .unwrap_or_default()
    };
    let labels = label_options(rows.iter().map(|(_, p)| *p));
    let people = person_options(rows.iter().map(|(_, p)| *p));
    let selects = [
        select_width(
            ui,
            std::iter::once(tr("common", "pr_filter_label").to_owned())
                .chain(labels.iter().cloned()),
        ),
        select_width(
            ui,
            std::iter::once(tr("common", "pr_filter_person").to_owned()).chain(
                people
                    .iter()
                    .map(|p| super::pulls::person_label(p, user.as_deref())),
            ),
        ),
    ];
    View {
        rows: rows.len(),
        matches: matching.len(),
        labels,
        people,
        heads_key: format!("{}|{}|{listed:?}", fetched(&open), fetched(&review)),
        visible,
        counts,
        in_review,
        natural,
        selects,
        listed,
        user,
        source,
        open,
        inputs,
        lists,
    }
}
