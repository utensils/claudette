use std::sync::Arc;

use claudette::scm::types::{PullRequest, PullRequestScope};
use egui::{FullOutput, Pos2, RawInput, Rect, vec2};

use super::slot::start_review;
use super::*;
use crate::backend::Command;
use crate::backend::code_trust::{AllowRequest, TrustCmd};
use crate::backend::review::{ReviewCmd, ReviewRequest};
use crate::backend::scm::{ListKind, ListPayload};
use crate::project::pulls::Filter;
use crate::state::tests_support::repository;
use crate::theme::ThemeTokens;
use crate::theme::{DEFAULT_LIGHT, ThemeRegistry};

fn context() -> (egui::Context, Arc<ThemeTokens>) {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    let tokens = ThemeRegistry::load().get(DEFAULT_LIGHT);
    ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
    (ctx, tokens)
}

fn input(events: Vec<egui::Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 900.0))),
        events,
        ..Default::default()
    }
}

fn texts(out: &FullOutput) -> Vec<String> {
    out.shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) => Some(t.galley.text().trim().to_owned()),
            _ => None,
        })
        .collect()
}

fn page(s: &mut AppState) -> Vec<String> {
    let (ctx, tokens) = context();
    let themes = ThemeRegistry::load();
    let appearance = Default::default();
    let cx = Cx {
        t: &tokens,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: false,
            left_sidebar_open: true,
            zoom: 1.0,
        },
        themes: &themes,
        appearance: &appearance,
        db_path: std::path::Path::new(""),
        version: "test",
    };
    let repo = s.repos[0].clone();
    let mut out = None;
    for _ in 0..2 {
        let mut frame = ctx.run_ui(input(Vec::new()), |ui| show(ui, s, &cx, &repo, true));
        frame.textures_delta.clear();
        out = Some(frame);
    }
    texts(&out.expect("drawn"))
}

fn listed(mut payload: ListPayload) -> AppState {
    payload.provider = Some("github".into());
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    let payload = Arc::new(payload);
    for scope in [PullRequestScope::Open, PullRequestScope::ReviewRequested] {
        s.scm
            .lists
            .insert(("r".into(), ListKind::Prs(scope)), payload.clone());
    }
    s
}

fn pull(number: u64, title: &str) -> PullRequest {
    serde_json::from_value(serde_json::json!({
        "number": number, "title": title, "state": "open",
        "url": "https://github.com/acme/widgets/pull/1", "author": "ada",
        "branch": "topic", "base": "main", "draft": false, "ci_status": null,
    }))
    .expect("pull request")
}

#[test]
fn the_page_lists_pull_requests_and_says_why_it_has_none() {
    let mut s = listed(ListPayload {
        pull_requests: vec![pull(7, "Keep the session alive")],
        current_user: Some("grace".into()),
        ..Default::default()
    });
    let shown = page(&mut s);
    assert!(
        shown.iter().any(|t| t.contains("Keep the session alive")),
        "{shown:?}"
    );

    let mut empty = listed(ListPayload {
        current_user: Some("grace".into()),
        ..Default::default()
    });
    let shown = page(&mut empty);
    assert!(!shown.iter().any(|t| t.contains("Keep the session alive")));

    let mut failed = listed(ListPayload {
        error: Some("gh: not signed in".into()),
        ..Default::default()
    });
    let shown = page(&mut failed);
    assert!(
        shown.iter().any(|t| t == "Could not load pull requests."),
        "{shown:?}"
    );
}

/// Fails when anything that senses clicks lies over a row after its controls.
#[test]
fn a_rows_review_button_takes_the_click() {
    let mut s = listed(ListPayload {
        pull_requests: vec![pull(7, "Keep the session alive")],
        current_user: Some("grace".into()),
        ..Default::default()
    });
    let (ctx, tokens) = context();
    let themes = ThemeRegistry::load();
    let appearance = Default::default();
    let cx = Cx {
        t: &tokens,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: false,
            left_sidebar_open: true,
            zoom: 1.0,
        },
        themes: &themes,
        appearance: &appearance,
        db_path: std::path::Path::new(""),
        version: "test",
    };
    let repo = s.repos[0].clone();
    let draw = |s: &mut AppState, events| {
        let mut frame = ctx.run_ui(input(events), |ui| show(ui, s, &cx, &repo, true));
        frame.textures_delta.clear();
        frame
    };
    draw(&mut s, Vec::new());
    draw(&mut s, Vec::new());
    let out = draw(&mut s, Vec::new());
    let at = out
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == "Review" => {
                Some(t.galley.rect.translate(t.pos.to_vec2()).center())
            }
            _ => None,
        })
        // The other is the column's heading.
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("a Review button");
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(at)],
        Vec::new(),
        vec![button(true)],
        Vec::new(),
        vec![button(false)],
        Vec::new(),
    ] {
        draw(&mut s, events);
    }
    assert!(
        s.outbox.iter().any(|c| matches!(
            c,
            Command::Review(ReviewCmd::Start(r)) if r.number == 7
        )),
        "{at:?}"
    );
}

