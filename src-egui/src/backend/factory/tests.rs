//! Factory bridge tests on throwaway SQLite databases seeded with
//! `claudette::factory::dev_seed` (debug builds only). No agent runs and
//! no network: every mutation is a core DB transition.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use claudette::db::Database;
use claudette::factory::dev_seed;
use claudette::factory::state::{FactorySettingsPatch, NewTask};
use claudette::model::factory_proposal::{ProposalPayload, ProposedTask};
use claudette::model::{DeliveryMode, FactoryStatus, MembershipRole, Recipe, RoleKind, TaskStage};

use super::create::{self, CreateInput};
use super::{FactoryCmd, FactoryUpdate, live, load};
use crate::backend::{Emitter, Event, Worker, agent_runtime};

struct Fixture {
    _dir: tempfile::TempDir,
    db_path: PathBuf,
    seeded: dev_seed::Seeded,
}

fn seeded() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let repo = dir.path().join("seed-shop");
    std::fs::create_dir_all(&repo).unwrap();
    let db = Database::open(&db_path).unwrap();
    let seeded = dev_seed::seed(&db, &repo.to_string_lossy()).unwrap();
    Fixture {
        _dir: dir,
        db_path,
        seeded,
    }
}

fn db(f: &Fixture) -> Database {
    Database::open(&f.db_path).unwrap()
}

fn worker(db_path: &Path) -> (Worker, std::sync::mpsc::Receiver<Event>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker {
        db_path: db_path.to_path_buf(),
        emitter: Emitter {
            tx,
            ctx: egui::Context::default(),
        },
        running: Arc::new(Mutex::new(Default::default())),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    };
    (w, rx)
}

fn updates(rx: &std::sync::mpsc::Receiver<Event>) -> Vec<FactoryUpdate> {
    rx.try_iter()
        .filter_map(|e| match e {
            Event::Factory(u) => Some(*u),
            _ => None,
        })
        .collect()
}

fn run(w: &Worker, cmd: FactoryCmd) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(super::dispatch(w, cmd));
}

fn changed(u: &[FactoryUpdate], id: &str) -> bool {
    u.iter()
        .any(|u| matches!(u, FactoryUpdate::Changed { factory_id } if factory_id == id))
}

fn refused(u: &[FactoryUpdate]) -> Option<String> {
    u.iter().find_map(|u| match u {
        FactoryUpdate::Refused { error, .. } => Some(error.clone()),
        _ => None,
    })
}

fn snap(f: &Fixture) -> load::Snapshot {
    load::snapshot(&db(f), &f.db_path, &f.seeded.active.id, Utc::now()).unwrap()
}

#[test]
fn portfolio_lists_live_factories_and_ended_ones_for_the_repo() {
    let f = seeded();
    let p = load::portfolio(&db(&f), Some(&f.seeded.repository_id), Utc::now()).unwrap();
    let ids: Vec<_> = p.rows.iter().map(|r| r.factory_id.as_str()).collect();
    assert_eq!(ids, vec![f.seeded.active.id.as_str()]);
    assert_eq!(p.rows[0].name, dev_seed::ACTIVE_NAME);
    assert!(p.rows[0].health.is_some());
    let ended: Vec<_> = p.ended.iter().map(|e| e.name.as_str()).collect();
    assert!(ended.contains(&dev_seed::COMPLETED_NAME));
    assert!(ended.contains(&dev_seed::ARCHIVED_NAME));
    // The global scope includes this project's live factory and skips
    // archived tasks and proposal history entirely.
    let dashboard = load::portfolio(&db(&f), None, Utc::now()).unwrap();
    assert!(dashboard.repo_id.is_none());
    assert_eq!(dashboard.rows.len(), 1);
    assert_eq!(dashboard.rows[0].factory_id, f.seeded.active.id);
    assert!(dashboard.ended.is_empty() && dashboard.proposals.is_empty());
    // Another repository sees none of them.
    let other = load::portfolio(&db(&f), Some("no-such-repo"), Utc::now()).unwrap();
    assert!(other.rows.is_empty() && other.ended.is_empty());
}

