use super::*;
use crate::i18n;
use crate::state::tests_support::{repository, workspace};
use crate::theme::{DEFAULT_LIGHT, ThemeRegistry};
use egui::{FullOutput, Pos2, RawInput};

fn render(s: &mut AppState, width: f32, click: Option<&str>, shift: bool) -> FullOutput {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    let themes = ThemeRegistry::load();
    let tokens = themes.get(DEFAULT_LIGHT);
    ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
    let cx = Cx {
        t: &tokens,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: true,
            left_sidebar_open: true,
            zoom: 1.,
        },
        themes: &themes,
        appearance: &Default::default(),
        db_path: std::path::Path::new(""),
        version: "test",
    };
    let mut draw = |events: Vec<egui::Event>| {
        let mut out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 2400.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                show(ui, s, &cx);
            },
        );
        out.textures_delta.clear();
        out
    };
    let mut out = draw(vec![]);
    if let Some(target) = click {
        let pos = label(&out, target).center();
        let pointer = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers {
                shift,
                ..Default::default()
            },
        };
        draw(vec![
            egui::Event::ModifiersChanged(egui::Modifiers {
                shift,
                ..Default::default()
            }),
            egui::Event::PointerMoved(pos),
            pointer(true),
        ]);
        out = draw(vec![pointer(false)]);
    }
    out
}

fn state() -> AppState {
    let mut s = AppState::default();
    s.repos.push(repository("r"));
    s.workspaces.push(workspace("one"));
    s
}

fn frame(width: f32) -> FullOutput {
    render(&mut state(), width, None, false)
}

fn label(out: &FullOutput, text: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text().trim() == text => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                assert!(
                    shape.clip_rect.expand(1.).contains_rect(rect),
                    "clipped {text} at {rect:?} inside {:?}",
                    shape.clip_rect
                );
                Some(rect)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {text}"))
}

#[test]
fn actions_wrap_independently_when_sidebar_reopens() {
    for (w, rows) in [(292., 3), (450., 2), (830., 1)] {
        let out = frame(w);
        let button = label(&out, "New workspace");
        let title = label(&out, "Dashboard");
        let range = label(&out, "30 days");
        assert!(button.right() + 12. <= w);
        assert_eq!(title.bottom() < range.top(), rows > 1);
        assert_eq!(range.bottom() < button.top(), rows > 2);
    }
}

#[test]
fn long_translated_actions_stay_visible() {
    i18n::set_language("fr");
    let out = frame(292.);
    i18n::set_language("en");
    let range = label(&out, "30 jours");
    let button = label(&out, "Nouvel espace de travail");
    assert!(range.bottom() < button.top());
    assert!(button.right() + 12. <= 292.);
}

#[test]
fn usage_refresh_has_space_between_the_labels() {
    let out = frame(292.);
    let head = label(&out, "Plan usage left");
    let open = label(&out, "Open usage");
    assert!(
        head.bottom() < open.top() || head.right() + 26. + 4. + 8. <= open.left(),
        "{head:?}, {open:?}"
    );
}

#[test]
fn new_workspace_targets_the_most_recent_project_and_shift_keeps_the_picker() {
    let mut s = state();
    s.repos.push(repository("recent"));
    let mut ws = workspace("two");
    ws.repository_id = "recent".into();
    ws.created_at = "2026-12-01".into();
    s.workspaces.push(ws);
    render(&mut s, 292., Some("New workspace"), false);
    assert!(
        matches!(s.actions.last(), Some(Action::ShowNewWorkspace(Some(id))) if id=="recent"),
        "{:?}",
        s.actions.last()
    );
    s.actions.clear();
    render(&mut s, 830., Some("New workspace"), true);
    assert!(matches!(
        s.actions.last(),
        Some(Action::ShowNewWorkspace(None))
    ));
}

#[test]
fn needs_you_reopens_the_originating_session_instead_of_the_current_tab() {
    use crate::backend::{PromptInfo, PromptKind};
    use crate::state::tests_support::session;
    let mut s = state();
    s.sessions.insert(
        "one".into(),
        vec![session("active", "one"), session("review", "one")],
    );
    s.active_session.insert("one".into(), "active".into());
    s.agents.add_prompt(
        "one".into(),
        "review".into(),
        PromptInfo {
            tool_use_id: "ask".into(),
            tool_name: "AskUserQuestion".into(),
            kind: PromptKind::Question,
            via_mcp: false,
            input: serde_json::json!({"questions":[{"question":"Which color do you choose?"}]}),
        },
    );
    for (width, wrapped) in [(292., true), (447., true), (1187., false)] {
        let out = render(&mut s, width, None, false);
        let heading = label(&out, "Needs you");
        let question = label(&out, "Which color do you choose?");
        let answer = label(&out, "Answer");
        let usage = label(&out, "Plan usage left");
        assert!(heading.bottom() < question.top() && answer.bottom() < usage.top());
        assert_eq!(question.bottom() < answer.top(), wrapped);
    }
    render(&mut s, 447., Some("Answer"), false);
    assert!(
        matches!(s.actions.last(), Some(Action::JumpToPrompt{workspace_id,chat_session_id}) if workspace_id=="one" && chat_session_id=="review")
    );
    s.agents.resolve_prompt("review", "ask");
    let out = render(&mut s, 447., None, false);
    assert!(
        !out.shapes
            .iter()
            .any(|g| matches!(&g.shape,egui::Shape::Text(t) if t.galley.text()=="Answer"))
    );
}