#[test]
fn enter_never_allows_a_requested_fork() {
    let (ctx, tokens) = context();
    let mut s = AppState::default();
    s.reviews.request = Some(AllowRequest {
        request_id: "q".into(),
        workspace_id: "w".into(),
        workspace_name: "review".into(),
        head_sha: "abcdef0123".into(),
    });
    let draw = |s: &mut AppState, events| {
        ctx.run_ui(input(events), |ui| {
            crate::views::untrusted::dialog(ui.ctx(), &tokens, s);
        })
        .textures_delta
        .clear();
    };
    draw(&mut s, Vec::new());
    draw(&mut s, Vec::new());
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    draw(&mut s, vec![enter(true), enter(false)]);
    let answers: Vec<bool> = s
        .outbox
        .iter()
        .filter_map(|c| match c {
            Command::Trust(TrustCmd::Answer { allowed, .. }) => Some(*allowed),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [false]);
}

/// The page, drawn frame after frame in one context.
struct Page {
    ctx: egui::Context,
    tokens: Arc<ThemeTokens>,
}

impl Page {
    fn new() -> Self {
        let (ctx, tokens) = context();
        Self { ctx, tokens }
    }

    fn draw(&self, s: &mut AppState, events: Vec<egui::Event>) -> FullOutput {
        self.draw_on(s, input(events))
    }

    fn draw_on(&self, s: &mut AppState, input: RawInput) -> FullOutput {
        let themes = ThemeRegistry::load();
        let appearance = Default::default();
        let cx = Cx {
            t: &self.tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.0,
            },
            themes: &themes,
            appearance: &appearance,
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let repo = s.repos[0].clone();
        let mut frame = self.ctx.run_ui(input, |ui| show(ui, s, &cx, &repo, true));
        frame.textures_delta.clear();
        frame
    }
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .to_vec()
}

fn many(count: u64) -> AppState {
    listed(ListPayload {
        pull_requests: (1..=count)
            .map(|n| pull(n, &format!("Change number {n}")))
            .collect(),
        current_user: Some("grace".into()),
        ..Default::default()
    })
}

#[test]
fn a_repaint_reuses_the_view_until_an_input_changes() {
    let mut s = many(40);
    let page = Page::new();
    page.draw(&mut s, Vec::new());
    page.draw(&mut s, Vec::new());
    let first = s.project_page.view.clone().expect("built");
    page.draw(&mut s, Vec::new());
    let again = s.project_page.view.clone().expect("built");
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!((first.visible.len(), first.matches), (10, 40));

    s.project_page.query.search = "number 4".into();
    page.draw(&mut s, Vec::new());
    let searched = s.project_page.view.clone().expect("built");
    assert!(!Arc::ptr_eq(&first, &searched));
    assert_eq!(searched.matches, 2, "4 and 40");
}

#[test]
fn tab_reaches_rows_below_the_fold() {
    let mut s = many(40);
    s.project_page.open("r");
    s.project_page.show_all = true;
    let page = Page::new();
    page.ctx.enable_accesskit();
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    // The screen holds about eight of the forty rows.
    let goal = crate::i18n::tf(
        "common",
        "pr_ws_button_aria",
        &[
            ("label", &crate::i18n::t("common", "pr_ws_review")),
            ("number", &30),
        ],
    );
    let mut seen = Vec::new();
    for _ in 0..200 {
        page.draw(&mut s, key(egui::Key::Tab));
        let out = page.draw(&mut s, Vec::new());
        let Some(update) = out.platform_output.accesskit_update else {
            continue;
        };
        let label = update
            .nodes
            .iter()
            .find(|(id, _)| *id == update.focus)
            .and_then(|(_, node)| node.label().map(str::to_owned));
        if label.as_deref() == Some(goal.as_str()) {
            return;
        }
        seen.extend(label);
    }
    panic!("never got to {goal}: {seen:?}");
}

#[test]
fn leaving_the_pull_requests_tab_drops_its_filters_and_timer() {
    let mut s = many(3);
    s.project_page.open("r");
    let page = Page::new();
    page.draw(&mut s, Vec::new());
    s.project_page.filter = Filter::Mine;
    s.project_page.query.search = "x".into();
    s.project_page.tab = Tab::Archived;
    page.draw(&mut s, Vec::new());
    assert_eq!(s.project_page.filter, Filter::Open);
    assert!(s.project_page.query.is_empty());
    assert!(s.project_page.polled.is_none());
}

#[test]
fn tabs_and_the_table_say_what_they_are() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let out = page.draw(&mut s, Vec::new());
    let update = out.platform_output.accesskit_update.expect("a tree");
    let count = |role| {
        update
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == role)
            .count()
    };
    use egui::accesskit::Role;
    assert_eq!(count(Role::TabList), 1);
    assert_eq!(count(Role::Tab), 2);
    assert_eq!(count(Role::TabPanel), 1);
    assert_eq!(count(Role::Table), 1);
    assert_eq!(count(Role::ColumnHeader), 5);
    assert_eq!(count(Role::Row), 2);
    assert_eq!(count(Role::Cell), 10);
    let list = update.nodes.iter().find(|(_, n)| n.role() == Role::TabList);
    let name = list.and_then(|(_, n)| n.label());
    assert_eq!(name, Some(crate::i18n::t("common", "project_tabs_label")));
}