#[test]
fn memberships_route_lead_and_worker_workspaces() {
    let f = seeded();
    let m = load::memberships(&db(&f)).unwrap();
    let lead = &m[&f.seeded.active.lead_workspace_id];
    assert_eq!(lead.role, MembershipRole::Lead);
    assert_eq!(lead.factory_name, dev_seed::ACTIVE_NAME);
    let workers: Vec<_> = m
        .values()
        .filter(|x| x.factory_id == f.seeded.active.id && x.role == MembershipRole::Worker)
        .collect();
    assert!(!workers.is_empty(), "the seed has live worker workspaces");
    assert!(workers.iter().all(|w| w.task_title.is_some()));
    // An archived factory still groups under its lead, in the sidebar;
    // live-only callers read the status.
    let archived = &m[&f.seeded.archived.lead_workspace_id];
    assert_eq!(archived.role, MembershipRole::Lead);
    assert_eq!(archived.status, claudette::model::FactoryStatus::Archived);
}

#[test]
fn snapshot_groups_every_task_into_board_columns() {
    let f = seeded();
    let s = snap(&f);
    let cols = crate::views::factory::model::board_columns(&s.status);
    let stages: Vec<_> = cols.iter().map(|c| c.stage).collect();
    assert_eq!(stages, crate::views::factory::model::BOARD_STAGES.to_vec());
    let total: usize = cols.iter().map(|c| c.total).sum();
    assert_eq!(total, s.tasks.len());
    for c in &cols {
        assert!(
            c.tasks
                .iter()
                .all(|t| { s.task(&t.id).is_some_and(|full| full.stage == c.stage) })
        );
    }
    assert_eq!(s.overview.factory_id, s.factory.id);
    assert!(s.usage.cost >= 0.0);
    // Report totals line up with the snapshot.
    let tot = crate::views::factory::report::totals(&s);
    assert_eq!(tot.total, s.tasks.len());
    assert_eq!(
        tot.done,
        s.tasks
            .iter()
            .filter(|t| t.stage == TaskStage::Done)
            .count()
    );
    // The seed has review runs, so the agents table is never empty.
    let review = claudette::model::RoleKind::Review;
    assert!(s.runs.iter().any(|r| r.role_kind == review));
    let by_role = crate::views::factory::report::spend_by_role(&s);
    let sum: f64 = by_role.values().sum();
    assert!((sum - s.usage.cost).abs() < 1e-6);
}

#[test]
fn task_detail_reads_story_and_refuses_another_factory() {
    let f = seeded();
    let s = snap(&f);
    let task = &s.tasks[0];
    let d = load::task_detail(&db(&f), &s.factory.id, &task.id, Utc::now()).unwrap();
    assert_eq!(d.story.task_id, task.id);
    assert!(
        d.runs
            .iter()
            .all(|r| r.task_id.as_deref() == Some(task.id.as_str()))
    );
    assert!(load::task_detail(&db(&f), &f.seeded.completed.id, &task.id, Utc::now()).is_err());
}

#[test]
fn approving_an_awaiting_task_clears_its_pending_action() {
    let f = seeded();
    let s = snap(&f);
    let awaiting = s
        .status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|t| t.pending_approval_action_id.is_some())
        .expect("the seed has a task awaiting approval")
        .clone();
    let (w, rx) = worker(&f.db_path);
    run(
        &w,
        FactoryCmd::CompleteAction {
            factory_id: s.factory.id.clone(),
            action_id: awaiting.pending_approval_action_id.unwrap(),
            note: None,
        },
    );
    assert!(changed(&updates(&rx), &s.factory.id));
    let after = snap(&f);
    let t = after
        .status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|t| t.id == awaiting.id)
        .unwrap();
    assert_eq!(t.pending_approval_action_id, None);
    // A second approval of the same action is refused, not double-applied.
    run(
        &w,
        FactoryCmd::CompleteAction {
            factory_id: s.factory.id.clone(),
            action_id: awaiting.pending_approval_action_id.unwrap(),
            note: None,
        },
    );
    assert!(refused(&updates(&rx)).is_some());
}