#[test]
fn dashboard_only_offers_a_portfolio_for_live_factories_even_at_max_zoom() {
    use claudette::model::{FactoryStatus, MembershipRole};
    let mut s = state();
    s.factory.members.insert(
        "one".into(),
        crate::backend::factory::Member {
            factory_id: "sample".into(),
            factory_name: "Sample".into(),
            status: FactoryStatus::Completed,
            role: MembershipRole::Lead,
            lead_workspace_id: "one".into(),
            task_id: None,
            task_title: None,
            order: None,
            stage: None,
            running: 0,
            awaiting: 0,
        },
    );
    let out = render(&mut s, 292., None, false);
    assert!(
        !out.shapes
            .iter()
            .any(|sh| matches!(&sh.shape,egui::Shape::Text(t) if t.galley.text()=="All factories"))
    );
    s.factory.members.get_mut("one").unwrap().status = FactoryStatus::Paused;
    let out = render(&mut s, 292., None, false);
    let title = label(&out, "All factories");
    let new = label(&out, "New factory");
    assert!(!title.intersects(new));
    render(&mut s, 292., Some("New factory"), false);
    let Some(Action::Factory(setup @ crate::factory_state::FactoryAction::ShowSetup(None))) =
        s.actions.pop()
    else {
        panic!("new factory did not open global setup")
    };
    crate::factory_state::apply(&mut s, setup);
    assert_eq!(s.factory.setup.unwrap().repo_id.as_deref(), Some("r"));
}

#[test]
fn portfolio_aligns_heading_and_data_and_keeps_review_inside_the_card() {
    use crate::backend::factory::{Member, Portfolio};
    use crate::views::factory::portfolio::tests::row;
    use claudette::model::{FactoryStatus, MembershipRole};
    let mut s = state();
    s.factory.members.insert(
        "one".into(),
        Member {
            factory_id: "f".into(),
            factory_name: "Canary".into(),
            status: FactoryStatus::Active,
            role: MembershipRole::Lead,
            lead_workspace_id: "one".into(),
            task_id: None,
            task_title: None,
            order: None,
            stage: None,
            running: 0,
            awaiting: 0,
        },
    );
    let mut sample = row("Canary", 2, 5.3);
    sample.total = 7;
    sample.done = 3;
    s.factory.dashboard.data = Some(std::sync::Arc::new(Portfolio {
        repo_id: None,
        rows: vec![sample],
        ended: vec![],
        proposals: vec![],
        working_on: Default::default(),
    }));
    let out = render(&mut s, 1187., None, false);
    for (column, value) in [
        ("Factory", "Canary"),
        ("Health", "No health reading yet"),
        ("Spend", "$5.30 / —"),
    ] {
        let x = label(&out, column).left();
        let y = label(&out, value).left();
        assert!((x - y).abs() < 1.5, "{column}: header {x}, value {y}");
    }
    for w in [292., 447., 1187.] {
        let out = render(&mut s, w, None, false);
        let new = label(&out, "New factory");
        let review = label(&out, "Review them");
        assert!(new.right() < w && review.right() < w);
        assert!(
            new.bottom() < review.top() && review.bottom() < label(&out, "Plan usage left").top()
        );
    }
    render(&mut s, 292., Some("Review them"), false);
    assert!(
        matches!(s.actions.last(),Some(Action::Factory(crate::factory_state::FactoryAction::OpenFactory{factory_id,tab:crate::factory_state::FactoryTab::Overview,..})) if factory_id=="Canary")
    );
}

#[test]
fn project_archive_tab_keeps_branch_clear_of_restore() {
    let mut s = state();
    s.sidebar.project = Some("r".into());
    s.project_page.show_archived("r");
    s.workspaces[0].status = claudette::model::WorkspaceStatus::Archived;
    s.workspaces[0].branch_name = "claudette/little-maple".into();
    let out = render(&mut s, 468., None, false);
    let restore = label(&out, "Restore");
    let branch = label(&out, "claudette/little-maple");
    assert!(branch.right() < restore.left());
    s.workspaces[0].name = "This name needs to wrap or end before a long branch".into();
    s.workspaces[0].branch_name = "feature/".repeat(16);
    let narrow = render(&mut s, 292., Some("Clean up…"), false);
    let restore = label(&narrow, "Restore");
    assert!(restore.right() <= 292. - 24.);
    assert!(s.cleanup.is_some());
}