#[test]
fn a_flagged_chat_is_the_one_a_row_opens() {
    use crate::state::tests_support::{session, workspace};
    let mut s = AppState::default();
    s.workspaces.push(workspace("w"));
    let mut flagged = session("second", "w");
    flagged.needs_attention = true;
    flagged.attention_kind = Some(claudette::model::AttentionKind::Plan);
    s.sessions
        .insert("w".into(), vec![session("first", "w"), flagged]);
    let (session, _, text) = slot::asking(&s, "w").expect("waits");
    assert_eq!((session.as_str(), text), ("second", "pr_ws_plan"));
}

#[test]
fn the_review_options_take_the_focus_and_give_it_back() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let focused = |out: FullOutput| {
        let update = out.platform_output.accesskit_update?;
        update
            .nodes
            .iter()
            .find(|(id, _)| *id == update.focus)
            .and_then(|(_, node)| node.label().map(str::to_owned))
    };
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    let mut at = None;
    for _ in 0..60 {
        page.draw(&mut s, key(egui::Key::Tab));
        at = focused(page.draw(&mut s, Vec::new()));
        if at.as_deref() == Some(arrow.as_str()) {
            break;
        }
    }
    assert_eq!(at.as_deref(), Some(arrow.as_str()));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    let model = focused(page.draw(&mut s, Vec::new()));
    assert_eq!(
        model.as_deref(),
        Some(crate::i18n::t("common", "pr_ws_model"))
    );
    page.draw(&mut s, key(egui::Key::Escape));
    page.draw(&mut s, Vec::new());
    assert!(s.project_page.options.is_none());
    let back = focused(page.draw(&mut s, Vec::new()));
    assert_eq!(back.as_deref(), Some(arrow.as_str()));
}

#[test]
fn every_field_of_the_page_and_its_panel_has_a_name() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    let focus = tab_to(&page, &mut s, &arrow);
    assert!(focus);
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    let out = page.draw(&mut s, Vec::new());
    let update = out.platform_output.accesskit_update.expect("a tree");
    let named = |name: &str| update.nodes.iter().any(|(_, n)| n.label() == Some(name));
    for key in [
        "pr_search_label",
        "pr_filter_label",
        "pr_filter_person",
        "pr_ws_model",
        "pr_ws_effort",
        "pr_ws_note",
    ] {
        assert!(named(crate::i18n::t("common", key)), "{key}");
    }
    use egui::accesskit::Role;
    assert!(update.nodes.iter().any(|(_, n)| n.role() == Role::Dialog));
}