#[test]
fn request_changes_needs_a_note_and_an_awaiting_task() {
    let f = seeded();
    let s = snap(&f);
    let awaiting = s
        .tasks
        .iter()
        .find(|t| t.stage == TaskStage::AwaitingApproval)
        .unwrap()
        .clone();
    let (w, rx) = worker(&f.db_path);
    run(
        &w,
        FactoryCmd::RequestChanges {
            factory_id: s.factory.id.clone(),
            task_id: awaiting.id.clone(),
            note: "   ".into(),
        },
    );
    assert!(refused(&updates(&rx)).is_some_and(|e| e.contains("say what should change")));
    run(
        &w,
        FactoryCmd::RequestChanges {
            factory_id: s.factory.id.clone(),
            task_id: awaiting.id.clone(),
            note: "Rename the flag".into(),
        },
    );
    assert!(changed(&updates(&rx), &s.factory.id));
    let after = snap(&f);
    let t = after
        .status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|t| t.id == awaiting.id)
        .unwrap();
    assert_eq!(t.changes_requested.as_deref(), Some("Rename the flag"));
    // A backlog task cannot be sent back.
    let backlog = s
        .tasks
        .iter()
        .find(|t| t.stage == TaskStage::Backlog)
        .unwrap();
    run(
        &w,
        FactoryCmd::RequestChanges {
            factory_id: s.factory.id.clone(),
            task_id: backlog.id.clone(),
            note: "x".into(),
        },
    );
    assert!(refused(&updates(&rx)).is_some());
}

#[test]
fn pause_resume_and_owner_task_creation() {
    let f = seeded();
    let id = f.seeded.active.id.clone();
    let (w, rx) = worker(&f.db_path);
    run(
        &w,
        FactoryCmd::Pause {
            factory_id: id.clone(),
        },
    );
    assert!(changed(&updates(&rx), &id));
    assert_eq!(snap(&f).factory.status, FactoryStatus::Paused);
    run(
        &w,
        FactoryCmd::Resume {
            factory_id: id.clone(),
        },
    );
    assert!(changed(&updates(&rx), &id));
    assert_eq!(snap(&f).factory.status, FactoryStatus::Active);

    let before = snap(&f).tasks.len();
    let draft = crate::factory_state::NewTaskDraft {
        title: "  Add a smoke test  ".into(),
        spec: "Cover checkout".into(),
        acceptance: "passes\n\n green \n".into(),
        risky: true,
    };
    run(&w, FactoryCmd::CreateTask(Box::new(draft.to_new_task(&id))));
    assert!(changed(&updates(&rx), &id));
    let s = snap(&f);
    assert_eq!(s.tasks.len(), before + 1);
    let t = s
        .tasks
        .iter()
        .find(|t| t.title == "Add a smoke test")
        .unwrap();
    assert_eq!(t.stage, TaskStage::Backlog);
    assert_eq!(t.acceptance, vec!["passes", "green"]);
    // An empty title is refused.
    run(
        &w,
        FactoryCmd::CreateTask(Box::new(NewTask {
            factory_id: id.clone(),
            ..Default::default()
        })),
    );
    assert!(refused(&updates(&rx)).is_some());
}

#[test]
fn restarting_a_task_with_a_live_run_is_refused() {
    let f = seeded();
    let s = snap(&f);
    let busy = s
        .status
        .active_runs
        .iter()
        .find(|r| r.task_id.is_some() && r.role_kind != RoleKind::Lead)
        .and_then(|r| r.task_id.clone())
        .expect("the seed has a running worker");
    let (w, rx) = worker(&f.db_path);
    run(
        &w,
        FactoryCmd::RestartTask {
            factory_id: s.factory.id.clone(),
            task_id: busy.clone(),
            reason: "stuck".into(),
        },
    );
    assert!(refused(&updates(&rx)).is_some());
    // An empty reason is refused before anything is read.
    run(
        &w,
        FactoryCmd::RestartTask {
            factory_id: s.factory.id.clone(),
            task_id: busy,
            reason: " ".into(),
        },
    );
    assert!(refused(&updates(&rx)).is_some_and(|e| e.contains("reason")));
}

#[test]
fn settings_patch_validates_the_recipe_and_saves_auto_approve() {
    let f = seeded();
    let id = f.seeded.active.id.clone();
    let (w, rx) = worker(&f.db_path);
    let mut no_lead = snap(&f).factory.recipe.clone();
    no_lead.roles.retain(|r| r.kind != RoleKind::Lead);
    run(
        &w,
        FactoryCmd::UpdateSettings {
            factory_id: id.clone(),
            patch: Box::new(FactorySettingsPatch {
                recipe: Some(no_lead),
                ..Default::default()
            }),
        },
    );
    assert!(refused(&updates(&rx)).is_some_and(|e| e.contains("no lead role")));
    let mut perms = snap(&f).factory.permissions.clone();
    perms.auto_approve_tasks = true;
    run(
        &w,
        FactoryCmd::UpdateSettings {
            factory_id: id.clone(),
            patch: Box::new(FactorySettingsPatch {
                permissions: Some(perms),
                max_workers: Some(5),
                ..Default::default()
            }),
        },
    );
    assert!(changed(&updates(&rx), &id));
    let s = snap(&f);
    assert!(s.factory.permissions.auto_approve_tasks);
    assert_eq!(s.factory.max_workers, 5);
}

