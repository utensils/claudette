//! The "Your workspace" cell: the user's relationship to one pull request,
//! and the way to start a review without leaving the page.

use claudette::model::{AttentionKind, CodeTrust, Workspace};
use claudette::ops::review_runs::ReviewRunState;
use claudette::ops::review_workspace::ReviewOutcome;
use claudette::scm::types::PullRequest;
use egui::{
    Area, Context, CursorIcon, Id, Key, Modifiers, Order, Rect, Sense, Stroke, StrokeKind, Ui,
    Vec2, pos2, vec2,
};

use crate::backend::review::{ReviewCmd, ReviewRequest};
use crate::i18n::{t as tr, tf};
use crate::project::review::{
    self, Input, Links, Relation, active_review, review_progress, reviewed_at_ms,
};
use crate::project::time::{format_day, format_running};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{Button, loading_label, paint_focus_ring, radius, truncated};
use crate::views::chat::model_picker::{self, PickerModel};
use crate::views::settings::searchable;
use crate::views::settings::widgets;

type ReviewKey = (String, u64);

/// The open options panel of one row.
#[derive(Debug, Clone)]
pub(super) struct Options {
    pub(super) number: u64,
    title: String,
    /// The arrow that opened it.
    anchor: Rect,
    /// The frame that arrow was last drawn in. The panel goes with its row.
    drawn: u64,
    /// `backend/model`, empty for the project's choice.
    model: String,
    effort: String,
    pub(super) note: String,
    /// Height as last drawn, to place it.
    height: f32,
    /// Put the focus in it once it is placed.
    focus: bool,
    /// The arrow's id, which takes the focus back on dismissal.
    trigger: Id,
}

/// Whether a review started for this pull request would need the repository's
/// required inputs: a second one in its existing workspace does not.
fn needs_inputs(s: &AppState, request: &ReviewRequest) -> bool {
    if request.input_values.is_some() {
        return false;
    }
    let declared = s
        .repo(&request.repo_id)
        .and_then(|r| r.required_inputs.as_ref())
        .is_some_and(|i| !i.is_empty());
    if !declared {
        return false;
    }
    let links = links(s, &request.repo_id);
    let workspaces = workspaces(s, &request.repo_id);
    active_review(&links, &workspaces, &request.repo_id, request.number).is_none()
}

/// Start a review without leaving the page: nothing here selects a workspace.
/// Does nothing while a start for the same pull request is under way.
pub fn start_review(s: &mut AppState, request: ReviewRequest) {
    let key = (request.repo_id.clone(), request.number);
    if s.reviews.starting.contains(&key) {
        return;
    }
    if needs_inputs(s, &request) {
        // The row reads "Starting" from the click, as the dialog may be busy.
        s.reviews.starting.insert(key);
        s.reviews.waiting_inputs.push_back(request);
        ask_inputs(s);
        return;
    }
    s.reviews.starting.insert(key.clone());
    s.reviews.started.remove(&key);
    s.reviews.failed_at.remove(&key);
    s.project_page.requests.insert(key, request.clone());
    let repo = request.repo_id.clone();
    let command = ReviewCmd::Start(Box::new(request));
    crate::review_state::send_after_writes(s, &repo, command);
}

/// Put the longest-waiting review's inputs to the user, once the one dialog
/// they are asked in is free. Its Create sends the request back to
/// [`start_review`].
pub fn ask_inputs(s: &mut AppState) {
    if s.new_workspace.is_some() || !s.setup.reviews.is_empty() {
        return;
    }
    let Some(request) = s.reviews.waiting_inputs.pop_front() else {
        return;
    };
    // Nothing to ask any more, and the dialog would create a workspace.
    if !needs_inputs(s, &request) {
        inputs_over(s, &request);
        start_review(s, request);
        return;
    }
    crate::views::new_workspace::begin(s, Some(request.repo_id.clone()));
    match s.new_workspace.as_mut() {
        Some(st) => st.review = Some(Box::new(request)),
        // The repository is gone: nothing left to start.
        None => inputs_over(s, &request),
    }
}

/// The dialog's Create: start the review with what was asked for.
pub fn inputs_answered(s: &mut AppState, request: ReviewRequest) {
    inputs_over(s, &request);
    start_review(s, request);
}

/// The dialog is done with a review's inputs, answered or cancelled.
pub fn inputs_over(s: &mut AppState, request: &ReviewRequest) {
    let key = (request.repo_id.clone(), request.number);
    s.reviews.starting.remove(&key);
}

pub(super) fn links(s: &AppState, repo: &str) -> Links {
    s.scm
        .links
        .get(repo)
        .into_iter()
        .flatten()
        .map(|l| (l.workspace_id.clone(), l.clone()))
        .collect()
}