/// Press Tab until the control called `name` has the focus.
fn tab_to(page: &Page, s: &mut AppState, name: &str) -> bool {
    for _ in 0..60 {
        page.draw(s, key(egui::Key::Tab));
        let out = page.draw(s, Vec::new());
        if focused(out).as_deref() == Some(name) {
            return true;
        }
    }
    false
}

fn focused(out: FullOutput) -> Option<String> {
    let update = out.platform_output.accesskit_update?;
    update
        .nodes
        .iter()
        .find(|(id, _)| *id == update.focus)
        .and_then(|(_, node)| node.label().map(str::to_owned))
}

#[test]
fn starting_a_review_leaves_the_focus_in_its_row() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let button = crate::i18n::tf(
        "common",
        "pr_ws_button_aria",
        &[
            ("label", &crate::i18n::t("common", "pr_ws_review")),
            ("number", &1),
        ],
    );
    assert!(tab_to(&page, &mut s, &button));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    let at = focused(page.draw(&mut s, Vec::new()));
    assert_eq!(
        at.as_deref(),
        Some(crate::i18n::t("common", "pr_col_workspace"))
    );
}

#[test]
fn the_options_panel_goes_with_its_row() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    assert!(tab_to(&page, &mut s, &arrow));
    page.draw(&mut s, key(egui::Key::Enter));
    page.draw(&mut s, Vec::new());
    assert!(s.project_page.options.is_some());
    s.project_page.query.search = "number 2".into();
    page.draw(&mut s, Vec::new());
    assert!(s.project_page.options.is_none());
}

#[test]
fn right_click_on_a_rows_controls_opens_its_menu() {
    let mut s = many(1);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let out = page.draw(&mut s, Vec::new());
    let update = out.platform_output.accesskit_update.expect("a tree");
    let button = crate::i18n::tf(
        "common",
        "pr_ws_button_aria",
        &[
            ("label", &crate::i18n::t("common", "pr_ws_review")),
            ("number", &1),
        ],
    );
    for name in ["Change number 1", &button] {
        let bounds = update
            .nodes
            .iter()
            .filter(|(_, n)| n.label().is_some_and(|l| l.contains(name)))
            .find_map(|(_, n)| n.bounds())
            .expect(name);
        let at = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        page.draw(&mut s, vec![egui::Event::PointerMoved(at)]);
        page.draw(&mut s, vec![click(true)]);
        page.draw(&mut s, vec![click(false)]);
        page.draw(&mut s, Vec::new());
        assert!(egui::Popup::is_any_open(&page.ctx), "{name}");
        page.draw(&mut s, key(egui::Key::Escape));
        page.draw(&mut s, Vec::new());
    }
}

#[test]
fn a_review_that_needs_inputs_waits_for_the_one_dialog() {
    let mut s = many(1);
    s.repos[0].required_inputs =
        Some(serde_json::from_str(r#"[{"type":"string","key":"A","label":"A"}]"#).expect("inputs"));
    // Another creation holds the dialog.
    s.new_workspace = Some(Default::default());
    let request = |number| ReviewRequest {
        repo_id: "r".into(),
        number,
        ..Default::default()
    };
    start_review(&mut s, request(1));
    start_review(&mut s, request(2));
    tick(&mut s);
    let asked = |s: &AppState| {
        let open = s.new_workspace.as_ref()?;
        open.review.as_ref().map(|r| r.number)
    };
    assert_eq!(asked(&s), None);
    let key = |number| ("r".to_owned(), number);
    assert!(s.reviews.starting.contains(&key(1)) && s.reviews.starting.contains(&key(2)));
    s.new_workspace = None;
    tick(&mut s);
    assert_eq!(asked(&s), Some(1));
    // Answered: it starts, and the next one is asked.
    let mut first = *s
        .new_workspace
        .take()
        .and_then(|st| st.review)
        .expect("asked");
    first.input_values = Some(Default::default());
    inputs_answered(&mut s, first);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::Review(ReviewCmd::Start(r))) if r.number == 1
    ));
    tick(&mut s);
    assert_eq!(asked(&s), Some(2));
}