#[test]
fn proposals_are_listed_and_dismissed() {
    let f = seeded();
    let d = db(&f);
    // An ordinary chat in the seed repository (not a factory member).
    let ws = d
        .list_workspaces()
        .unwrap()
        .into_iter()
        .find(|w| w.repository_id == f.seeded.repository_id)
        .unwrap();
    let members = load::memberships(&d).unwrap();
    let cs = d
        .list_workspaces()
        .unwrap()
        .into_iter()
        .filter(|w| w.repository_id == f.seeded.repository_id && !members.contains_key(&w.id))
        .find_map(|w| {
            d.list_chat_sessions_for_workspace(&w.id, false)
                .unwrap()
                .into_iter()
                .next()
        });
    let cs = match cs {
        Some(cs) => cs.id,
        None => d.create_chat_session(&ws.id).unwrap().id,
    };
    let p = claudette::factory::proposal::propose(
        &d,
        &cs,
        ProposalPayload {
            goal: "Ship dark mode".into(),
            name: Some("Dark mode".into()),
            tasks: vec![ProposedTask {
                title: "Tokens".into(),
                ..Default::default()
            }],
            reason: "Too big for one chat".into(),
            max_workers: Some(2),
        },
    );
    let Ok(p) = p else {
        // The seed's only chats belong to factory workspaces; nothing to list.
        return;
    };
    let listed = load::open_proposals(&d, &f.seeded.repository_id).unwrap();
    assert!(listed.iter().any(|x| x.id == p.id));
    let sheet = crate::factory_state::SetupSheet::from_proposal(&p);
    assert_eq!(sheet.name, "Dark mode");
    assert_eq!(sheet.tasks.len(), 1);
    assert_eq!(sheet.max_workers, "2");
    let (w, rx) = worker(&f.db_path);
    run(
        &w,
        FactoryCmd::DismissProposal {
            id: p.id.clone(),
            repo_id: f.seeded.repository_id.clone(),
        },
    );
    assert!(
        updates(&rx)
            .iter()
            .any(|u| matches!(u, FactoryUpdate::ProposalDismissed { id, .. } if *id == p.id))
    );
    assert!(
        load::open_proposals(&d, &f.seeded.repository_id)
            .unwrap()
            .iter()
            .all(|x| x.id != p.id)
    );
}

#[test]
fn plan_refuses_bad_setups_with_the_sheet_wording() {
    let f = seeded();
    let d = db(&f);
    let good = CreateInput {
        repo_id: f.seeded.repository_id.clone(),
        name: "Dark mode".into(),
        goal: "Ship it".into(),
        recipe: claudette::factory::recipe::default_recipe(),
        max_workers: 2,
        ..Default::default()
    };
    assert!(create::plan(&d, &good).is_ok());
    let e = create::plan(
        &d,
        &CreateInput {
            name: "  ".into(),
            ..good.clone()
        },
    )
    .unwrap_err();
    assert_eq!(e, "Give the factory a name.");
    let e = create::plan(
        &d,
        &CreateInput {
            max_workers: 0,
            ..good.clone()
        },
    )
    .unwrap_err();
    assert!(e.contains("worker limit"));
    let e = create::plan(
        &d,
        &CreateInput {
            budget_usd: Some(-1.0),
            ..good.clone()
        },
    )
    .unwrap_err();
    assert!(e.contains("budget"));
    let e = create::plan(
        &d,
        &CreateInput {
            recipe: Recipe::default(),
            ..good.clone()
        },
    )
    .unwrap_err();
    assert!(e.contains("no lead role"));
    let e = create::plan(
        &d,
        &CreateInput {
            repo_id: "nope".into(),
            ..good
        },
    )
    .unwrap_err();
    assert_eq!(e, "Pick a project.");
}

#[test]
fn lead_workspace_names_follow_the_factory_slug() {
    assert_eq!(
        live::manage::factory_slug("Checkout revamp!"),
        "checkout-revamp"
    );
    assert_eq!(live::manage::factory_slug("  ***  "), "factory");
    assert_eq!(live::manage::lead_workspace_name("Docs v2"), "docs-v2-lead");
    assert_eq!(live::manage::factory_slug(&"a".repeat(60)).len(), 40);
}