fn workspaces<'a>(s: &'a AppState, repo: &str) -> Vec<&'a Workspace> {
    s.workspaces
        .iter()
        .filter(|w| w.repository_id == repo)
        .collect()
}

/// What the review or the own workspace waits for, and where.
pub(super) fn asking(s: &AppState, workspace: &str) -> Option<(String, AgentState, &'static str)> {
    use crate::backend::PromptKind;
    // A session the workspace's list flags comes first, as it is where the
    // question is even before its prompt has arrived here.
    let flagged = s
        .sessions
        .get(workspace)
        .and_then(|list| list.iter().find(|c| c.needs_attention));
    let found = match flagged {
        Some(session) => s
            .agents
            .prompts
            .get_key_value(&session.id)
            .filter(|(_, p)| !p.is_empty()),
        None => s
            .agents
            .prompts
            .iter()
            .filter(|(_, p)| p.first().is_some_and(|p| p.workspace_id == workspace))
            .min_by_key(|(_, p)| p[0].received),
    };
    let Some((session, pending)) = found else {
        let session = flagged?;
        let (glyph, key) = match session.attention_kind {
            Some(AttentionKind::Plan) => (AgentState::Plan, "pr_ws_plan"),
            _ => (AgentState::NeedsYou, "pr_ws_waiting"),
        };
        return Some((session.id.clone(), glyph, key));
    };
    let has = |kind| pending.iter().any(|p| p.info.kind == kind);
    let (glyph, key) = if has(PromptKind::Plan) {
        (AgentState::Plan, "pr_ws_plan")
    } else if has(PromptKind::Permission) {
        (AgentState::NeedsYou, "pr_ws_approval")
    } else {
        (AgentState::NeedsYou, "pr_ws_question")
    };
    Some((session.clone(), glyph, key))
}

fn needs_attention(s: &AppState, workspace: &str) -> bool {
    asking(s, workspace).is_some()
}

/// What a cell shows, copied out of the state so its buttons can act on it.
struct Shown {
    link: Option<Link>,
    /// The workspace link goes below the button.
    link_last: bool,
    button: Option<(String, Option<ReviewRequest>)>,
    note: Option<String>,
    pending: bool,
    error: Option<String>,
}

struct Link {
    workspace: String,
    name: String,
    session: Option<String>,
    glyph: AgentState,
    state: Option<String>,
}

impl Shown {
    fn link(link: Link) -> Self {
        Shown {
            link: Some(link),
            ..Shown::empty()
        }
    }

    fn empty() -> Self {
        Shown {
            link: None,
            link_last: false,
            button: None,
            note: None,
            pending: false,
            error: None,
        }
    }

    fn button(label: String) -> Self {
        Shown {
            button: Some((label, None)),
            ..Shown::empty()
        }
    }
}

fn link_to(
    ws: &Workspace,
    glyph: AgentState,
    state: Option<String>,
    session: Option<String>,
) -> Link {
    Link {
        workspace: ws.id.clone(),
        name: ws.name.clone(),
        session,
        glyph,
        state,
    }
}

fn resting(ws: &Workspace) -> AgentState {
    if ws.sleeping {
        AgentState::Sleeping
    } else {
        AgentState::Done
    }
}

fn day(at_ms: i64) -> Option<(bool, String)> {
    let at = chrono::DateTime::from_timestamp_millis(at_ms)?.with_timezone(&chrono::Local);
    Some(format_day(at, chrono::Local::now()))
}

fn dated(
    at_ms: Option<i64>,
    relative: &'static str,
    date: &'static str,
    plain: &'static str,
) -> String {
    match at_ms.and_then(day) {
        None => tr("common", plain).to_owned(),
        Some((true, when)) => tf("common", relative, &[("when", &when)]),
        Some((false, when)) => tf("common", date, &[("date", &when)]),
    }
}