#[test]
fn cancelling_a_reviews_inputs_gives_the_row_back() {
    let mut s = many(1);
    s.repos[0].required_inputs =
        Some(serde_json::from_str(r#"[{"type":"string","key":"A","label":"A"}]"#).expect("inputs"));
    start_review(
        &mut s,
        ReviewRequest {
            repo_id: "r".into(),
            number: 1,
            ..Default::default()
        },
    );
    let (ctx, tokens) = context();
    let draw = |s: &mut AppState, events| {
        ctx.run_ui(input(events), |ui| {
            crate::views::new_workspace::show(ui.ctx(), &tokens, s);
        })
        .textures_delta
        .clear();
    };
    draw(&mut s, Vec::new());
    draw(&mut s, Vec::new());
    draw(&mut s, key(egui::Key::Escape));
    assert!(s.new_workspace.is_none());
    assert!(s.reviews.starting.is_empty());
}

#[test]
fn the_note_survives_its_row_scrolling_away() {
    let mut s = many(40);
    s.project_page.open("r");
    s.project_page.show_all = true;
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &3)]);
    assert!(tab_to(&page, &mut s, &arrow));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    assert!(tab_to(
        &page,
        &mut s,
        crate::i18n::t("common", "pr_ws_note")
    ));
    page.draw(&mut s, vec![egui::Event::Text("look at the locks".into())]);
    let wheel = vec![
        egui::Event::PointerMoved(egui::pos2(100.0, 800.0)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -3000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    page.draw(&mut s, wheel);
    for _ in 0..40 {
        page.draw(&mut s, Vec::new());
    }
    let note = s.project_page.options.as_ref().map(|o| o.note.clone());
    assert_eq!(note.as_deref(), Some("look at the locks"));
}

#[test]
fn start_review_is_tabbed_to_and_back_without_closing_the_panel() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    assert!(tab_to(&page, &mut s, &arrow));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    let edit = crate::i18n::t("common", "pr_ws_edit_prompt");
    let start = crate::i18n::t("common", "pr_ws_start");
    assert!(tab_to(&page, &mut s, edit));
    page.draw(&mut s, key(egui::Key::Tab));
    let out = page.draw(&mut s, Vec::new());
    assert_eq!(focused(out).as_deref(), Some(start));
    assert!(s.project_page.options.is_some());
    page.draw(
        &mut s,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
        ],
    );
    let out = page.draw(
        &mut s,
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    assert!(s.project_page.options.is_some());
    assert_eq!(focused(out).as_deref(), Some(edit));
}

#[test]
fn starting_from_the_panel_leaves_the_focus_in_its_row() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    assert!(tab_to(&page, &mut s, &arrow));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    assert!(tab_to(
        &page,
        &mut s,
        crate::i18n::t("common", "pr_ws_start")
    ));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    assert!(s.project_page.options.is_none());
    let at = focused(page.draw(&mut s, Vec::new()));
    assert_eq!(
        at.as_deref(),
        Some(crate::i18n::t("common", "pr_col_workspace"))
    );
}

#[test]
fn a_moved_head_in_the_mine_list_asks_for_the_counts_again() {
    let mine = |sha: &str| {
        let mut pr = pull(7, "Mine only");
        pr.head_sha = Some(sha.into());
        Arc::new(ListPayload {
            pull_requests: vec![pr],
            provider: Some("github".into()),
            ..Default::default()
        })
    };
    // The provider does not say who is signed in, so "Mine" is its own list.
    let mut s = listed(ListPayload::default());
    s.scm.lists.insert(
        ("r".into(), ListKind::Prs(PullRequestScope::Mine)),
        mine("a"),
    );
    let link = serde_json::from_value(serde_json::json!({
        "workspace_id": "w", "repo_id": "r", "kind": "pr", "number": 7,
        "url": "", "title": "", "purpose": "review", "reviewed_sha": "a",
        "reviewed_at": null, "review_head_sha": null, "created_at": "",
        "review_run": null,
    }))
    .expect("link");
    s.scm.links.insert("r".into(), vec![link]);
    let page = Page::new();
    let asks = |s: &AppState| {
        s.outbox
            .iter()
            .filter(|c| matches!(c, Command::Review(ReviewCmd::Changes { .. })))
            .count()
    };
    page.draw(&mut s, Vec::new());
    page.draw(&mut s, Vec::new());
    assert_eq!(asks(&s), 1);
    s.scm.lists.insert(
        ("r".into(), ListKind::Prs(PullRequestScope::Mine)),
        mine("b"),
    );
    page.draw(&mut s, Vec::new());
    assert_eq!(asks(&s), 2);
}

