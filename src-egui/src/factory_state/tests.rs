use claudette::model::{DeliveryMode, MembershipRole, TaskRisk};

use super::*;
use crate::backend::factory::Member;
use crate::state::tests_support::workspace;

fn member(factory: &str, role: MembershipRole, lead: &str, task: Option<&str>) -> Member {
    Member {
        factory_id: factory.into(),
        factory_name: format!("{factory} name"),
        status: claudette::model::FactoryStatus::Active,
        role,
        lead_workspace_id: lead.into(),
        task_id: task.map(str::to_string),
        task_title: task.map(|t| format!("Task {t}")),
        order: task.map(|t| (0, 0, t.to_string())),
        stage: None,
        running: 0,
        awaiting: 0,
    }
}

fn sent(s: &mut AppState) -> Vec<Command> {
    std::mem::take(&mut s.outbox)
}

#[test]
fn opening_a_factory_selects_its_lead_on_the_tab_and_loads_it() {
    let mut s = AppState::default();
    s.workspaces.push(workspace("lead"));
    apply(
        &mut s,
        FactoryAction::OpenFactory {
            factory_id: "f".into(),
            lead_workspace_id: "lead".into(),
            tab: FactoryTab::Board,
        },
    );
    assert_eq!(s.selected_workspace.as_deref(), Some("lead"));
    assert_eq!(s.factory.tab("f"), FactoryTab::Board);
    assert!(sent(&mut s).iter().any(|c| matches!(
        c,
        Command::Factory(FactoryCmd::LoadFactory { factory_id }) if factory_id == "f"
    )));
    // A second request while that read is in flight sends nothing new.
    apply(
        &mut s,
        FactoryAction::SetTab {
            factory_id: "f".into(),
            tab: FactoryTab::Tracks,
        },
    );
    assert!(
        !sent(&mut s)
            .iter()
            .any(|c| matches!(c, Command::Factory(FactoryCmd::LoadFactory { .. })))
    );
    assert_eq!(s.factory.tab("f"), FactoryTab::Tracks);
    // An unknown lead workspace does not change the selection.
    apply(
        &mut s,
        FactoryAction::OpenFactory {
            factory_id: "g".into(),
            lead_workspace_id: "missing".into(),
            tab: FactoryTab::Overview,
        },
    );
    assert_eq!(s.selected_workspace.as_deref(), Some("lead"));
}

#[test]
fn portfolio_route_and_refresh_cadence() {
    let mut s = AppState::default();
    apply(&mut s, FactoryAction::OpenPortfolio("r".into()));
    assert_eq!(s.view, View::Portfolio);
    assert_eq!(s.factory.portfolio_repo.as_deref(), Some("r"));
    assert!(sent(&mut s).iter().any(|c| matches!(
        c,
        Command::Factory(FactoryCmd::LoadPortfolio { repo_id: Some(repo_id) }) if repo_id == "r"
    )));
    // Loading: not due again until it settles.
    assert!(
        s.factory
            .want_portfolio(Some("r"), Duration::ZERO)
            .is_none()
    );
    apply_update(
        &mut s,
        FactoryUpdate::Portfolio {
            repo_id: Some("r".into()),
            result: Err("boom".into()),
        },
    );
    let l = &s.factory.portfolios["r"];
    assert_eq!(l.error.as_deref(), Some("boom"));
    assert!(!l.due(PORTFOLIO_REFRESH));
    assert!(l.due(Duration::ZERO));
}

#[test]
fn tab_ids_round_trip() {
    for t in FactoryTab::ALL {
        assert_eq!(FactoryTab::parse(t.id()), Some(t));
    }
    assert_eq!(FactoryTab::parse("dashboard"), None);
    assert_eq!(FactoryTab::default(), FactoryTab::Overview);
}

#[test]
fn a_landed_change_rereads_the_factory_drawer_and_memberships() {
    let mut s = AppState::default();
    s.factory.drawer = Some(Drawer {
        factory_id: "f".into(),
        task_id: "t".into(),
        changes_open: true,
        change_note: "x".into(),
        ..Default::default()
    });
    s.factory
        .notes
        .insert("f:need:1".into(), InlineNote::default());
    s.factory.refused.insert("f".into(), "nope".into());
    apply_update(
        &mut s,
        FactoryUpdate::Changed {
            factory_id: "f".into(),
        },
    );
    let cmds = sent(&mut s);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::Factory(FactoryCmd::LoadFactory { .. })))
    );
    assert!(cmds.iter().any(
        |c| matches!(c, Command::Factory(FactoryCmd::LoadTask { task_id, .. }) if task_id == "t")
    ));
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::Factory(FactoryCmd::LoadMemberships)))
    );
    let d = s.factory.drawer.as_ref().unwrap();
    assert!(!d.changes_open && d.change_note.is_empty());
    assert!(s.factory.notes.is_empty());
    assert!(s.factory.refused.is_empty());
}