/// The cell's content, the fork warning and the skipped-setup note.
fn describe(
    s: &mut AppState,
    repo: &str,
    pr: &PullRequest,
    user: Option<&str>,
    links: &Links,
) -> (Shown, bool, bool, bool) {
    let key: ReviewKey = (repo.to_owned(), pr.number);
    let state: &AppState = s;
    let workspaces = workspaces(state, repo);
    let changes = state
        .reviews
        .changes
        .get(repo)
        .map_or(&[][..], Vec::as_slice);
    let attention = |id: &str| needs_attention(state, id);
    let relation = review::relation(&Input {
        pr,
        repo,
        workspaces: &workspaces,
        links,
        needs_attention: &attention,
        changes,
        current_user: user,
    });
    let active = active_review(links, &workspaces, repo, pr.number);
    let review_session =
        active.and_then(|(_, l)| l.review_run.as_ref().map(|r| r.chat_session_id.clone()));
    let under_way = matches!(
        relation,
        Relation::Reviewing { .. } | Relation::NeedsYou { .. }
    );
    let timed = matches!(
        relation,
        Relation::Reviewing { .. } | Relation::Reviewed { .. } | Relation::ReviewedBefore { .. }
    );
    let own = matches!(relation, Relation::OwnWorkspace { .. });
    let pending = state.reviews.starting.contains(&key);
    // How the last click came to nothing: the backend's words, or a workspace
    // that is busy with something other than this review.
    let failure: Option<Option<String>> = match state.reviews.started.get(&key) {
        Some(Err(error)) => Some(Some(error.clone())),
        Some(Ok(started)) if started.outcome == ReviewOutcome::AlreadyRunning => {
            let stored = links.get(&started.link.link.workspace_id);
            let running = [stored, Some(&started.link)]
                .into_iter()
                .flatten()
                .any(|l| {
                    matches!(
                        review_progress(l),
                        Some(ReviewRunState::Running | ReviewRunState::Waiting)
                    )
                });
            (!running).then_some(None)
        }
        _ => None,
    };
    let run_started = active
        .and_then(|(_, l)| l.review_run.as_ref())
        .and_then(|r| chrono::DateTime::parse_from_rfc3339(&r.started_at).ok())
        .map(|d| d.timestamp_millis());

    let workspace: Option<&Workspace> = match &relation {
        Relation::NeedsYou { workspace, .. }
        | Relation::Reviewing { workspace, .. }
        | Relation::OwnWorkspace { workspace }
        | Relation::Unfinished { workspace, .. }
        | Relation::ReviewUnknown { workspace }
        | Relation::NewCommits { workspace, .. }
        | Relation::Reviewed { workspace, .. } => Some(workspace),
        _ => active.map(|(w, _)| w),
    };
    // Only a clear "not a fork" is trusted, as in the backend.
    let fork = pr.is_fork != Some(false)
        && !own
        && workspace.is_none_or(|w| w.code_trust != CodeTrust::Trusted);
    let skipped = workspace.is_some_and(|w| state.reviews.setup_skipped.contains(&w.id));

    let body = || match &relation {
        Relation::NeedsYou { workspace, .. } => {
            let found = asking(state, &workspace.id);
            let (session, glyph, text) = match found {
                Some((session, glyph, key)) => (Some(session), glyph, key),
                None => (
                    review_session.clone(),
                    AgentState::NeedsYou,
                    "pr_ws_waiting",
                ),
            };
            Shown::link(link_to(
                workspace,
                glyph,
                Some(tr("common", text).into()),
                session,
            ))
        }
        Relation::Reviewing {
            workspace,
            started_at,
        } => {
            let since = started_at
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|d| d.timestamp_millis());
            let text = match since {
                None => tr("common", "pr_ws_reviewing_unknown").to_owned(),
                Some(since) => tf(
                    "common",
                    "pr_ws_reviewing",
                    &[(
                        "time",
                        &format_running(since, chrono::Utc::now().timestamp_millis()),
                    )],
                ),
            };
            Shown::link(link_to(
                workspace,
                AgentState::Running,
                Some(text),
                review_session.clone(),
            ))
        }
        Relation::OwnWorkspace { workspace } => {
            let asked = asking(state, &workspace.id);
            let glyph = asked
                .as_ref()
                .map_or_else(|| state.workspace_state(workspace), |(_, glyph, _)| *glyph);
            let session = asked.map(|(s, ..)| s);
            Shown::link(link_to(
                workspace,
                glyph,
                Some(tr("common", "pr_ws_yours").into()),
                session,
            ))
        }
        Relation::Unfinished { workspace, stopped } => {
            let text = if *stopped {
                "pr_ws_stopped"
            } else {
                "pr_ws_failed"
            };
            let mut shown = Shown::link(link_to(
                workspace,
                AgentState::Stopped,
                Some(tr("common", text).into()),
                review_session.clone(),
            ));
            shown.button = Some((tr("common", "pr_ws_review_again").into(), None));
            shown
        }
        Relation::ReviewUnknown { workspace } => {
            let mut shown = Shown::link(link_to(
                workspace,
                AgentState::Idle,
                Some(tr("common", "pr_ws_review_workspace").into()),
                None,
            ));
            shown.button = Some((tr("common", "pr_ws_review_again").into(), None));
            shown
        }
        Relation::NewCommits { workspace, count } => {
            let label = match count.filter(|c| *c > 0) {
                Some(count) => tf("common", "pr_ws_review_new", &[("count", &count)]),
                None => tr("common", "pr_ws_review_changes").to_owned(),
            };
            let mut shown = Shown::link(link_to(workspace, resting(workspace), None, None));
            shown.button = Some((label, None));
            shown.link_last = true;
            shown
        }
        Relation::Reviewed {
            workspace,
            link,
            up_to_date,
        } => {
            let at = reviewed_at_ms(&link.link);
            let text = if *up_to_date {
                dated(
                    at,
                    "pr_ws_nothing_new_relative",
                    "pr_ws_nothing_new_date",
                    "pr_ws_reviewed",
                )
            } else {
                dated(
                    at,
                    "pr_ws_reviewed_relative",
                    "pr_ws_reviewed_date",
                    "pr_ws_reviewed",
                )
            };
            Shown::link(link_to(workspace, resting(workspace), Some(text), None))
        }
        Relation::ReviewedBefore { at_ms, .. } => {
            let mut shown = Shown::button(tr("common", "pr_ws_review_again").into());
            shown.note = Some(dated(
                *at_ms,
                "pr_ws_you_reviewed_relative",
                "pr_ws_you_reviewed_date",
                "pr_ws_you_reviewed",
            ));
            shown
        }
        Relation::NotReviewed => Shown::button(tr("common", "pr_ws_review").into()),
    };
    let review_link = |glyph| active.map(|(w, _)| link_to(w, glyph, None, None));
    // What the backend says is under way beats the click's own state.
    let mut failed = false;
    let shown = if under_way {
        body()
    } else if pending {
        Shown {
            link: review_link(AgentState::Running),
            pending: true,
            ..Shown::empty()
        }
    } else if let Some(failure) = &failure {
        failed = true;
        let glyph = if failure.is_none() {
            AgentState::Running
        } else {
            AgentState::Stopped
        };
        let error = match failure {
            None => tr("common", "pr_ws_busy").to_owned(),
            Some(error) => tf("common", "pr_ws_start_failed", &[("error", error)]),
        };
        Shown {
            link: review_link(glyph),
            // The same as was asked; the arrow changes it.
            button: Some((
                tr("common", "pr_ws_try_again").into(),
                state.project_page.requests.get(&key).cloned(),
            )),
            error: Some(error),
            ..Shown::empty()
        }
    } else {
        body()
    };
    // A review that started after a failed click makes its reason stale, and
    // so does a workspace of your own on the branch.
    if failed {
        let failed_at = s.reviews.failed_at.get(&key).copied();
        if own || run_started.zip(failed_at).is_some_and(|(run, at)| run > at) {
            s.reviews.started.remove(&key);
            s.reviews.failed_at.remove(&key);
        }
    }
    (shown, fork, skipped, timed)
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    pr: &PullRequest,
    user: Option<&str>,
    links: &Links,
) {
    let (shown, fork, skipped, timed) = describe(s, repo, pr, user, links);
    // Where the focus goes while "Starting…" stands in for the buttons.
    let cell = cell_id(repo, pr.number);
    if shown.pending || ui.memory(|m| m.has_focus(cell)) {
        let area = ui.max_rect();
        ui.interact(area, cell, Sense::focusable_noninteractive())
            .widget_info(|| {
                let name = tr("common", "pr_col_workspace");
                egui::WidgetInfo::labeled(egui::Role::Group, true, name)
            });
    }
    if timed {
        // "4m" and "yesterday" stay current.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(15));
    }
    let Shown {
        link,
        link_last,
        button,
        note,
        pending,
        error,
    } = shown;
    let (before, after) = if link_last {
        (None, link)
    } else {
        (link, None)
    };
    if let Some(link) = before {
        workspace_link(ui, s, t, &link);
    }
    if pending {
        let started = ui
            .data(|d| d.get_temp(Id::unique(("review-starting", repo, pr.number))))
            .unwrap_or_else(std::time::Instant::now);
        ui.data_mut(|d| d.insert_temp(Id::unique(("review-starting", repo, pr.number)), started));
        loading_label(ui, t, tr("common", "pr_ws_starting"), started);
    } else {
        ui.data_mut(|d| {
            d.remove::<std::time::Instant>(Id::unique(("review-starting", repo, pr.number)))
        });
    }
    if let Some((label, request)) = button {
        split_button(ui, s, t, repo, pr, &label, request);
    }
    if let Some(link) = after {
        workspace_link(ui, s, t, &link);
    }
    let caption = |ui: &mut Ui, text: &str, color| {
        ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .font(Type::Caption.font())
                    .color(color),
            )
            .wrap(),
        )
    };
    if let Some(note) = note {
        caption(ui, &note, t.c.text_muted);
    }
    if let Some(error) = error {
        caption(ui, &error, t.c.status_stopped)
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Alert, true, &error));
    }
    if fork {
        caption(ui, tr("common", "pr_ws_fork"), t.c.text_muted);
    }
    if skipped {
        caption(ui, tr("common", "pr_ws_setup_skipped"), t.c.text_muted);
    }
}