#[test]
fn another_lists_load_does_not_hold_up_refresh() {
    let mut s = many(1);
    let page = Page::new();
    page.ctx.enable_accesskit();
    // Arriving on the page asks for every list; only one answer is missing.
    page.draw(&mut s, Vec::new());
    s.scm.loading.clear();
    s.scm
        .loading
        .insert(("r".into(), ListKind::Prs(PullRequestScope::ReviewRequested)));
    let disabled = |s: &mut AppState| {
        page.draw(s, Vec::new());
        let out = page.draw(s, Vec::new());
        let update = out.platform_output.accesskit_update.expect("a tree");
        let name = crate::i18n::t("common", "repo_prs_refresh");
        let (_, node) = update
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(name))
            .expect("refresh");
        node.is_disabled()
    };
    assert!(!disabled(&mut s));
    s.project_page.filter = Filter::Review;
    assert!(disabled(&mut s));
}

#[test]
fn column_widths_are_measured_again_in_a_new_face() {
    let mut s = many(2);
    let page = Page::new();
    page.draw(&mut s, Vec::new());
    page.draw(&mut s, Vec::new());
    let first = s.project_page.view.clone().expect("built");
    // A chosen family arrives after its name: the same names, other faces.
    let mut fonts = crate::theme::fonts::definitions();
    let mono = fonts.families[&egui::FontFamily::Monospace].clone();
    for faces in fonts.families.values_mut() {
        faces.clone_from(&mono);
    }
    page.ctx.set_fonts(fonts);
    page.draw(&mut s, Vec::new());
    let second = s.project_page.view.clone().expect("built");
    assert_ne!(first.natural, second.natural);
}

#[test]
fn going_elsewhere_drops_the_pages_choices_and_settings_does_not() {
    let mut s = many(3);
    s.sidebar.project = Some("r".into());
    let page = Page::new();
    page.draw(&mut s, Vec::new());
    s.project_page.query.search = "x".into();
    // Settings covers the page; the sidebar's project stays.
    s.view = crate::state::View::Settings;
    tick(&mut s);
    assert_eq!(s.project_page.query.search, "x");
    s.view = crate::state::View::Dashboard;
    s.sidebar.project = None;
    tick(&mut s);
    assert!(s.project_page.query.is_empty());
}

#[test]
fn tab_gets_past_rows_taller_than_the_reach() {
    let mut s = many(12);
    let labels: Vec<claudette::scm::types::IssueLabel> = (0..40)
        .map(|n| claudette::scm::types::IssueLabel {
            name: format!("a rather long label {n}"),
            color: String::new(),
        })
        .collect();
    let prs = (1..=12)
        .map(|n| {
            let mut pr = pull(n, &format!("Change number {n}"));
            pr.labels = labels.clone();
            pr
        })
        .collect();
    let payload = Arc::new(ListPayload {
        pull_requests: prs,
        provider: Some("github".into()),
        current_user: Some("grace".into()),
        ..Default::default()
    });
    s.scm
        .lists
        .insert(("r".into(), ListKind::Prs(PullRequestScope::Open)), payload);
    s.project_page.open("r");
    s.project_page.show_all = true;
    let page = Page::new();
    page.ctx.enable_accesskit();
    let size = vec2(900.0, 600.0);
    let draw = |s: &mut AppState, events| {
        crate::ui::focus_ring::before_layout(&page.ctx);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        page.draw_on(s, input)
    };
    for _ in 0..3 {
        draw(&mut s, Vec::new());
    }
    let goal = crate::i18n::tf(
        "common",
        "pr_ws_button_aria",
        &[
            ("label", &crate::i18n::t("common", "pr_ws_review")),
            ("number", &12),
        ],
    );
    let mut seen = Vec::new();
    for _ in 0..200 {
        draw(&mut s, key(egui::Key::Tab));
        for _ in 0..3 {
            draw(&mut s, Vec::new());
        }
        let at = focused(draw(&mut s, Vec::new()));
        if at.as_deref() == Some(goal.as_str()) {
            return;
        }
        seen.extend(at);
    }
    panic!("never got to {goal}: {seen:?}");
}