#[test]
fn setup_sheet_validates_by_step_and_builds_the_input() {
    let mut sheet = SetupSheet::new(None);
    let p = sheet.problems();
    assert!(p.contains(&(0, "Pick a project.".to_string())));
    assert!(p.contains(&(0, "Give the factory a name.".to_string())));
    sheet.repo_id = Some("r".into());
    sheet.name = "  Dark mode ".into();
    sheet.max_workers = "0".into();
    assert_eq!(sheet.problems()[0].0, 2);
    sheet.max_workers = "2".into();
    sheet.budget = "abc".into();
    assert!(sheet.problems().iter().any(|(_, m)| m.contains("budget")));
    sheet.budget = "$25".into();
    // No recipe yet: the defaults are still loading.
    assert_eq!(sheet.to_input(false).unwrap_err().0, 2);
    sheet.recipe = Some(claudette::factory::recipe::default_recipe());
    sheet.tasks = vec![
        DraftTask {
            title: "Tokens".into(),
            risk: Some(TaskRisk::Risky),
            ..Default::default()
        },
        DraftTask {
            title: " ".into(),
            ..Default::default()
        },
        DraftTask {
            title: "Switch".into(),
            risk: Some(TaskRisk::Routine),
            depends_on_index: vec![0],
            ..Default::default()
        },
    ];
    sheet.delivery = DeliveryMode::IntegrationBranch;
    sheet.integration_branch = " ".into();
    let input = sheet.to_input(false).unwrap();
    assert_eq!(input.name, "Dark mode");
    assert_eq!(input.max_workers, 2);
    assert_eq!(input.budget_usd, Some(25.0));
    assert_eq!(input.tasks.len(), 2);
    assert_eq!(input.tasks[0].risk, Some(TaskRisk::Risky));
    assert_eq!(input.tasks[1].depends_on_index, vec![0]);
    assert_eq!(input.integration_branch, None);
    // A broken recipe holds the sheet on Guardrails.
    let mut broken = claudette::factory::recipe::default_recipe();
    broken.roles.clear();
    sheet.recipe = Some(broken);
    assert!(
        sheet
            .problems()
            .iter()
            .any(|(st, m)| *st == 2 && m.contains("no lead role"))
    );
}

#[test]
fn recipe_draft_patches_only_what_changed() {
    let f = claudette::model::Factory {
        id: "f".into(),
        repository_id: "r".into(),
        lead_workspace_id: "l".into(),
        lead_session_id: None,
        name: "F".into(),
        goal: String::new(),
        recipe: claudette::factory::recipe::default_recipe(),
        permissions: Default::default(),
        max_workers: 3,
        budget_usd: None,
        status: claudette::model::FactoryStatus::Active,
        next_decision_seq: 1,
        created_at: String::new(),
        updated_at: String::new(),
        delivery_mode: Default::default(),
        integration_branch: None,
        pr_number: None,
        pr_url: None,
    };
    let mut d = RecipeDraft::from_factory(&f);
    assert!(!d.dirty(&f));
    let mut s = AppState::default();
    d.template_name = "Review draft".into();
    d.budget = "0".into();
    s.factory.recipe_drafts.insert(f.id.clone(), d.clone());
    apply_update(
        &mut s,
        FactoryUpdate::Changed {
            factory_id: f.id.clone(),
        },
    );
    let retained = s
        .factory
        .recipe_drafts
        .get(&f.id)
        .expect("an unrelated factory update erased the recipe form");
    assert_eq!(retained.template_name, "Review draft");
    assert_eq!(retained.patch(&f).unwrap().budget_usd, Some(Some(0.0)));
    d.permissions.auto_approve_tasks = true;
    d.budget = "50".into();
    let p = d.patch(&f).unwrap();
    assert!(p.permissions.unwrap().auto_approve_tasks);
    assert_eq!(p.budget_usd, Some(Some(50.0)));
    assert!(p.recipe.is_none() && p.max_workers.is_none());
    d.max_workers = "zero".into();
    assert!(d.patch(&f).is_err());
    assert!(d.dirty(&f));
}