fn cell_id(repo: &str, number: u64) -> Id {
    Id::unique(("review-cell", repo, number))
}

fn workspace_link(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, link: &Link) {
    let width = ui.available_width();
    let glyph_w = GlyphSize::X1.side() + 8.0;
    let name = truncated(
        ui,
        &link.name,
        Type::BodyStrong.font(),
        t.c.text_primary,
        width - glyph_w,
    );
    let (rect, response) =
        ui.allocate_exact_size(vec2(glyph_w + name.size().x, 20.0), Sense::click());
    let label = match &link.state {
        Some(state) => tf(
            "common",
            "pr_ws_link_aria",
            &[("name", &link.name), ("state", state)],
        ),
        None => tf("common", "repo_link_badge_aria", &[("name", &link.name)]),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let glyph = Rect::from_center_size(
        pos2(rect.left() + GlyphSize::X1.side() / 2.0, rect.center().y),
        Vec2::splat(GlyphSize::X1.side()),
    );
    agent_status::paint(ui, glyph, t, link.glyph, GlyphSize::X1, true);
    let at = pos2(rect.left() + glyph_w, rect.center().y - name.size().y / 2.0);
    let name_width = name.size().x;
    ui.painter().galley(at, name, t.c.text_primary);
    if response.hovered() {
        ui.painter().hline(
            at.x..=at.x + name_width,
            rect.bottom() - 2.0,
            Stroke::new(1.0, t.c.text_primary),
        );
    }
    if response.has_focus() {
        paint_focus_ring(ui.painter(), rect.expand(2.0), 3.0, t);
    }
    let response = response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(&link.name);
    // The second click of a double click on "Review" can land here.
    if response.clicked() && !response.double_clicked() && !response.triple_clicked() {
        s.act(Action::SelectWorkspace(link.workspace.clone()));
        if let Some(session) = &link.session {
            s.act(Action::SelectSession {
                workspace_id: link.workspace.clone(),
                chat_session_id: session.clone(),
            });
        }
    }
    if let Some(state) = &link.state {
        ui.add(
            egui::Label::new(
                egui::RichText::new(state)
                    .font(Type::Caption.font())
                    .color(t.c.text_muted),
            )
            .wrap(),
        );
    }
}

/// "Review" with the project's settings, and an arrow for a one-off change.
fn split_button(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    pr: &PullRequest,
    label: &str,
    request: Option<ReviewRequest>,
) {
    const ARROW: f32 = 26.0;
    let font = sans(Type::Caption.size(), Weight::Medium);
    let max = (ui.available_width() - ARROW - 8.0 - 8.0 - 18.0).max(1.0);
    let galley = ui
        .painter()
        .layout(label.to_owned(), font, t.c.text_primary, max);
    let height = (galley.size().y + 10.0).max(30.0);
    let width = galley.size().x + 16.0 + 18.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width + ARROW, height), Sense::hover());
    let main = Rect::from_min_size(rect.min, vec2(width, height));
    let arrow = Rect::from_min_max(pos2(main.right(), rect.top()), rect.max);
    let r = radius(t.radii.md).at_least(0);
    let border = t.c.text_primary.gamma_multiply(0.4);
    let part = |ui: &mut Ui, area: Rect, id: &str, corners: egui::CornerRadius| {
        let response = ui.interact(area, ui.scope_id().with((id, pr.number)), Sense::click());
        let fill = if response.hovered() {
            t.c.app_bg.blend(t.c.hover_bg)
        } else {
            t.c.app_bg
        };
        ui.painter().rect(
            area,
            corners,
            fill,
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        if response.has_focus() {
            paint_focus_ring(ui.painter(), area, t.radii.md, t);
        }
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    };
    let main_response = part(
        ui,
        main,
        "review-main",
        egui::CornerRadius { ne: 0, se: 0, ..r },
    );
    let name = tf(
        "common",
        "pr_ws_button_aria",
        &[("label", &label), ("number", &pr.number)],
    );
    main_response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(main.left() + 15.0, main.center().y), Vec2::splat(14.0)),
        "show",
        t.c.text_primary,
    );
    ui.painter().galley(
        pos2(main.left() + 26.0, main.center().y - galley.size().y / 2.0),
        galley,
        t.c.text_primary,
    );
    // A held Enter must not start a second time.
    let repeated = main_response.has_focus()
        && ui.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        repeat: true,
                        key: Key::Enter | Key::Space,
                        ..
                    }
                )
            })
        });
    if main_response.clicked() && !repeated {
        ui.memory_mut(|m| m.request_focus(cell_id(repo, pr.number)));
        start_review(
            s,
            request.unwrap_or_else(|| ReviewRequest {
                repo_id: repo.to_owned(),
                number: pr.number,
                ..Default::default()
            }),
        );
    }
    let open = s
        .project_page
        .options
        .as_ref()
        .is_some_and(|o| o.number == pr.number);
    let arrow_response = part(
        ui,
        arrow,
        "review-arrow",
        egui::CornerRadius { nw: 0, sw: 0, ..r },
    );
    let name = tf("common", "pr_ws_options_aria", &[("number", &pr.number)]);
    arrow_response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, &name));
    icons::paint(
        ui.painter(),
        Rect::from_center_size(arrow.center(), Vec2::splat(12.0)),
        "chevron-down",
        t.c.text_primary,
    );
    if let Some(options) = &mut s.project_page.options
        && options.number == pr.number
    {
        options.anchor = arrow;
        options.drawn = ui.ctx().cumulative_frame_nr();
    }
    if arrow_response.clicked() {
        if open {
            s.project_page.options = None;
        } else {
            s.project_page.options = Some(Options {
                number: pr.number,
                title: pr.title.clone(),
                anchor: arrow,
                drawn: ui.ctx().cumulative_frame_nr(),
                model: String::new(),
                effort: String::new(),
                note: String::new(),
                height: 320.0,
                focus: true,
                trigger: arrow_response.id,
            });
            crate::review_state::load_settings(s, repo);
        }
    }
}