#[test]
fn a_skipped_setup_is_said_in_the_row() {
    use crate::state::tests_support::workspace;
    let mut s = many(1);
    s.workspaces.push(workspace("w"));
    s.workspaces[0].repository_id = "r".into();
    let link = serde_json::from_value(serde_json::json!({
        "workspace_id": "w", "repo_id": "r", "kind": "pr", "number": 1,
        "url": "", "title": "", "purpose": "review", "reviewed_sha": null,
        "reviewed_at": null, "review_head_sha": null, "created_at": "",
        "review_run": null,
    }))
    .expect("link");
    s.scm.links.insert("r".into(), vec![link]);
    let note = crate::i18n::t("common", "pr_ws_setup_skipped");
    assert!(!page(&mut s).iter().any(|t| t == note));
    s.reviews.setup_skipped.insert("w".into());
    assert!(page(&mut s).iter().any(|t| t == note));
}

#[test]
fn a_linked_pull_request_is_shown_past_the_first_ten() {
    use crate::state::tests_support::workspace;
    let mut s = many(20);
    let page = Page::new();
    page.draw(&mut s, Vec::new());
    let rows = |s: &AppState| s.project_page.view.as_ref().expect("built").visible.len();
    assert_eq!(rows(&s), 10);
    s.workspaces.push(workspace("w"));
    s.workspaces[0].repository_id = "r".into();
    let link = serde_json::from_value(serde_json::json!({
        "workspace_id": "w", "repo_id": "r", "kind": "pr", "number": 15,
        "url": "", "title": "", "purpose": "review", "reviewed_sha": null,
        "reviewed_at": null, "review_head_sha": null, "created_at": "",
        "review_run": null,
    }))
    .expect("link");
    s.scm.links.insert("r".into(), vec![link]);
    page.draw(&mut s, Vec::new());
    assert_eq!(rows(&s), 11);
}

/// The bounds of the node called exactly `name`, in a window of `size`.
fn bounds(page: &Page, s: &mut AppState, size: egui::Vec2, name: &str) -> Option<Rect> {
    let sized = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    page.draw_on(s, sized());
    let out = page.draw_on(s, sized());
    let update = out.platform_output.accesskit_update.expect("a tree");
    let b = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(name))
        .and_then(|(_, n)| n.bounds())?;
    Some(Rect::from_min_max(
        egui::pos2(b.x0 as f32, b.y0 as f32),
        egui::pos2(b.x1 as f32, b.y1 as f32),
    ))
}

#[test]
fn the_search_box_takes_its_width_on_the_line_it_wraps_to() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    let name = crate::i18n::t("common", "pr_search_label");
    let field = bounds(&page, &mut s, vec2(680.0, 900.0), name).expect("the box");
    // 260 less the icon and the insets.
    assert!(field.width() > 200.0, "{field:?}");
}

#[test]
fn the_selects_are_as_wide_as_their_longest_choice() {
    let mut s = many(2);
    let page = Page::new();
    page.draw(&mut s, Vec::new());
    let short = s.project_page.view.clone().expect("built").selects;
    let mut pr = pull(1, "One");
    pr.labels = vec![claudette::scm::types::IssueLabel {
        name: "needs-another-look".into(),
        color: String::new(),
    }];
    let mut s = listed(ListPayload {
        pull_requests: vec![pr],
        current_user: Some("grace".into()),
        ..Default::default()
    });
    page.draw(&mut s, Vec::new());
    let long = s.project_page.view.clone().expect("built").selects;
    assert!(long[0] > short[0], "{short:?} {long:?}");
}