#[test]
fn new_task_lines_and_workers_of() {
    let d = NewTaskDraft {
        title: " T ".into(),
        acceptance: "a\n \n b".into(),
        ..Default::default()
    };
    let t = d.to_new_task("f");
    assert_eq!(t.title, "T");
    assert_eq!(t.acceptance, vec!["a", "b"]);
    assert_eq!(t.risk, Some(TaskRisk::Routine));
    let mut ui = FactoryUi::default();
    ui.members.insert(
        "lead".into(),
        member("f", MembershipRole::Lead, "lead", None),
    );
    ui.members.insert(
        "w2".into(),
        member("f", MembershipRole::Worker, "lead", Some("b")),
    );
    ui.members.insert(
        "w1".into(),
        member("f", MembershipRole::Worker, "lead", Some("a")),
    );
    ui.members.insert(
        "x".into(),
        member("g", MembershipRole::Worker, "other", Some("c")),
    );
    let w: Vec<_> = ui
        .workers_of("f")
        .into_iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(w, vec!["w1", "w2"]);
    // Sidebar: workers follow their lead; others keep their place.
    let ids: Vec<String> = ["w2", "plain", "lead", "w1", "x"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let order = crate::views::factory::sidebar::group_order(&ids, &ui);
    let mut sorted = ids.clone();
    sorted.sort_by_key(|id| order[id]);
    // Workers go by their task, not by the incoming order (`compareChildren`).
    assert_eq!(sorted, vec!["plain", "lead", "w1", "w2", "x"]);
    let b = crate::views::factory::sidebar::Badge::of(&ui.members["w1"]);
    assert_eq!(b.name, "Task a");
    assert!(!b.lead && b.indent > 0.0);
}

#[test]
fn drawer_edit_patch_and_portfolio_helpers() {
    let task = claudette::model::FactoryTask {
        id: "t".into(),
        factory_id: "f".into(),
        title: "Old".into(),
        spec: "s".into(),
        acceptance: vec!["a".into()],
        out_of_scope: String::new(),
        stage: claudette::model::TaskStage::Backlog,
        blocked_reason: None,
        risk: TaskRisk::Routine,
        depends_on: Vec::new(),
        hot_files: Vec::new(),
        workspace_id: None,
        issue_number: None,
        issue_url: None,
        pr_number: None,
        pr_url: None,
        implement_role: None,
        review_role: None,
        sort_order: 0,
        created_at: String::new(),
        updated_at: String::new(),
    };
    let edit = TaskEdit {
        title: "New ".into(),
        spec: "s".into(),
        acceptance: "a".into(),
        out_of_scope: String::new(),
        hot_files: "src/a.rs\n".into(),
        risk: Some(TaskRisk::Routine),
    };
    let p = crate::views::factory::drawer::edit_patch(&task, &edit);
    assert_eq!(p.title.as_deref(), Some("New"));
    assert_eq!(p.hot_files, Some(vec!["src/a.rs".to_string()]));
    assert!(p.spec.is_none() && p.acceptance.is_none() && p.risk.is_none());

    use crate::views::factory::portfolio::tests::row;
    use crate::views::factory::portfolio::{Sort, inbox_text, sort_rows};
    let mut rows = vec![row("b", 0, 9.0), row("a", 2, 1.0), row("c", 5, 3.0)];
    sort_rows(&mut rows, Sort::Attention, false);
    assert_eq!(
        rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["c", "a", "b"]
    );
    sort_rows(&mut rows, Sort::Spend, false);
    assert_eq!(rows[0].name, "b");
    sort_rows(&mut rows, Sort::Name, true);
    assert_eq!(rows[0].name, "c");
    assert_eq!(inbox_text(&[row("a", 0, 0.0)]), "Nothing needs you.");
    assert_eq!(
        inbox_text(&[row("a", 2, 0.0)]),
        "2 things need you, all in a. The oldest has waited 10 min."
    );
    assert_eq!(
        inbox_text(&[row("a", 1, 0.0), row("b", 2, 0.0)]),
        "3 things need you: 1 in a, 2 in b. The oldest has waited 10 min."
    );
}

#[test]
fn tracks_partition_runs_into_slots() {
    let mk = |id: &str, start: &str, end: Option<&str>| claudette::model::FactoryRun {
        id: id.into(),
        factory_id: "f".into(),
        task_id: Some("t".into()),
        role: "implement".into(),
        role_kind: claudette::model::RoleKind::Implement,
        parent_run_id: None,
        workspace_id: None,
        chat_session_id: None,
        backend_id: None,
        model: None,
        effort: None,
        permission: None,
        status: claudette::model::RunStatus::Completed,
        choice_reason: None,
        deadline_at: None,
        report: None,
        error: None,
        started_at: Some(start.into()),
        finished_at: end.map(str::to_string),
        created_at: start.into(),
        last_activity_at: None,
    };
    let a = mk("a", "2026-12-19T10:00:00Z", Some("2026-12-19T11:00:00Z"));
    let b = mk("b", "2026-12-19T10:30:00Z", Some("2026-12-19T10:45:00Z"));
    let c = mk("c", "2026-12-19T11:30:00Z", Some("2026-12-19T12:00:00Z"));
    let rows = crate::views::factory::tracks::worker_rows(&[&a, &b, &c], 0, &[]);
    assert_eq!(rows.len(), 2, "a and b overlap; c reuses a free slot");
    assert_eq!(rows[0].2.len() + rows[1].2.len(), 3);
}
#[test]
fn proposal_plan_preserves_forward_edges_and_task_details_through_empty_rows() {
    use claudette::model::factory_proposal::{ProposalPayload, ProposalStatus, ProposedTask};
    let named = |title: &str| ProposedTask {
        title: title.into(),
        ..Default::default()
    };
    let p = FactoryProposal {
        id: "p".into(),
        chat_session_id: "c".into(),
        workspace_id: "w".into(),
        repository_id: "r".into(),
        payload: ProposalPayload {
            name: Some("Offline".into()),
            goal: "Review the draft".into(),
            tasks: vec![
                ProposedTask {
                    spec: "Exact scope".into(),
                    acceptance: vec!["Proof read".into()],
                    hot_files: vec!["notes.md".into()],
                    depends_on: vec![1, 2, 3],
                    ..named("Publish")
                },
                named("Write"),
                named("Clear me"),
                named("Check"),
            ],
            ..Default::default()
        },
        status: ProposalStatus::Open,
        factory_id: None,
        created_at: String::new(),
        resolved_at: None,
    };
    let mut sheet = SetupSheet::from_proposal(&p);
    sheet.recipe = Some(claudette::factory::recipe::default_recipe());
    sheet.tasks[2].title.clear();
    let input = sheet.to_input(false).unwrap();
    assert_eq!(input.tasks.len(), 3);
    let first = &input.tasks[0];
    assert_eq!(first.depends_on_index, [1, 2]);
    assert_eq!(first.spec, "Exact scope");
    assert_eq!(first.acceptance, ["Proof read"]);
    assert_eq!(first.hot_files, ["notes.md"]);
    assert_eq!(first.risk, None);
    sheet.move_task(0, 1);
    sheet.move_task(2, 3);
    let reordered = sheet.to_input(false).unwrap();
    assert_eq!(reordered.tasks[1].title, "Publish");
    assert_eq!(reordered.tasks[1].depends_on_index, [0, 2]);
    sheet.remove_task(0);
    assert_eq!(
        sheet.to_input(false).unwrap().tasks[0].depends_on_index,
        [1]
    );
    sheet.tasks[1].depends_on_index = vec![0];
    assert_eq!(sheet.to_input(false).unwrap_err().0, 1);
    sheet.tasks[1].depends_on_index.clear();
    sheet.budget = "0".into();
    assert_eq!(sheet.to_input(false).unwrap().budget_usd, Some(0.0));
}

#[test]
fn dashboard_portfolio_coalesces_changes_during_refresh_and_ignores_repository_filters() {
    let mut s = AppState::default();
    assert!(matches!(
        s.factory.want_portfolio(None, PORTFOLIO_REFRESH),
        Some(Command::Factory(FactoryCmd::LoadPortfolio {
            repo_id: None
        }))
    ));
    assert!(s.factory.want_portfolio(None, PORTFOLIO_REFRESH).is_none());
    apply_update(
        &mut s,
        FactoryUpdate::Changed {
            factory_id: "one".into(),
        },
    );
    assert!(s.factory.want_portfolio(None, PORTFOLIO_REFRESH).is_none());
    apply_update(
        &mut s,
        FactoryUpdate::Portfolio {
            repo_id: None,
            result: Err("offline".into()),
        },
    );
    assert!(s.factory.want_portfolio(None, PORTFOLIO_REFRESH).is_some());
    apply_update(
        &mut s,
        FactoryUpdate::Portfolio {
            repo_id: None,
            result: Err("offline".into()),
        },
    );
    assert!(s.factory.want_portfolio(None, PORTFOLIO_REFRESH).is_none());
    assert!(s.factory.portfolios.is_empty());
}

#[test]
fn factory_chat_jump_reveals_the_chat_tab_or_a_collapsed_worker() {
    let mut s = AppState::default();
    s.factory.members.insert(
        "lead".into(),
        member("f", MembershipRole::Lead, "lead", None),
    );
    s.factory.members.insert(
        "child".into(),
        member("f", MembershipRole::Worker, "lead", Some("task")),
    );
    s.factory.reveal_chat("child", &mut s.sidebar.expanded);
    assert!(s.sidebar.expanded.contains("f"));
    assert_eq!(s.factory.tab("f"), FactoryTab::Overview);
    s.factory.reveal_chat("lead", &mut s.sidebar.expanded);
    assert_eq!(s.factory.tab("f"), FactoryTab::Chat);
}