/// The models a review can run on: an ACP agent can't be held to read-only.
pub(crate) fn review_models(s: &AppState) -> Vec<PickerModel> {
    use claudette::agent_backend::AgentBackendRuntimeHarness as Harness;
    let acp: Vec<&str> = s
        .agents
        .backends
        .iter()
        .filter(|b| {
            matches!(
                b.effective_harness(),
                Harness::Acp | Harness::AntigravityAcp
            )
        })
        .map(|b| b.id.as_str())
        .collect();
    model_picker::registry(&s.agents.backends, s.agents.gates)
        .into_iter()
        .filter(|m| m.available())
        .filter(|m| !m.backend_id.as_deref().is_some_and(|id| acp.contains(&id)))
        .collect()
}

// Curated Claude models carry no provider. Naming "anthropic" for them keeps
// the model alone from resolving to another backend.
pub(crate) fn provider_of(m: &PickerModel) -> &str {
    m.backend_id.as_deref().unwrap_or("anthropic")
}

pub(crate) fn model_value(m: &PickerModel) -> String {
    format!("{}/{}", provider_of(m), m.id)
}

pub(crate) fn model_label(m: &PickerModel) -> String {
    if m.backend_id.is_some() {
        format!("{} / {}", m.group, m.label)
    } else {
        m.label.clone()
    }
}