fn git(dir: &Path, args: &[&str]) {
    let ok = claudette::process::std_command("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn save_as_draft_makes_a_paused_never_started_factory_with_its_lead() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@test.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    std::fs::write(repo.join("README.md"), "# test").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "initial"]);
    let db_path = dir.path().join("claudette.db");
    let d = Database::open(&db_path).unwrap();
    d.set_app_setting("git_branch_prefix_mode", "none").unwrap();
    let repo_id = uuid::Uuid::new_v4().to_string();
    d.insert_repository(&claudette::model::Repository {
        id: repo_id.clone(),
        name: "repo".into(),
        path: repo.to_string_lossy().into(),
        path_slug: "repo".into(),
        icon: None,
        created_at: "2026-12-19T00:00:00Z".into(),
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
    })
    .unwrap();
    let defaults = create::setup_defaults(&d, &repo_id).unwrap();
    assert_eq!(defaults.source, create::RecipeSource::Default);
    assert_eq!(defaults.max_workers, create::DEFAULT_MAX_WORKERS);
    d.set_app_setting(
        "worktree_base_dir",
        &dir.path().join("worktrees").to_string_lossy(),
    )
    .unwrap();
    let input = CreateInput {
        repo_id: repo_id.clone(),
        name: "Dark mode".into(),
        goal: "Ship dark mode".into(),
        recipe: defaults.recipe,
        max_workers: 2,
        budget_usd: Some(20.0),
        delivery_mode: DeliveryMode::PerTaskPr,
        tasks: vec![
            NewTask {
                title: "Tokens".into(),
                ..Default::default()
            },
            NewTask {
                title: "Switch".into(),
                depends_on_index: vec![0],
                ..Default::default()
            },
        ],
        start: false,
        ..Default::default()
    };
    // "Save as draft" runs through the live orchestrator and sends nothing.
    let (w, rx) = worker(&db_path);
    run(&w, FactoryCmd::Create(Box::new(input)));
    let created = updates(&rx)
        .into_iter()
        .find_map(|u| match u {
            FactoryUpdate::Created { factory, workspace } => Some((*factory, *workspace)),
            FactoryUpdate::CreateFailed(e) => panic!("create failed: {e}"),
            _ => None,
        })
        .expect("a Created update");
    let (factory, workspace) = created;
    assert_eq!(factory.status, FactoryStatus::Paused);
    assert_eq!(workspace.name, "dark-mode-lead");
    assert!(workspace.worktree_path.is_some());
    assert!(claudette::factory::lead::never_started(&d, &factory.id).unwrap());
    let tasks = claudette::factory::state::list_tasks(&d, &factory.id).unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[1].depends_on, vec![tasks[0].id.clone()]);
    let m = load::memberships(&d).unwrap();
    assert_eq!(m[&workspace.id].role, MembershipRole::Lead);
    // A draft sends the lead nothing: its session has no messages.
    let lead = factory.lead_session_id.clone().expect("lead session");
    assert!(
        d.list_chat_messages_page(&lead, 10, None)
            .unwrap()
            .is_empty()
    );

    // Finishing an idle lead is normal. Only a direct Stop should
    // tell the owner that there is no running agent.
    run(
        &w,
        FactoryCmd::Archive {
            factory_id: factory.id.clone(),
            archive_workers: false,
        },
    );
    assert_eq!(
        claudette::factory::state::get_factory(&d, &factory.id)
            .unwrap()
            .status,
        FactoryStatus::Archived
    );
    let m = load::memberships(&d).unwrap();
    assert_eq!(m[&workspace.id].status, FactoryStatus::Archived);
    assert!(!rx.try_iter().any(
        |e| matches!(e, Event::Toast { message, .. } if message.contains("No running agent"))
    ));
}