#[test]
fn the_options_panel_is_never_cut_off() {
    // At some of these heights the panel fits above its row but not below.
    let mut opened = 0;
    for height in (880..=1600).step_by(40) {
        let size = vec2(1100.0, height as f32);
        let mut s = many(2);
        // A tall panel: taller than the 320 it is first assumed to be.
        s.reviews
            .settings
            .insert("r".into(), Err("could not read the settings ".repeat(20)));
        let page = Page::new();
        page.ctx.enable_accesskit();
        page.draw(&mut s, Vec::new());
        let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
        // Below the fold there is no arrow to press.
        let Some(at) = bounds(&page, &mut s, size, &arrow) else {
            continue;
        };
        if at.max.y > size.y {
            continue;
        }
        opened += 1;
        let click = |pressed| egui::Event::PointerButton {
            pos: at.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let sized = |events| RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        page.draw_on(&mut s, sized(vec![egui::Event::PointerMoved(at.center())]));
        page.draw_on(&mut s, sized(vec![click(true)]));
        page.draw_on(&mut s, sized(vec![click(false)]));
        let mut out = page.draw_on(&mut s, sized(Vec::new()));
        for _ in 0..4 {
            out = page.draw_on(&mut s, sized(Vec::new()));
        }
        assert!(s.project_page.options.is_some(), "{height}: not open");
        let start = crate::i18n::t("common", "pr_ws_start");
        let whole = out.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == start => shape
                .clip_rect
                .contains_rect(t.galley.rect.translate(t.pos.to_vec2())),
            _ => false,
        });
        assert!(whole, "{height}: Start review is clipped");
    }
    assert!(opened > 6, "{opened}");
}

#[test]
fn every_tab_stop_has_a_name() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    for at in 0..40 {
        page.draw(&mut s, key(egui::Key::Tab));
        let out = page.draw(&mut s, Vec::new());
        let update = out.platform_output.accesskit_update.expect("a tree");
        let node = update.nodes.iter().find(|(id, _)| *id == update.focus);
        if let Some((_, node)) = node
            && node.role() != egui::accesskit::Role::Window
        {
            assert!(node.label().is_some(), "stop {at}: {node:?}");
        }
    }
}

#[test]
fn tabbing_back_out_of_the_options_returns_to_the_arrow() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    assert!(tab_to(&page, &mut s, &arrow));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    page.draw(
        &mut s,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
        ],
    );
    page.draw(
        &mut s,
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    assert!(s.project_page.options.is_none());
    let at = focused(page.draw(&mut s, Vec::new()));
    assert_eq!(at.as_deref(), Some(arrow.as_str()));
}

#[test]
fn tabbing_past_start_review_returns_to_the_arrow() {
    let mut s = many(2);
    let page = Page::new();
    page.ctx.enable_accesskit();
    page.draw(&mut s, Vec::new());
    let arrow = crate::i18n::tf("common", "pr_ws_options_aria", &[("number", &1)]);
    assert!(tab_to(&page, &mut s, &arrow));
    page.draw(&mut s, key(egui::Key::Enter));
    for _ in 0..3 {
        page.draw(&mut s, Vec::new());
    }
    assert!(tab_to(
        &page,
        &mut s,
        crate::i18n::t("common", "pr_ws_start")
    ));
    page.draw(&mut s, key(egui::Key::Tab));
    page.draw(&mut s, Vec::new());
    assert!(s.project_page.options.is_none());
    let at = focused(page.draw(&mut s, Vec::new()));
    assert_eq!(at.as_deref(), Some(arrow.as_str()));
}

#[test]
fn tab_reaches_every_archived_workspace_below_the_fold() {
    use crate::state::tests_support::workspace;
    let mut s = many(1);
    for n in 0..30 {
        let mut w = workspace(&format!("old{n}"));
        w.name = format!("old-{n:02}");
        w.repository_id = "r".into();
        w.status = claudette::model::WorkspaceStatus::Archived;
        w.created_at = format!("{:04}", 30 - n);
        s.workspaces.push(w);
    }
    s.project_page.show_archived("r");
    let page = Page::new();
    page.ctx.enable_accesskit();
    let draw = |s: &mut AppState, events| {
        crate::ui::focus_ring::before_layout(&page.ctx);
        page.draw(s, events)
    };
    for _ in 0..3 {
        draw(&mut s, Vec::new());
    }
    let goal = crate::i18n::tf("common", "dashboard_restore_named", &[("name", &"old-29")]);
    let mut seen = Vec::new();
    for _ in 0..200 {
        draw(&mut s, key(egui::Key::Tab));
        for _ in 0..3 {
            draw(&mut s, Vec::new());
        }
        let at = focused(draw(&mut s, Vec::new()));
        if at.as_deref() == Some(goal.as_str()) {
            return;
        }
        seen.extend(at);
    }
    panic!("never got to {goal}: {seen:?}");
}