/// The entry of a stored model, if the picker has it.
pub(crate) fn stored_model<'a>(
    models: &'a [PickerModel],
    model: Option<&str>,
    backend: Option<&str>,
) -> Option<&'a PickerModel> {
    let model = model?;
    models
        .iter()
        .find(|m| m.id == model && backend.is_none_or(|b| b.is_empty() || provider_of(m) == b))
}

pub(crate) fn issue_text(
    issue: &claudette::pr_review::model::ReviewModelIssue,
    default_backend: bool,
) -> String {
    use claudette::pr_review::model::ReviewModelIssueCode as Code;
    let key = match issue.code {
        Code::BackendUnavailable if default_backend && issue.backend == "default" => {
            "repo_review_issue_default_unavailable"
        }
        Code::BackendUnavailable => "repo_review_issue_backend_unavailable",
        Code::BackendDisabled => "repo_review_issue_backend_disabled",
        Code::BackendNotAllowed => "repo_review_issue_backend_not_allowed",
        Code::ModelNotFound => "repo_review_issue_model_not_found",
    };
    tf("settings", key, &[("backend", &issue.backend)])
}

/// The panel behind a row's arrow: model, effort and a note for one review.
/// Drawn over the page, not as a popup, so the lists in it can be popups.
pub(super) fn options_panel(ctx: &Context, s: &mut AppState, t: &ThemeTokens) {
    // A frame after the panel closed: egui's own Tab step is over by then.
    if let Some(arrow) = s.project_page.refocus.take() {
        ctx.memory_mut(|m| m.request_focus(arrow));
        ctx.request_repaint();
    }
    let Some(mut o) = s.project_page.options.clone() else {
        return;
    };
    // Its row is gone from the list: a row only scrolled away is still drawn.
    if o.drawn != ctx.cumulative_frame_nr() {
        s.project_page.options = None;
        return;
    }
    let repo = s.project_page.repo.clone();
    let settings = s.reviews.settings.get(&repo).cloned();
    let models = review_models(s);
    let saved = settings.as_ref().and_then(|r| r.as_ref().ok()).cloned();
    let choice = models.iter().find(|m| model_value(m) == o.model).cloned();
    // What the review would run on, to know which effort levels it takes.
    let effective = choice.clone().or_else(|| {
        let project = saved.as_ref().map(|i| &i.settings.model);
        match project.filter(|m| m.model.is_some()) {
            Some(m) => stored_model(&models, m.model.as_deref(), m.backend_id.as_deref()).cloned(),
            None => stored_model(
                &models,
                Some(
                    s.settings
                        .get("default_model")
                        .filter(|v| !v.is_empty())
                        .map_or("opus", String::as_str),
                ),
                s.settings.get("default_agent_backend").map(String::as_str),
            )
            .cloned(),
        }
    });
    let levels = model_picker::efforts(effective.as_ref());
    if !levels.contains(&o.effort.as_str()) {
        o.effort.clear();
    }

    let screen = ctx.content_rect();
    let width = 340.0f32.min(screen.width() - 16.0);
    let below = screen.bottom() - o.anchor.bottom() - 4.0 - 8.0;
    let above = o.anchor.top() - screen.top() - 4.0 - 8.0;
    let up = o.height > below && above > below;
    let max_height = (if up { above } else { below }).max(120.0);
    let left = (o.anchor.right() - width)
        .min(screen.right() - width - 8.0)
        .max(screen.left() + 8.0);
    let top = if up {
        (o.anchor.top() - 4.0 - o.height.min(max_height)).max(screen.top() + 8.0)
    } else {
        o.anchor.bottom() + 4.0
    };

    let popup_open = egui::Popup::is_any_open(ctx);
    // Before the panel's controls are drawn: egui steps the focus on Tab as
    // they register.
    let focused = ctx.memory(|m| m.focused());
    let mut close = false;
    let mut return_focus = false;
    // The first and last controls, where Tab leaves the panel.
    let (mut first, mut last) = (None, None);
    let mut start = false;
    let mut edit_prompt = false;
    let title = tf("common", "pr_ws_panel_title", &[("number", &o.number)]);
    let area = Area::new(Id::unique("review-options"))
        .order(Order::Foreground)
        .fixed_pos(pos2(left, top))
        .constrain(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(t.c.surface_overlay)
                .stroke(Stroke::new(1.0, t.c.border_subtle))
                .corner_radius(radius(t.radii.lg))
                .shadow(t.shadow_md.to_egui())
                .show(ui, |ui| {
                    ui.set_width(width - 2.0);
                    super::tabs::role(ui, egui::Role::Dialog, &title);
                    let scrolled = egui::ScrollArea::vertical()
                        .max_height(max_height)
                        // Or the area's last size caps it, and content that
                        // arrived since (the settings) scrolls out of sight.
                        .min_scrolled_height(max_height)
                        .show(ui, |ui| {
                            egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
                                ui.set_width(width - 34.0);
                                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                                let w = width - 34.0;
                                let label = |ui: &mut Ui, text: &str, font: egui::FontId, color| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(text).font(font).color(color),
                                        )
                                        .wrap(),
                                    );
                                };
                                let field = sans(Type::Caption.size(), Weight::Medium);
                                let caption = Type::Caption.font();
                                label(ui, &title, Type::BodyStrong.font(), t.c.text_primary);
                                label(ui, &o.title, caption.clone(), t.c.text_muted);
                                ui.add_space(6.0);
                                label(ui, tr("common", "pr_ws_model"), field.clone(), t.c.text_muted);
                                let project = saved.as_ref().map(|i| &i.settings.model);
                                let named = project.and_then(|m| {
                                    let entry = stored_model(
                                        &models,
                                        m.model.as_deref(),
                                        m.backend_id.as_deref(),
                                    );
                                    entry.map(model_label).or_else(|| m.model.clone())
                                });
                                let default = match named {
                                    Some(model) => tf(
                                        "common",
                                        "pr_ws_model_default_named",
                                        &[("model", &model)],
                                    ),
                                    None => tr("common", "pr_ws_model_default").to_owned(),
                                };
                                let mut options = vec![(String::new(), default)];
                                options
                                    .extend(models.iter().map(|m| (model_value(m), model_label(m))));
                                let id = Id::unique("review-model");
                                let trigger = ui.next_auto_id();
                                first = Some(trigger);
                                if let Some(value) =
                                    searchable::select(ui, t, id, &o.model, &options, w)
                                {
                                    o.model = value;
                                }
                                crate::views::settings::a11y::label(
                                    ui.ctx(),
                                    trigger,
                                    tr("common", "pr_ws_model"),
                                );
                                if o.focus {
                                    ui.memory_mut(|m| m.request_focus(trigger));
                                    o.focus = false;
                                }
                                if choice.is_none()
                                    && let Some(issue) =
                                        saved.as_ref().and_then(|i| i.model_issue.as_ref())
                                {
                                    label(
                                        ui,
                                        &issue_text(issue, false),
                                        caption.clone(),
                                        t.c.status_stopped,
                                    );
                                }
                                if !levels.is_empty() {
                                    ui.add_space(6.0);
                                    label(
                                        ui,
                                        tr("common", "pr_ws_effort"),
                                        field.clone(),
                                        t.c.text_muted,
                                    );
                                    let mut list =
                                        vec![("", tr("common", "pr_ws_effort_default"))];
                                    list.extend(
                                        levels.iter().map(|l| (*l, model_picker::effort_label(l))),
                                    );
                                    let id = Id::unique("review-effort");
                                    let trigger = ui.next_auto_id();
                                    if let Some(v) = widgets::select(ui, t, id, &o.effort, &list, w)
                                    {
                                        o.effort = v.to_owned();
                                    }
                                    crate::views::settings::a11y::label(
                                        ui.ctx(),
                                        trigger,
                                        tr("common", "pr_ws_effort"),
                                    );
                                }
                                ui.add_space(6.0);
                                label(ui, tr("common", "pr_ws_note"), field, t.c.text_muted);
                                let note = widgets::text_area(
                                    ui,
                                    t,
                                    Id::unique("review-note"),
                                    &mut o.note,
                                    3,
                                    false,
                                    "",
                                );
                                crate::views::settings::a11y::label(
                                    ui.ctx(),
                                    note.id,
                                    tr("common", "pr_ws_note"),
                                );
                                ui.add_space(6.0);
                                match &settings {
                                    Some(Ok(info)) => {
                                        use claudette::pr_review::settings::ReviewSettingSource as S;
                                        let key = match info.settings.prompt.source {
                                            S::Settings => "pr_ws_prompt_settings",
                                            S::Repo => "pr_ws_prompt_repo",
                                            S::Default | S::Request => "pr_ws_prompt_default",
                                        };
                                        label(ui, tr("common", key), caption, t.c.text_muted);
                                    }
                                    Some(Err(error)) => label(
                                        ui,
                                        &tf("common", "pr_ws_settings_error", &[("error", error)]),
                                        caption,
                                        t.c.status_stopped,
                                    ),
                                    None => {}
                                }
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if super::strip::text_link(
                                        ui,
                                        t,
                                        tr("common", "pr_ws_edit_prompt"),
                                    )
                                    .clicked()
                                    {
                                        edit_prompt = true;
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let button =
                                                Button::primary(tr("common", "pr_ws_start"))
                                                    .show(ui, t);
                                            last = Some(button.id);
                                            if button.clicked() {
                                                start = true;
                                            }
                                        },
                                    );
                                });
                            });
                        });
                    scrolled.content_size.y + 2.0
                })
                .inner
        });
    let rect = area.response.rect;
    // What it wants, not what it got: squeezed below the row, it moves above.
    if (area.inner - o.height).abs() > 0.5 {
        o.height = area.inner;
        ctx.request_repaint();
    }
    if !popup_open && !egui::Popup::is_any_open(ctx) {
        let key = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        // `consume_key` with no modifiers takes Shift+Tab too.
        let shift = ctx.input(|i| i.modifiers.shift);
        // Past either end of the panel is back to the arrow that opened it.
        if key(Modifiers::NONE, Key::Escape)
            || (focused.is_some() && focused == last && !shift && key(Modifiers::NONE, Key::Tab))
            || (focused.is_some() && focused == first && key(Modifiers::SHIFT, Key::Tab))
        {
            close = true;
            return_focus = true;
        }
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !rect.contains(p) && !o.anchor.contains(p))
        });
        close |= outside;
    }
    if return_focus {
        s.project_page.refocus = Some(o.trigger);
        ctx.request_repaint();
    }
    s.project_page.options = (!close && !start && !edit_prompt).then_some(o.clone());
    if start {
        ctx.memory_mut(|m| m.request_focus(cell_id(&repo, o.number)));
        start_review(
            s,
            ReviewRequest {
                repo_id: repo.clone(),
                number: o.number,
                model: choice.as_ref().map(|m| m.id.clone()),
                backend_id: choice.as_ref().map(|m| provider_of(m).to_owned()),
                effort: (!o.effort.is_empty()).then(|| o.effort.clone()),
                note: (!o.note.trim().is_empty()).then(|| o.note.clone()),
                ..Default::default()
            },
        );
    }
    if edit_prompt {
        s.settings_ui.focus_review_prompt = true;
        crate::views::settings::open_at(s, &format!("repo:{repo}"));
    }
}