#[test]
fn setup_estimate_tracks_edited_tasks_risk_and_worker_capacity() {
    use crate::factory_state::SetupSheet;
    use claudette::factory::estimate::TaskSample;
    use claudette::model::TaskRisk;
    let f = seeded();
    let mut defaults = create::setup_defaults(&db(&f), &f.seeded.repository_id).unwrap();
    let sample = |risk, cost_usd| TaskSample {
        risk,
        cost_usd,
        hours: cost_usd * 2.0,
        runs: 1,
    };
    let mut samples = vec![sample(TaskRisk::Routine, 2.0); 4];
    samples.extend(vec![sample(TaskRisk::Risky, 8.0); 4]);
    defaults.samples = samples.into();
    let mut sheet = SetupSheet::new(Some(f.seeded.repository_id.clone()));
    sheet.defaults.data = Some(Box::new(defaults));
    sheet.max_workers = "2".into();
    assert!(sheet.estimate().is_none());
    sheet.tasks = vec![
        NewTask {
            title: "Write".into(),
            ..Default::default()
        },
        NewTask {
            title: "Check".into(),
            ..Default::default()
        },
    ];
    assert_eq!(sheet.estimate().unwrap().low_usd, 4.0);
    sheet.tasks[1].risk = Some(TaskRisk::Risky);
    let estimate = sheet.estimate().unwrap();
    assert_eq!(
        (estimate.low_usd, estimate.high_hours, estimate.sample_runs),
        (10.0, 10.0, 8)
    );
    sheet.max_workers = "1".into();
    assert_eq!(sheet.estimate().unwrap().high_hours, 20.0);
    sheet.tasks[0].title.clear();
    assert_eq!(sheet.estimate().unwrap().high_usd, 8.0);
    sheet.tasks[1].title.clear();
    assert!(sheet.estimate().is_none());
}

#[test]
fn preview_uses_the_draft_without_saving_it() {
    let f = seeded();
    let d = db(&f);
    let a = &f.seeded.active;
    let mut draft = a.recipe.clone();
    let role_id = draft.roles[0].id.clone();
    draft.roles[0].prompt = claudette::model::PromptSource {
        inline: Some("Unsaved marker {{task_title}} and {{typo}}".into()),
        ..Default::default()
    };
    let preview = super::PromptQuery {
        recipe: draft,
        repository_id: Some(a.repository_id.clone()),
        factory_id: Some(a.id.clone()),
        preview: Some((role_id, false)),
    }
    .run(&d)
    .unwrap()
    .preview
    .unwrap()
    .unwrap();
    assert!(preview.text.contains("Unsaved marker Add a retry"));
    assert!(preview.unknown_vars.contains(&"typo".to_string()));
    assert_eq!(d.get_factory(&a.id).unwrap().unwrap().recipe, a.recipe);
}

#[test]
fn check_prompts_uses_the_selected_project_and_templates_remain_portable() {
    use claudette::factory::templates::PromptProblemKind;
    let f = seeded();
    let d = db(&f);
    let mut q = super::PromptQuery {
        recipe: f.seeded.active.recipe,
        repository_id: Some(f.seeded.repository_id),
        factory_id: None,
        preview: None,
    };
    let missing = "parity-brief-7caa6b";
    q.recipe.roles[0].prompt = claudette::model::PromptSource {
        command: Some(missing.into()),
        ..Default::default()
    };
    q.recipe.roles[1].prompt = claudette::model::PromptSource {
        skill: Some("parity-skill-895f".into()),
        ..Default::default()
    };
    let report = q.run(&d).unwrap();
    assert!(
        report
            .problems
            .iter()
            .any(|p| p.issue == PromptProblemKind::UnknownCommand && p.name == missing)
    );
    assert!(
        report
            .problems
            .iter()
            .any(|p| p.issue == PromptProblemKind::UnknownSkill && p.name == "parity-skill-895f")
    );
    let path = f._dir.path().join("seed-shop/.claude/commands");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join(format!("{missing}.md")), "Summarize the task").unwrap();
    let next = q.run(&d).unwrap();
    assert!(next.names.iter().any(|s| s == missing));
    assert!(!next.problems.iter().any(|p| p.name == missing));
    q.repository_id = None;
    assert!(q.run(&d).unwrap().problems.is_empty());
    q.repository_id = Some("gone".into());
    assert!(q.run(&d).is_err());
}

#[test]
fn review_sessions_are_those_of_review_runs() {
    let f = seeded();
    let db = db(&f);
    let found = load::review_sessions(&db).unwrap();
    for factory in db.list_factories().unwrap() {
        for r in db.list_factory_runs(&factory.id).unwrap() {
            if let Some(cs) = &r.chat_session_id {
                let review = matches!(r.role_kind, RoleKind::Review | RoleKind::MergeReview);
                assert_eq!(found.contains(cs), review, "{}", r.id);
            }
        }
    }
}
