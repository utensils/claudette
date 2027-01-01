//! Function-level tests for the management commands: a real git
//! repository, a file database and a [`FactoryHost`] that creates real
//! worktrees, with no Tauri runtime.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

use claudette::db::Database;
use claudette::factory::recipe::{RecipeTemplate, default_recipe, save_recipe_templates};
use claudette::factory::runs::{RunOutcome, list_runs, settle_run};
use claudette::factory::{FactoryError, journal, orchestration};
use claudette::git;
use claudette::model::{
    FactoryEventKind, FactoryStatus, MembershipRole, Recipe, RecipeRole, Repository,
    RepositoryInputField, RoleKind, RunStatus, TaskStage, WorkspaceStatus,
};
use claudette::ops::NoopHooks;
use claudette::ops::workspace::{self as ops_workspace, ArchiveParams, CreateParams};

use super::*;

mod starters;

/// The person at this machine.
fn by_owner() -> ResumedBy {
    ResumedBy::Starter(claudette::factory::starter::Starter::Local)
}

// ----- fixture -----

struct Fixture {
    _repo_dir: tempfile::TempDir,
    _db_dir: tempfile::TempDir,
    worktrees: tempfile::TempDir,
    db_path: PathBuf,
    repo: Repository,
}

impl Fixture {
    fn db(&self) -> Database {
        Database::open(&self.db_path).unwrap()
    }

    fn host(&self) -> TestHost {
        TestHost {
            db_path: self.db_path.clone(),
            worktree_base: self.worktrees.path().to_path_buf(),
            ..TestHost::default()
        }
    }

    /// A hold for creating a workspace outside a factory's own path.
    fn hold(&self) -> WorkspaceHold {
        WorkspaceHold::begin(&self.db_path, &self.repo.id).unwrap()
    }

    fn input(&self, name: &str) -> CreateFactoryInput {
        CreateFactoryInput {
            repository_id: self.repo.id.clone(),
            name: name.into(),
            goal: "Ship the importer".into(),
            ..Default::default()
        }
    }

    async fn branches(&self) -> Vec<String> {
        git::list_branches(&self.repo.path).await.unwrap()
    }
}

async fn git_in(dir: &std::path::Path, args: &[&str]) {
    let status = claudette::process::command("git")
        .args(args)
        .current_dir(dir)
        .status()
        .await
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

async fn fixture() -> Fixture {
    let repo_dir = tempfile::tempdir().unwrap();
    let path = repo_dir.path();
    git_in(path, &["init", "-b", "main"]).await;
    git_in(path, &["config", "user.email", "t@t"]).await;
    git_in(path, &["config", "user.name", "T"]).await;
    git_in(path, &["config", "commit.gpgsign", "false"]).await;
    std::fs::write(path.join("README.md"), "# t").unwrap();
    git_in(path, &["add", "-A"]).await;
    git_in(path, &["commit", "-m", "init"]).await;
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("claudette.db");
    let repo = Repository {
        id: "r1".into(),
        name: "r1".into(),
        path: path.to_string_lossy().to_string(),
        path_slug: "r1".into(),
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
    };
    Database::open(&db_path)
        .unwrap()
        .insert_repository(&repo)
        .unwrap();
    Fixture {
        _repo_dir: repo_dir,
        _db_dir: db_dir,
        worktrees: tempfile::tempdir().unwrap(),
        db_path,
        repo,
    }
}

// ----- host -----

#[derive(Default)]
struct TestHost {
    db_path: PathBuf,
    worktree_base: PathBuf,
    fail_at: Option<CreateStep>,
    setup_failed: bool,
    send_error: Option<String>,
    /// Workspaces whose archive fails.
    archive_fail: Mutex<HashSet<String>>,
    slots: Mutex<HashSet<String>>,
    updates: Mutex<Vec<String>>,
    woken: Mutex<Vec<String>>,
    stopped: Mutex<Vec<String>>,
    created: Mutex<Vec<String>>,
    discarded: Mutex<Vec<String>>,
    sent: Mutex<Vec<(String, String, RecipeAgent, String)>>,
    archived: Mutex<Vec<String>>,
    /// Kept only when a test asks for it, like the app's.
    membership: Option<claudette::factory::membership::Membership>,
    /// At each checkpoint: whether a paired Collaborator's prompt into the
    /// new lead workspace's chat was refused.
    remote_prompt_refused: Mutex<Vec<(CreateStep, bool)>>,
    /// Remove this account while the next prompt is on its way.
    removed_by_send: Mutex<Option<(&'static str, &'static str)>>,
}

impl TestHost {
    fn created(&self) -> Vec<String> {
        self.created.lock().unwrap().clone()
    }
}

impl FactoryHost for TestHost {
    fn db_path(&self) -> &Path {
        &self.db_path
    }

    async fn create_lead_workspace(
        &self,
        hold: &WorkspaceHold,
        name: &str,
        branch_name_override: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace> {
        let mut db = Database::open(&self.db_path).unwrap();
        let out = ops_workspace::create_preserving_supplied_name(
            &mut db,
            &NoopHooks,
            &self.worktree_base,
            CreateParams {
                repo_id: hold.repository_id(),
                name,
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override,
                code_trust: claudette::model::CodeTrust::Trusted,
            },
        )
        .await
        .map_err(|e| CommandError::new(codes::WORKSPACE_CREATE_FAILED, e.to_string()))?;
        self.created.lock().unwrap().push(out.workspace.id.clone());
        Ok(CreatedLeadWorkspace {
            workspace_id: out.workspace.id,
            session_id: out.default_session_id,
            worktree_path: out.worktree_path,
            branch: out.workspace.branch_name,
            setup_failed: self.setup_failed,
        })
    }

    async fn branch_prefix(&self) -> String {
        "test/".to_string()
    }

    async fn discard_workspace(&self, workspace_id: &str) {
        let db = Database::open(&self.db_path).unwrap();
        // The app's `delete_workspace` refuses a running factory's lead
        // (D27); the rollback must have discarded the factory first.
        ops_workspace::check_removable(&db, workspace_id).unwrap();
        let ws = db
            .list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == workspace_id)
            .unwrap();
        let repo = db.get_repository(&ws.repository_id).unwrap().unwrap();
        if let Some(path) = &ws.worktree_path {
            git::remove_worktree(&repo.path, path, true).await.unwrap();
        }
        git::branch_delete(&repo.path, &ws.branch_name)
            .await
            .unwrap();
        // The same delete the app's `delete_workspace` command uses.
        db.delete_workspace_with_summary(workspace_id).unwrap();
        self.discarded
            .lock()
            .unwrap()
            .push(workspace_id.to_string());
    }

    async fn send_prompt(
        &self,
        session_id: &str,
        prompt: String,
        agent: &RecipeAgent,
        permission: &str,
    ) -> Result<(), String> {
        if let Some((origin, account)) = self.removed_by_send.lock().unwrap().take() {
            let db = Database::open(&self.db_path).unwrap();
            db.relay_grant_delete(origin, account).unwrap();
        }
        self.sent.lock().unwrap().push((
            session_id.to_string(),
            prompt,
            agent.clone(),
            permission.to_string(),
        ));
        match &self.send_error {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    async fn archive_workspace(&self, workspace_id: &str) -> Result<(), String> {
        self.archived.lock().unwrap().push(workspace_id.to_string());
        if self.archive_fail.lock().unwrap().contains(workspace_id) {
            return Err("worktree busy".into());
        }
        let mut db = Database::open(&self.db_path).unwrap();
        ops_workspace::archive(
            &mut db,
            &NoopHooks,
            ArchiveParams {
                workspace_id,
                delete_branch: false,
            },
        )
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    async fn stop_session(&self, session_id: &str) -> Result<(), String> {
        self.stopped.lock().unwrap().push(session_id.to_string());
        Ok(())
    }

    fn try_begin_create(&self, repository_id: &str) -> bool {
        self.slots.lock().unwrap().insert(repository_id.to_string())
    }

    fn end_create(&self, repository_id: &str) {
        self.slots.lock().unwrap().remove(repository_id);
    }

    fn factory_updated(&self, factory_id: &str) {
        self.updates.lock().unwrap().push(factory_id.to_string());
    }

    fn wake_lead(&self, factory_id: &str) {
        self.woken.lock().unwrap().push(factory_id.to_string());
    }

    fn checkpoint(&self, step: CreateStep) -> Result<(), String> {
        if let Some(workspace_id) = self.created().last() {
            let chat = Database::open(&self.db_path)
                .unwrap()
                .list_chat_sessions_for_workspace(workspace_id, false)
                .unwrap()
                .remove(0);
            let refused = claudette::remote_access::closed_chats::check_factory_prompt(
                &claudette::remote_access::CallerContext::paired_session(
                    "s",
                    "phone",
                    claudette::remote_access::Role::Collaborator,
                ),
                &self.db_path,
                "send_chat_message",
                &serde_json::json!({ "chat_session_id": chat.id }),
            )
            .is_err();
            self.remote_prompt_refused
                .lock()
                .unwrap()
                .push((step, refused));
        }
        if self.fail_at == Some(step) {
            Err(format!("injected failure at {step:?}"))
        } else {
            Ok(())
        }
    }

    fn membership(&self) -> Option<&claudette::factory::membership::Membership> {
        self.membership.as_ref()
    }
}

fn task(title: &str) -> NewTask {
    NewTask {
        title: title.into(),
        ..Default::default()
    }
}

/// A lead role whose agent and prompt are recognisable in what is sent.
fn lead_recipe() -> Recipe {
    let mut recipe = default_recipe();
    let lead = recipe
        .roles
        .iter_mut()
        .find(|r| r.kind == RoleKind::Lead)
        .unwrap();
    lead.agents = vec![RecipeAgent {
        backend_id: Some("anthropic".into()),
        model: Some("lead-model".into()),
        effort: Some("high".into()),
        ..Default::default()
    }];
    recipe
}

/// A factory created through [`create_factory_with`], with its host.
async fn created(fx: &Fixture, name: &str, tasks: &[&str]) -> (TestHost, Factory) {
    let host = fx.host();
    let factory = create_factory_with(
        &host,
        CreateFactoryInput {
            tasks: tasks.iter().map(|t| task(t)).collect(),
            ..fx.input(name)
        },
    )
    .await
    .unwrap();
    (host, factory)
}

fn lead_run(db: &Database, factory: &Factory) -> claudette::model::FactoryRun {
    list_runs(db, &factory.id)
        .unwrap()
        .into_iter()
        .find(|r| r.role_kind == RoleKind::Lead)
        .unwrap()
}

fn stop_lead(db: &Database, factory: &Factory) {
    settle_run(
        db,
        &lead_run(db, factory).id,
        RunOutcome::Stopped { reason: None },
    )
    .unwrap();
}

// ----- errors -----

#[test]
fn errors_carry_a_stable_code_and_message() {
    let e: CommandError = FactoryError::Invalid("x".into()).into();
    assert_eq!(
        serde_json::to_value(&e).unwrap(),
        serde_json::json!({"code": "invalid", "message": FactoryError::Invalid("x".into()).to_string()})
    );
    assert_eq!(e.code, "invalid");
    for code in codes::ALL {
        assert!(
            !FactoryError::CODES.contains(code),
            "{code} shadows a core code"
        );
    }
}

#[test]
fn lead_workspace_names_are_valid_slugs() {
    assert_eq!(lead_workspace_name("My Factory!"), "my-factory-lead");
    assert_eq!(lead_workspace_name("  --Ünïcode  "), "n-code-lead");
    assert_eq!(lead_workspace_name("日本"), "factory-lead");
    let long = lead_workspace_name(&"a".repeat(80));
    assert_eq!(long.len(), 45);
}

// ----- create_factory -----

#[tokio::test]
async fn create_builds_workspace_factory_tasks_and_a_running_lead_run_then_sends_the_brief() {
    let fx = fixture().await;
    let host = fx.host();
    let factory = create_factory_with(
        &host,
        CreateFactoryInput {
            recipe: Some(lead_recipe()),
            budget_usd: Some(5.0),
            tasks: vec![task("first"), task("second")],
            ..fx.input("Importer Factory")
        },
    )
    .await
    .unwrap();
    let db = fx.db();

    // The lead workspace keeps its supplied name; branch auto-rename is off.
    let ws = db
        .list_workspaces()
        .unwrap()
        .into_iter()
        .find(|w| w.id == factory.lead_workspace_id)
        .unwrap();
    assert_eq!(ws.name, "importer-factory-lead");
    assert!(
        db.is_branch_auto_rename_claimed(&ws.id).unwrap(),
        "auto-rename must already be claimed"
    );
    let session = db
        .default_session_id_for_workspace(&ws.id)
        .unwrap()
        .unwrap();
    assert_eq!(factory.lead_session_id.as_deref(), Some(session.as_str()));
    assert_eq!(factory.status, FactoryStatus::Active);
    assert_eq!(factory.max_workers, DEFAULT_MAX_WORKERS);
    assert_eq!(factory.budget_usd, Some(5.0));

    let tasks = state::list_tasks(&db, &factory.id).unwrap();
    assert_eq!(
        tasks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(tasks.iter().all(|t| t.stage == TaskStage::Backlog));

    let run = lead_run(&db, &factory);
    assert_eq!(run.status, RunStatus::Running);
    assert_eq!(run.chat_session_id.as_deref(), Some(session.as_str()));
    assert_eq!(run.workspace_id.as_deref(), Some(ws.id.as_str()));
    assert_eq!(run.permission.as_deref(), Some(LEAD_PERMISSION));
    assert_eq!(run.model.as_deref(), Some("lead-model"));

    let sent = host.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    let (to, prompt, agent, permission) = &sent[0];
    assert_eq!(to, &session);
    assert!(prompt.starts_with("# Lead brief"), "{prompt}");
    assert!(prompt.contains("Ship the importer"));
    assert!(prompt.contains(&ws.branch_name));
    assert_eq!(agent.effort.as_deref(), Some("high"));
    assert_eq!(permission, "full");

    // No owner action on success.
    assert!(
        journal::list_open_owner_actions(&db, &factory.id)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_failure_after_the_workspace_exists_leaves_no_factory_and_no_workspace() {
    let fx = fixture().await;
    let branches_before = fx.branches().await;
    for step in [CreateStep::WorkspaceCreated, CreateStep::FactoryWritten] {
        let host = TestHost {
            fail_at: Some(step),
            ..fx.host()
        };
        let err = create_factory_with(
            &host,
            CreateFactoryInput {
                tasks: vec![task("t")],
                ..fx.input("Doomed")
            },
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("injected"), "{step:?}: {err}");

        let db = fx.db();
        assert_eq!(host.created().len(), 1, "{step:?}");
        assert_eq!(*host.discarded.lock().unwrap(), host.created(), "{step:?}");
        assert!(db.list_factories().unwrap().is_empty(), "{step:?}");
        assert!(db.list_workspaces().unwrap().is_empty(), "{step:?}");
        // Every factory_* row cascades from its factory (foreign keys on),
        // so no factory row means no task, run, lease or event row either.
        assert_eq!(fx.branches().await, branches_before, "{step:?}");
        assert!(host.sent.lock().unwrap().is_empty(), "{step:?}");
    }
}

#[tokio::test]
async fn an_invalid_request_is_refused_before_any_workspace_exists() {
    let fx = fixture().await;
    let mut unknown_skill = default_recipe();
    unknown_skill
        .roles
        .iter_mut()
        .find(|r| r.kind == RoleKind::Lead)
        .unwrap()
        .prompt = claudette::model::PromptSource {
        skill: Some("no-such-skill".into()),
        ..Default::default()
    };
    let cases: Vec<(CreateFactoryInput, &str)> = vec![
        (
            CreateFactoryInput {
                recipe: Some(Recipe::default()),
                ..fx.input("F")
            },
            codes::RECIPE_INVALID,
        ),
        (
            CreateFactoryInput {
                recipe: Some(unknown_skill),
                ..fx.input("F")
            },
            codes::PROMPT_INVALID,
        ),
        (fx.input("  "), "invalid"),
        (
            CreateFactoryInput {
                max_workers: Some(0),
                ..fx.input("F")
            },
            "invalid",
        ),
        (
            CreateFactoryInput {
                budget_usd: Some(-2.0),
                ..fx.input("F")
            },
            "invalid",
        ),
        (
            CreateFactoryInput {
                tasks: vec![NewTask {
                    depends_on: vec!["x".into()],
                    ..task("t")
                }],
                ..fx.input("F")
            },
            "invalid",
        ),
        (
            CreateFactoryInput {
                tasks: vec![task(" ")],
                ..fx.input("F")
            },
            "invalid",
        ),
        (
            CreateFactoryInput {
                repository_id: "nope".into(),
                ..fx.input("F")
            },
            "not_found",
        ),
    ];
    for (input, code) in cases {
        let host = fx.host();
        let err = create_factory_with(&host, input.clone()).await.unwrap_err();
        assert_eq!(err.code, code, "{input:?}: {err}");
        assert!(host.created().is_empty(), "{input:?}");
    }

    // A repository with required inputs is refused for now.
    let db = fx.db();
    let mut repo = fx.repo.clone();
    repo.id = "r-inputs".into();
    repo.path = format!("{}-inputs", repo.path);
    db.insert_repository(&repo).unwrap();
    db.update_repository_required_inputs(
        &repo.id,
        Some(&[RepositoryInputField::String {
            key: "TICKET".into(),
            label: "Ticket".into(),
            description: None,
            default: None,
            placeholder: None,
            required: true,
        }]),
    )
    .unwrap();
    let host = fx.host();
    let err = create_factory_with(
        &host,
        CreateFactoryInput {
            repository_id: repo.id.clone(),
            ..fx.input("F")
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, codes::REQUIRED_INPUTS);
    assert!(host.created().is_empty());
    assert!(db.list_workspaces().unwrap().is_empty());
    assert!(db.list_factories().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_brief_keeps_the_factory_fails_the_lead_run_and_opens_an_owner_action() {
    let fx = fixture().await;
    let host = TestHost {
        send_error: Some("backend offline".into()),
        ..fx.host()
    };
    let factory = create_factory_with(&host, fx.input("F")).await.unwrap();
    let db = fx.db();
    assert_eq!(db.list_factories().unwrap().len(), 1);
    assert_eq!(
        *host.updates.lock().unwrap(),
        std::slice::from_ref(&factory.id)
    );
    let run = lead_run(&db, &factory);
    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.error.unwrap().contains("backend offline"));
    let actions = journal::list_open_owner_actions(&db, &factory.id).unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].body,
        "Lead brief could not be sent: backend offline"
    );
    // With no unsettled run the owner can end the factory.
    complete_factory_with(&host, &factory.id).await.unwrap();
}

// ----- recipe for a new factory -----

#[tokio::test]
async fn the_recipe_for_a_new_factory_names_its_source() {
    let fx = fixture().await;
    let db = fx.db();
    let got = recipe_for_new_factory_in(&db, &fx.repo.id).unwrap();
    assert_eq!((got.source, got.max_workers), (RecipeSource::Default, None));
    assert_eq!(got.recipe, default_recipe());
    assert!(got.issues.is_empty());

    let mut template = default_recipe();
    template.guidance = "from template".into();
    save_recipe_templates(
        &db,
        &[RecipeTemplate {
            name: "t".into(),
            recipe: template.clone(),
        }],
    )
    .unwrap();
    let got = recipe_for_new_factory_in(&db, &fx.repo.id).unwrap();
    assert_eq!((got.source, got.recipe), (RecipeSource::Template, template));

    let mut from_repo = default_recipe();
    from_repo.guidance = "from repo".into();
    std::fs::write(
        std::path::Path::new(&fx.repo.path).join(".claudette.json"),
        serde_json::json!({"factory": {"recipe": from_repo, "max_workers": 6}}).to_string(),
    )
    .unwrap();
    let got = recipe_for_new_factory_in(&db, &fx.repo.id).unwrap();
    assert_eq!(
        (got.source, got.recipe, got.max_workers),
        (RecipeSource::Repo, from_repo, Some(6))
    );
    assert_eq!(
        serde_json::to_value(RecipeSource::Repo).unwrap(),
        serde_json::json!("repo")
    );

    // The repo's worker limit is the default for a new factory.
    let (_host, factory) = created(&fx, "F", &[]).await;
    assert_eq!(factory.max_workers, 6);

    assert_eq!(
        recipe_for_new_factory_in(&db, "nope").unwrap_err().code,
        "not_found"
    );
}

#[test]
fn validate_recipe_lists_the_issues() {
    assert!(validate_factory_recipe_inner(&default_recipe()).is_empty());
    let issues = validate_factory_recipe_inner(&Recipe {
        roles: vec![RecipeRole {
            id: "impl".into(),
            ..Default::default()
        }],
        guidance: String::new(),
        workflow_lua: None,
    });
    assert!(issues.contains(&RecipeIssue::NoLeadRole));
}

// ----- settings and lifecycle -----

#[tokio::test]
async fn settings_apply_the_patch_and_refuse_an_invalid_recipe_with_its_issues() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &[]).await;
    let db = fx.db();
    let updated = update_factory_settings_with(
        &host,
        &factory.id,
        serde_json::from_value(serde_json::json!({"max_workers": 4, "budget_usd": null})).unwrap(),
    )
    .unwrap();
    assert_eq!((updated.max_workers, updated.budget_usd), (4, None));

    let err = update_factory_settings_with(
        &host,
        &factory.id,
        FactorySettingsPatch {
            recipe: Some(Recipe::default()),
            max_workers: Some(9),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code, codes::RECIPE_INVALID);
    assert!(err.message.contains("lead"), "{}", err.message);
    assert_eq!(state::get_factory(&db, &factory.id).unwrap().max_workers, 4);
}

#[tokio::test]
async fn lifecycle_commands_change_status_and_refuse_what_core_refuses() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a"]).await;
    let db = fx.db();
    let id = &factory.id;
    assert_eq!(
        resume_factory_with(&host, id, &by_owner())
            .unwrap_err()
            .code,
        "illegal_factory_status"
    );
    assert_eq!(
        pause_factory_with(&host, id).unwrap().status,
        FactoryStatus::Paused
    );
    assert!(
        host.woken.lock().unwrap().is_empty(),
        "a refused resume wakes nobody"
    );
    assert_eq!(
        resume_factory_with(&host, id, &by_owner()).unwrap().status,
        FactoryStatus::Active
    );
    // Wakes held while paused go out on resume (T6b).
    assert_eq!(*host.woken.lock().unwrap(), vec![id.clone()]);
    // A worker run refuses completion and leaves the lead running (D22).
    let worker = start_worker(&db, &factory);
    assert_eq!(
        complete_factory_with(&host, id).await.unwrap_err().code,
        "factory_has_active_runs"
    );
    assert_eq!(lead_run(&db, &factory).status, RunStatus::Running);
    settle_run(&db, &worker, RunOutcome::Stopped { reason: None }).unwrap();
    // With only the lead left, completing settles it as completed.
    assert_eq!(
        complete_factory_with(&host, id).await.unwrap().status,
        FactoryStatus::Completed
    );
    assert_eq!(lead_run(&db, &factory).status, RunStatus::Completed);
    // D28: the lead's agent is stopped.
    assert_eq!(
        *host.stopped.lock().unwrap(),
        [factory.lead_session_id.clone().unwrap()]
    );
}

/// Plan an implement run on the factory's first task; returns its id.
fn start_worker(db: &Database, factory: &Factory) -> String {
    let task = &state::list_tasks(db, &factory.id).unwrap()[0];
    claudette::factory::runs::plan_run(
        db,
        claudette::factory::runs::PlanRun {
            factory_id: factory.id.clone(),
            task_id: Some(task.id.clone()),
            role_kind: RoleKind::Implement,
            role_id: factory
                .recipe
                .roles
                .iter()
                .find(|r| r.kind == RoleKind::Implement)
                .unwrap()
                .id
                .clone(),
            agent: Default::default(),
            permission: Some("full".into()),
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap()
    .id
}

// ----- archive -----

/// A worker workspace for `task`, created and attached like a spawn would.
async fn attach_worker(fx: &Fixture, host: &TestHost, task: &FactoryTask, name: &str) -> String {
    let ws = host
        .create_lead_workspace(&fx.hold(), name, None)
        .await
        .unwrap();
    state::attach_workspace(&fx.db(), &task.id, &ws.workspace_id).unwrap();
    ws.workspace_id
}

fn workspace_status(db: &Database, id: &str) -> WorkspaceStatus {
    db.list_workspaces()
        .unwrap()
        .into_iter()
        .find(|w| w.id == id)
        .unwrap()
        .status
}

#[tokio::test]
async fn archive_refuses_while_a_run_is_unsettled_and_touches_no_workspace() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a"]).await;
    let db = fx.db();
    let task = &state::list_tasks(&db, &factory.id).unwrap()[0];
    let worker = attach_worker(&fx, &host, task, "worker-a").await;
    start_worker(&db, &factory);

    let err = archive_factory_with(&host, &factory.id, true)
        .await
        .unwrap_err();
    assert_eq!(err.code, "factory_has_active_runs");
    assert_eq!(lead_run(&db, &factory).status, RunStatus::Running);
    assert!(host.archived.lock().unwrap().is_empty());
    assert_eq!(workspace_status(&db, &worker), WorkspaceStatus::Active);
    assert_eq!(
        state::get_factory(&db, &factory.id).unwrap().status,
        FactoryStatus::Active
    );
}

#[tokio::test]
async fn archive_archives_active_workers_only_when_asked() {
    let fx = fixture().await;
    let (host, kept) = created(&fx, "Kept", &["a"]).await;
    let (_, gone) = created(&fx, "Gone", &["a", "b", "c"]).await;
    let db = fx.db();

    // `archive_workers = false` leaves the worker alone.
    let kept_task = &state::list_tasks(&db, &kept.id).unwrap()[0];
    let kept_worker = attach_worker(&fx, &host, kept_task, "kept-worker").await;
    let f = archive_factory_with(&host, &kept.id, false).await.unwrap();
    assert_eq!(f.status, FactoryStatus::Archived);
    // Archiving ends the running lead run as stopped (D22).
    assert_eq!(lead_run(&db, &kept).status, RunStatus::Stopped);
    assert_eq!(workspace_status(&db, &kept_worker), WorkspaceStatus::Active);

    // `true` archives every active worker; an archived one is skipped and
    // the lead workspace is never touched.
    let tasks = state::list_tasks(&db, &gone.id).unwrap();
    let w1 = attach_worker(&fx, &host, &tasks[0], "gone-1").await;
    let w2 = attach_worker(&fx, &host, &tasks[1], "gone-2").await;
    let w3 = attach_worker(&fx, &host, &tasks[2], "gone-3").await;
    host.archive_workspace(&w3).await.unwrap();
    host.archived.lock().unwrap().clear();
    stop_lead(&db, &gone);
    archive_factory_with(&host, &gone.id, true).await.unwrap();
    let mut archived = host.archived.lock().unwrap().clone();
    archived.sort();
    let mut expected = vec![w1.clone(), w2.clone()];
    expected.sort();
    assert_eq!(archived, expected);
    for w in [&w1, &w2, &w3] {
        assert_eq!(workspace_status(&db, w), WorkspaceStatus::Archived);
    }
    assert_eq!(
        workspace_status(&db, &gone.lead_workspace_id),
        WorkspaceStatus::Active
    );
    assert_eq!(workspace_status(&db, &kept_worker), WorkspaceStatus::Active);
}

#[tokio::test]
async fn a_worker_that_fails_to_archive_does_not_stop_the_sweep() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a", "b"]).await;
    let db = fx.db();
    let tasks = state::list_tasks(&db, &factory.id).unwrap();
    let first = attach_worker(&fx, &host, &tasks[0], "worker-a").await;
    let second = attach_worker(&fx, &host, &tasks[1], "worker-b").await;
    host.archive_fail.lock().unwrap().insert(first.clone());
    let f = archive_factory_with(&host, &factory.id, true)
        .await
        .unwrap();
    assert_eq!(f.status, FactoryStatus::Archived);
    assert_eq!(workspace_status(&db, &first), WorkspaceStatus::Active);
    assert_eq!(workspace_status(&db, &second), WorkspaceStatus::Archived);
    let actions = journal::list_open_owner_actions(&db, &factory.id).unwrap();
    assert_eq!(actions.len(), 1);
    assert!(actions[0].body.contains(&first));
    assert!(actions[0].body.contains("worktree busy"));
    assert_eq!(
        host.updates.lock().unwrap().last(),
        Some(&factory.id),
        "announced although a worker failed"
    );

    // D28: archiving stopped the lead's agent, once.
    let lead_session = factory.lead_session_id.clone().unwrap();
    assert_eq!(
        *host.stopped.lock().unwrap(),
        std::slice::from_ref(&lead_session)
    );

    // A retry on the archived factory sweeps the worker that is left, and
    // does not stop the lead again (its chat may have been restarted).
    host.archive_fail.lock().unwrap().clear();
    archive_factory_with(&host, &factory.id, true)
        .await
        .unwrap();
    assert_eq!(workspace_status(&db, &first), WorkspaceStatus::Archived);
    assert_eq!(
        *host.stopped.lock().unwrap(),
        std::slice::from_ref(&lead_session)
    );
    // Without workers, archiving an archived factory is still refused.
    assert_eq!(
        archive_factory_with(&host, &factory.id, false)
            .await
            .unwrap_err()
            .code,
        "illegal_factory_status"
    );
}

#[test]
fn worker_archives_keep_the_branch_and_ask_before_scripts() {
    let fx_repo = |auto_run: bool| Repository {
        id: "r".into(),
        name: "r".into(),
        path: "/tmp/r".into(),
        path_slug: "r".into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: auto_run,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    };
    for repo in [None, Some(fx_repo(false)), Some(fx_repo(true))] {
        let args = worker_archive_args(repo.as_ref());
        assert_eq!(args.delete_branch_override, Some(false));
        assert_eq!(
            args.skip_archive_script,
            !repo.is_some_and(|r| r.archive_script_auto_run)
        );
    }
}

#[tokio::test]
async fn task_commands_create_update_and_reorder_and_refuse_bad_input() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a", "b"]).await;
    let db = fx.db();
    let c = create_factory_task_with(
        &host,
        NewTask {
            factory_id: factory.id.clone(),
            ..task("c")
        },
    )
    .unwrap();
    assert_eq!(c.stage, TaskStage::Backlog);
    assert_eq!(
        create_factory_task_with(
            &host,
            NewTask {
                factory_id: factory.id.clone(),
                ..task("  ")
            }
        )
        .unwrap_err()
        .code,
        "invalid"
    );

    let updated = update_factory_task_with(
        &host,
        &c.id,
        TaskPatch {
            spec: Some("do it".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(updated.spec, "do it");
    assert_eq!(
        update_factory_task_with(&host, "nope", TaskPatch::default())
            .unwrap_err()
            .code,
        "not_found"
    );

    let mut ids: Vec<String> = state::list_tasks(&db, &factory.id)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    ids.reverse();
    reorder_factory_backlog_with(&host, &factory.id, &ids).unwrap();
    let order: Vec<String> = state::list_tasks(&db, &factory.id)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(order, ids);
    let dup = vec![ids[0].clone(), ids[0].clone()];
    assert_eq!(
        reorder_factory_backlog_with(&host, &factory.id, &dup)
            .unwrap_err()
            .code,
        "invalid"
    );
}

#[tokio::test]
async fn reorder_of_an_unknown_factory_is_not_found() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a"]).await;
    let ids: Vec<String> = state::list_tasks(&fx.db(), &factory.id)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    let err = reorder_factory_backlog_with(&host, "missing", &ids).unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");
    assert!(err.message.contains("missing"), "{err}");
}

#[tokio::test]
async fn owner_actions_complete_once() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &[]).await;
    let db = fx.db();
    let action = journal::add_owner_action(&db, &factory.id, None, "approve").unwrap();
    let done =
        complete_factory_owner_action_with(&host, &factory.id, action.id, Some("ok")).unwrap();
    assert_eq!(done.kind, FactoryEventKind::OwnerActionDone);
    assert_eq!(
        complete_factory_owner_action_with(&host, &factory.id, action.id, None)
            .unwrap_err()
            .code,
        "owner_action_already_done"
    );
}

#[tokio::test]
async fn approving_a_task_or_asking_for_changes_wakes_the_lead_and_untagged_actions_do_not() {
    use super::super::insights::request_factory_task_changes_with;
    use claudette::model::TaskStage;
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a"]).await;
    let db = fx.db();
    let woken = |h: &TestHost| h.woken.lock().unwrap().len();
    let before = woken(&host);

    let untagged = journal::add_owner_action(&db, &factory.id, None, "decide").unwrap();
    complete_factory_owner_action_with(&host, &factory.id, untagged.id, None).unwrap();
    assert_eq!(woken(&host), before, "an action with no task stays silent");

    let task = state::list_tasks(&db, &factory.id).unwrap().remove(0);
    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
    ] {
        state::move_task(&db, &task.id, stage, None).unwrap();
    }
    let approval =
        journal::add_owner_action(&db, &factory.id, Some(&task.id), "approve a").unwrap();
    assert_eq!(
        request_factory_task_changes_with(&host, &factory.id, &task.id, " ")
            .unwrap_err()
            .code,
        "invalid"
    );
    assert_eq!(woken(&host), before, "a refusal wakes nobody");
    request_factory_task_changes_with(&host, &factory.id, &task.id, "add tests").unwrap();
    assert_eq!(woken(&host), before + 1);
    // D38: the request closed the open ask, so it cannot be clicked later.
    assert!(
        journal::list_open_owner_actions(&db, &factory.id)
            .unwrap()
            .iter()
            .all(|a| a.id != approval.id),
        "the ask is closed"
    );
    assert_eq!(
        complete_factory_owner_action_with(&host, &factory.id, approval.id, None)
            .unwrap_err()
            .code,
        "owner_action_already_done"
    );
    assert_eq!(
        woken(&host),
        before + 1,
        "a refused completion wakes nobody"
    );
    let again =
        journal::add_owner_action(&db, &factory.id, Some(&task.id), "approve a again").unwrap();
    complete_factory_owner_action_with(&host, &factory.id, again.id, None).unwrap();
    assert_eq!(woken(&host), before + 2);
    assert!(host.woken.lock().unwrap().iter().all(|f| *f == factory.id));
}

#[tokio::test]
async fn reads_return_the_snapshot_membership_events_and_usage() {
    let fx = fixture().await;
    let (_host, factory) = created(&fx, "F", &["a"]).await;
    let db = fx.db();

    let snap = get_factory_status_in(&db, &factory.id).unwrap();
    assert_eq!(snap.factory_id, factory.id);
    assert_eq!(snap.active_runs.len(), 1, "the lead run");
    assert_eq!(
        get_factory_status_in(&db, "nope").unwrap_err().code,
        "not_found"
    );

    let lead = get_factory_for_workspace_in(&db, &factory.lead_workspace_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        (lead.factory_id.as_str(), lead.role),
        (factory.id.as_str(), MembershipRole::Lead)
    );
    assert_eq!(get_factory_for_workspace_in(&db, "nope").unwrap(), None);

    let all = list_factory_events_page_in(&db, &factory.id, None, None).unwrap();
    let kinds: Vec<_> = all.iter().map(|e| e.kind).collect();
    assert!(kinds.contains(&FactoryEventKind::Note), "{kinds:?}");
    assert!(kinds.contains(&FactoryEventKind::RunSpawned), "{kinds:?}");
    let after = list_factory_events_page_in(&db, &factory.id, Some(all[0].id), Some(1)).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, all[1].id);
    // A non-positive limit is clamped to one event.
    assert_eq!(
        list_factory_events_page_in(&db, &factory.id, None, Some(0))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        list_factory_events_page_in(&db, "nope", None, None)
            .unwrap_err()
            .code,
        "not_found"
    );

    let usage = get_factory_usage_in(&db, &factory.id).unwrap();
    assert_eq!(usage.spent_usd, 0.0);
    assert_eq!(
        get_factory_usage_in(&db, "nope").unwrap_err().code,
        "not_found"
    );
}

#[tokio::test]
async fn the_ci_guard_covers_running_factories_only() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a"]).await;
    let db = fx.db();
    let task = &state::list_tasks(&db, &factory.id).unwrap()[0];
    let worker = attach_worker(&fx, &host, task, "worker-a").await;
    let plain = host
        .create_lead_workspace(&fx.hold(), "plain", None)
        .await
        .unwrap()
        .workspace_id;
    assert!(in_running_factory(&fx.db_path, &factory.lead_workspace_id));
    assert!(in_running_factory(&fx.db_path, &worker));
    assert!(!in_running_factory(&fx.db_path, &plain));
    pause_factory_with(&host, &factory.id).unwrap();
    assert!(in_running_factory(&fx.db_path, &worker), "paused");
    // D29: once the factory ends its workspaces are ordinary again.
    complete_factory_with(&host, &factory.id).await.unwrap();
    assert!(!in_running_factory(&fx.db_path, &worker));
    assert!(!in_running_factory(&fx.db_path, &factory.lead_workspace_id));
    // A broken database counts as "no".
    assert!(!in_running_factory(
        std::path::Path::new("/nonexistent/dir/db.sqlite"),
        &worker
    ));
}

#[tokio::test]
async fn a_failed_setup_script_still_creates_the_factory_and_opens_an_owner_action() {
    let fx = fixture().await;
    let host = TestHost {
        setup_failed: true,
        ..fx.host()
    };
    let factory = create_factory_with(&host, fx.input("F")).await.unwrap();
    let db = fx.db();
    let actions = journal::list_open_owner_actions(&db, &factory.id).unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].body, SETUP_FAILED_ACTION);
    assert_eq!(
        host.sent.lock().unwrap().len(),
        1,
        "the brief is still sent"
    );
    assert_eq!(lead_run(&db, &factory).status, RunStatus::Running);
}

#[tokio::test]
async fn an_unreadable_repo_config_is_refused_before_any_workspace_exists() {
    let fx = fixture().await;
    std::fs::write(
        std::path::Path::new(&fx.repo.path).join(".claudette.json"),
        "{ not json",
    )
    .unwrap();
    let db = fx.db();
    assert_eq!(
        recipe_for_new_factory_in(&db, &fx.repo.id)
            .unwrap_err()
            .code,
        codes::CONFIG_INVALID
    );
    let host = fx.host();
    let err = create_factory_with(&host, fx.input("F")).await.unwrap_err();
    assert_eq!(err.code, codes::CONFIG_INVALID);
    assert!(host.created().is_empty());
}

/// The lead's chat exists before the factory's rows do (in the app the
/// setup script runs in between). A non-owner's remote prompt into it is
/// refused from the moment the workspace exists, and the hold that does it
/// is gone once the creation ends, whether it worked or not.
#[tokio::test]
async fn a_remote_prompt_during_the_lead_workspaces_setup_is_refused() {
    let fx = fixture().await;
    let held = |fx: &Fixture| {
        fx.db()
            .factory_is_creating_workspace_in(&fx.repo.id)
            .unwrap()
    };

    let (host, factory) = created(&fx, "F", &["a"]).await;
    assert_eq!(
        *host.remote_prompt_refused.lock().unwrap(),
        [
            (CreateStep::WorkspaceCreated, true),
            (CreateStep::FactoryWritten, true)
        ]
    );
    assert!(!held(&fx));
    // Still closed afterwards: the lead run names the chat now.
    let lead = lead_run(&fx.db(), &factory).chat_session_id.unwrap();
    assert!(
        claudette::remote_access::closed_chats::factory_closure(&fx.db(), &lead)
            .unwrap()
            .is_some()
    );

    let failing = TestHost {
        fail_at: Some(CreateStep::WorkspaceCreated),
        ..fx.host()
    };
    create_factory_with(&failing, fx.input("Doomed"))
        .await
        .unwrap_err();
    assert_eq!(
        *failing.remote_prompt_refused.lock().unwrap(),
        [(CreateStep::WorkspaceCreated, true)]
    );
    assert!(!held(&fx));
}

#[tokio::test]
async fn one_creation_at_a_time_per_repository() {
    let fx = fixture().await;
    let host = TestHost {
        fail_at: Some(CreateStep::FactoryWritten),
        ..fx.host()
    };
    // Another creation holds the slot: refused, nothing created.
    assert!(host.try_begin_create(&fx.repo.id));
    let err = create_factory_with(&host, fx.input("F")).await.unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_CREATE_IN_FLIGHT);
    assert!(host.created().is_empty());
    host.end_create(&fx.repo.id);
    // A failed creation releases the slot.
    create_factory_with(&host, fx.input("F")).await.unwrap_err();
    assert_eq!(host.created().len(), 1);
    assert!(host.slots.lock().unwrap().is_empty());
    // And a successful one too.
    create_factory_with(&fx.host(), fx.input("G"))
        .await
        .unwrap();
}

#[tokio::test]
async fn every_mutating_command_announces_its_factory_once() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &["a", "b"]).await;
    let id = factory.id.clone();
    let db = fx.db();
    let count = |host: &TestHost| host.updates.lock().unwrap().len();
    let mut expected = 1; // create
    assert_eq!(*host.updates.lock().unwrap(), std::slice::from_ref(&id));

    let tasks = state::list_tasks(&db, &id).unwrap();
    let ids: Vec<String> = tasks.iter().rev().map(|t| t.id.clone()).collect();
    let action = journal::add_owner_action(&db, &id, None, "x").unwrap();
    update_factory_settings_with(
        &host,
        &id,
        FactorySettingsPatch {
            max_workers: Some(2),
            ..Default::default()
        },
    )
    .unwrap();
    create_factory_task_with(
        &host,
        NewTask {
            factory_id: id.clone(),
            ..task("c")
        },
    )
    .unwrap();
    update_factory_task_with(&host, &tasks[0].id, TaskPatch::default()).unwrap();
    reorder_factory_backlog_with(&host, &id, &ids).unwrap();
    complete_factory_owner_action_with(&host, &id, action.id, None).unwrap();
    pause_factory_with(&host, &id).unwrap();
    resume_factory_with(&host, &id, &by_owner()).unwrap();
    complete_factory_with(&host, &id).await.unwrap();
    archive_factory_with(&host, &id, false).await.unwrap();
    expected += 9;
    assert_eq!(count(&host), expected);
    assert!(host.updates.lock().unwrap().iter().all(|u| *u == id));

    // Refusals announce nothing.
    assert!(pause_factory_with(&host, &id).is_err());
    assert!(update_factory_task_with(&host, "nope", TaskPatch::default()).is_err());
    assert!(complete_factory_with(&host, &id).await.is_err());
    assert_eq!(count(&host), expected);
}

#[tokio::test]
async fn events_page_by_cursor_and_clamp_the_limit() {
    let fx = fixture().await;
    let (_host, factory) = created(&fx, "F", &[]).await;
    let db = fx.db();
    for i in 0..600 {
        journal::record_lesson(&db, &factory.id, None, &format!("lesson {i}")).unwrap();
    }
    let total = 600 + 2; // plus factory_created and run_spawned
    // Without a cursor: the newest page, ascending; default limit 200.
    let newest = list_factory_events_page_in(&db, &factory.id, None, None).unwrap();
    assert_eq!(newest.len(), EVENTS_PAGE_DEFAULT as usize);
    assert!(newest.windows(2).all(|w| w[0].id < w[1].id));
    assert_eq!(newest.last().unwrap().body, "lesson 599");
    // A limit above the cap is clamped to it; below 1 to 1.
    assert_eq!(
        list_factory_events_page_in(&db, &factory.id, None, Some(10_000))
            .unwrap()
            .len(),
        EVENTS_PAGE_MAX as usize
    );
    assert_eq!(
        list_factory_events_page_in(&db, &factory.id, None, Some(-5))
            .unwrap()
            .len(),
        1
    );
    // Following the cursor from the start reads every event once, in order.
    let mut seen = Vec::new();
    let mut cursor = Some(0);
    loop {
        let page = list_factory_events_page_in(&db, &factory.id, cursor, Some(250)).unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 250);
        cursor = Some(page.last().unwrap().id);
        seen.extend(page.into_iter().map(|e| e.id));
    }
    assert_eq!(seen.len(), total);
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
}

// ----- in-memory membership (T16) -----

/// A host whose membership is loaded from the (factory-less) database.
fn host_with_membership(fx: &Fixture) -> TestHost {
    let m = claudette::factory::membership::Membership::default();
    m.load(&fx.db()).unwrap();
    assert!(!m.may_be_open() && !m.may_have_any_run());
    TestHost {
        membership: Some(m),
        ..fx.host()
    }
}

#[tokio::test]
async fn a_new_factory_opens_the_membership_and_ending_it_closes_it() {
    let fx = fixture().await;
    let host = host_with_membership(&fx);
    let factory = create_factory_with(&host, fx.input("F")).await.unwrap();
    let m = host.membership.as_ref().unwrap();
    let lead = factory.lead_session_id.clone().unwrap();
    assert!(m.may_have_run(&lead), "the lead session is a member");
    assert!(m.may_be_open() && m.may_have_any_run());
    complete_factory_with(&host, &factory.id).await.unwrap();
    assert!(!m.may_be_open(), "no factory is open any more");
    assert!(m.may_have_any_run(), "its runs still list their tools");

    let second = create_factory_with(&host, fx.input("G")).await.unwrap();
    assert!(m.may_be_open());
    archive_factory_with(&host, &second.id, false)
        .await
        .unwrap();
    assert!(!m.may_be_open());
}

#[tokio::test]
async fn an_undone_creation_leaves_no_factory_open() {
    let fx = fixture().await;
    let host = TestHost {
        fail_at: Some(CreateStep::FactoryWritten),
        ..host_with_membership(&fx)
    };
    create_factory_with(&host, fx.input("Doomed"))
        .await
        .unwrap_err();
    let m = host.membership.as_ref().unwrap();
    assert!(!m.may_be_open());
}

#[test]
fn every_host_states_its_membership() {
    // Required, so a new production host cannot silently bind nothing.
    let src: String = include_str!("../manage.rs").split_whitespace().collect();
    assert!(src.contains("fnmembership(&self)->Option<&Membership>;"));
    assert!(!src.contains("fnmembership(&self)->Option<&Membership>{None"));
}

// ----- T17: guidance, owner-added tasks, the lead's level -----

#[tokio::test]
async fn the_lead_brief_carries_the_recipes_guidance_when_it_has_any() {
    let fx = fixture().await;
    let brief = |host: &TestHost| host.sent.lock().unwrap()[0].1.clone();
    let (host, _) = created(&fx, "With guidance", &[]).await;
    let text = brief(&host);
    assert!(
        text.contains(&format!(
            "<recipe_guidance>\n{}\n</recipe_guidance>",
            default_recipe().guidance
        )),
        "{text}"
    );

    let mut silent = default_recipe();
    silent.guidance = String::new();
    let host = fx.host();
    create_factory_with(
        &host,
        CreateFactoryInput {
            recipe: Some(silent),
            ..fx.input("Without guidance")
        },
    )
    .await
    .unwrap();
    assert!(!brief(&host).contains("\n<recipe_guidance>\n"));
}

#[tokio::test]
async fn a_task_the_owner_adds_wakes_the_lead_and_a_plain_create_does_not() {
    let fx = fixture().await;
    let (host, factory) = created(&fx, "F", &[]).await;
    let new = |title: &str| NewTask {
        factory_id: factory.id.clone(),
        ..task(title)
    };
    let woken = |h: &TestHost| h.woken.lock().unwrap().clone();
    let before = woken(&host).len();

    // What the lead's `task_create` tool and an agent's CLI call use.
    create_factory_task_with(&host, new("the lead's")).unwrap();
    assert_eq!(woken(&host).len(), before);
    assert_eq!(
        orchestration::pending_wake(&fx.db(), &factory.id).unwrap(),
        None
    );

    let added = create_owner_factory_task_with(&host, new("the owner's")).unwrap();
    assert_eq!(woken(&host)[before..].to_vec(), vec![factory.id.clone()]);
    let batch = orchestration::pending_wake(&fx.db(), &factory.id)
        .unwrap()
        .unwrap();
    assert_eq!(batch.items.len(), 1);
    assert!(orchestration::format_wake_message(&batch).contains(&added.id));

    // A refused task wakes nobody.
    assert!(create_owner_factory_task_with(&host, new(" ")).is_err());
    assert_eq!(woken(&host).len(), before + 1);
}

fn recipe_with_lead_permission(permission: &str) -> Recipe {
    let mut recipe = default_recipe();
    recipe
        .roles
        .iter_mut()
        .find(|r| r.kind == RoleKind::Lead)
        .unwrap()
        .permission = permission.into();
    recipe
}

/// D40: a recipe that gives the lead less than `full` never creates a
/// workspace, and one in `.claudette.json` is dropped with a warning.
#[tokio::test]
async fn a_lead_below_full_is_refused_at_creation_and_dropped_from_the_repo_config() {
    let fx = fixture().await;
    let host = fx.host();
    let err = create_factory_with(
        &host,
        CreateFactoryInput {
            recipe: Some(recipe_with_lead_permission("standard")),
            ..fx.input("F")
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, codes::RECIPE_INVALID, "{err}");
    assert!(err.message.contains("always runs at"), "{err}");
    assert!(host.created().is_empty());
    assert!(fx.db().list_factories().unwrap().is_empty());
    assert_eq!(
        validate_factory_recipe_inner(&recipe_with_lead_permission("standard")),
        vec![RecipeIssue::LeadPermissionNotFull {
            role: "lead".into(),
            permission: "standard".into()
        }]
    );

    std::fs::write(
        std::path::Path::new(&fx.repo.path).join(".claudette.json"),
        serde_json::json!({"factory": {"recipe": recipe_with_lead_permission("readonly")}})
            .to_string(),
    )
    .unwrap();
    let config = claudette::config::load_config(std::path::Path::new(&fx.repo.path))
        .unwrap()
        .unwrap();
    assert!(
        config
            .warnings
            .iter()
            .any(|w| w.contains("factory.recipe") && w.contains("always runs at")),
        "{:?}",
        config.warnings
    );
    let got = recipe_for_new_factory_in(&fx.db(), &fx.repo.id).unwrap();
    assert_eq!(
        (got.source, got.recipe, got.issues),
        (RecipeSource::Default, default_recipe(), vec![])
    );

    // Explicit `full` and an unset level are the same thing.
    let host = fx.host();
    create_factory_with(
        &host,
        CreateFactoryInput {
            recipe: Some(recipe_with_lead_permission("full")),
            ..fx.input("Full")
        },
    )
    .await
    .unwrap();
    assert_eq!(host.sent.lock().unwrap()[0].3, LEAD_PERMISSION);
}

/// The task drawer's read: the task filter applies before the page limit,
/// and review-group notes come back with the task's own events.
#[tokio::test]
async fn a_tasks_events_page_survives_a_long_log_of_other_tasks() {
    let fx = fixture().await;
    let (_host, factory) = created(&fx, "F", &["mine", "other"]).await;
    let db = fx.db();
    let tasks = state::list_tasks(&db, &factory.id).unwrap();
    let (mine, other) = (&tasks[0], &tasks[1]);
    let decision =
        journal::record_decision(&db, &factory.id, Some(&mine.id), "Use commas").unwrap();
    let group = claudette::factory::review_merge::ReviewGroup {
        group_id: "g1".into(),
        factory_id: factory.id.clone(),
        task_id: Some(mine.id.clone()),
        role_id: "review".into(),
        members: vec!["m1".into(), "m2".into()],
        sealed_at: String::new(),
    };
    claudette::factory::review_merge::seal_group(&db, &group).unwrap();
    for i in 0..600 {
        journal::record_lesson(&db, &factory.id, Some(&other.id), &format!("l{i}")).unwrap();
    }
    let newest = list_factory_events_page_in(&db, &factory.id, None, Some(10_000)).unwrap();
    assert_eq!(newest.len(), EVENTS_PAGE_MAX as usize);
    assert!(newest.iter().all(|e| e.id != decision.id));

    let page =
        list_factory_task_events_page_in(&db, &factory.id, &mine.id, None, Some(10_000)).unwrap();
    assert!(page.iter().any(|e| e.id == decision.id));
    assert!(
        page.iter().any(|e| e
            .data
            .as_ref()
            .is_some_and(|d| d["event"] == claudette::factory::review_merge::REVIEW_GROUP)),
        "{page:?}"
    );
    assert!(
        page.iter()
            .all(|e| e.task_id.as_deref() == Some(mine.id.as_str()))
    );
    // The `list_factory_events` command: unfiltered as before, filtered
    // with `task_id`.
    let all = super::super::list_factory_events_in(&db, &factory.id, None).unwrap();
    assert!(all.iter().all(|e| e.id != decision.id));
    let ids = |events: &[claudette::model::FactoryEvent]| -> Vec<i64> {
        events.iter().map(|e| e.id).collect()
    };
    assert_eq!(
        ids(&super::super::list_factory_events_in(&db, &factory.id, Some(&mine.id)).unwrap()),
        ids(&page)
    );
    assert_eq!(
        list_factory_task_events_page_in(&db, "nope", &mine.id, None, None)
            .unwrap_err()
            .code,
        "not_found"
    );
}

// ----- starting a factory (T25): drafts, the source chat, proposals -----

mod start {
    use super::*;
    use claudette::factory::lead::never_started;
    use claudette::factory::proposal;
    use claudette::model::factory_proposal::{ProposalPayload, ProposalStatus, ProposedTask};
    use claudette::model::{ChatMessage, ChatRole};

    use crate::commands::factory::start::{
        AGENT_CANNOT_START, resume_or_start_factory_with, validate_factory_setup_in,
    };

    fn sends(host: &TestHost) -> usize {
        host.sent.lock().unwrap().len()
    }

    /// An ordinary chat of the fixture's repository, with some history.
    async fn chat_with_history(fx: &Fixture, host: &TestHost) -> String {
        let ws = host
            .create_lead_workspace(&fx.hold(), "planning", None)
            .await
            .unwrap();
        let db = fx.db();
        for (i, (role, text)) in [
            (ChatRole::User, "Can you work through the checkout audit?"),
            (ChatRole::System, "SYSTEM: tool output dump"),
            (ChatRole::Assistant, "It splits into nine separate jobs."),
        ]
        .into_iter()
        .enumerate()
        {
            db.insert_chat_message(&ChatMessage {
                id: format!("m{i}"),
                workspace_id: ws.workspace_id.clone(),
                chat_session_id: ws.session_id.clone(),
                role,
                content: text.into(),
                cost_usd: None,
                duration_ms: None,
                created_at: format!("2026-12-01T00:00:0{i}Z"),
                thinking: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id: None,
                author: None,
            })
            .unwrap();
        }
        ws.session_id
    }

    #[test]
    fn old_create_input_json_still_parses_and_starts() {
        let old = serde_json::json!({
            "repository_id": "r1",
            "name": "F",
            "goal": "G",
            "max_workers": 2,
            "budget_usd": 0.0,
            "tasks": [{ "title": "a" }]
        });
        let input: CreateFactoryInput = serde_json::from_value(old.clone()).unwrap();
        assert!(input.starts());
        assert_eq!(input.source_chat_session_id, None);
        assert_eq!(input.proposal_id, None);
        assert!(input.tasks[0].depends_on_index.is_empty());
        // And it serializes without the new fields.
        let back = serde_json::to_value(&input).unwrap();
        for key in ["source_chat_session_id", "proposal_id", "start"] {
            assert!(back.get(key).is_none(), "{key}");
        }
        assert!(back["tasks"][0].get("depends_on_index").is_none());
    }

    #[tokio::test]
    async fn a_draft_is_created_paused_with_its_plan_and_sends_nothing() {
        let fx = fixture().await;
        let host = fx.host();
        let factory = create_factory_with(
            &host,
            CreateFactoryInput {
                start: Some(false),
                tasks: vec![task("a"), task("b")],
                ..fx.input("Draft Factory")
            },
        )
        .await
        .unwrap();
        let db = fx.db();
        assert_eq!(factory.status, FactoryStatus::Paused);
        assert_eq!(sends(&host), 0, "no brief for a draft");
        assert!(host.woken.lock().unwrap().is_empty());
        assert!(never_started(&db, &factory.id).unwrap());
        assert!(
            get_factory_status_in(&db, &factory.id)
                .unwrap()
                .never_started
        );
        assert_eq!(state::list_tasks(&db, &factory.id).unwrap().len(), 2);
        // The lead workspace and its (idle) lead run exist: the draft's cost.
        // The board counts that run as in any paused factory.
        assert_eq!(lead_run(&db, &factory).status, RunStatus::Running);
        let snapshot = get_factory_status_in(&db, &factory.id).unwrap();
        assert_eq!(snapshot.active_runs.len(), 1);
        assert_eq!(host.created().len(), 1);
    }

    #[tokio::test]
    async fn the_first_resume_of_a_draft_sends_one_brief_and_later_ones_do_not() {
        let fx = fixture().await;
        let host = fx.host();
        let factory = create_factory_with(
            &host,
            CreateFactoryInput {
                start: Some(false),
                recipe: Some(lead_recipe()),
                ..fx.input("Draft Factory")
            },
        )
        .await
        .unwrap();
        // An agent cannot start it.
        let refused = resume_or_start_factory_with(&host, &factory.id, true)
            .await
            .unwrap_err();
        assert_eq!(refused.code, AGENT_CANNOT_START);
        assert!(refused.message.contains("propose_factory"));
        assert_eq!(sends(&host), 0);

        // Two resumes racing: one brief.
        let (a, b) = tokio::join!(
            resume_or_start_factory_with(&host, &factory.id, false),
            resume_or_start_factory_with(&host, &factory.id, false),
        );
        assert!(
            a.is_ok() ^ b.is_ok(),
            "one starts, the other finds it active"
        );
        let db = fx.db();
        assert_eq!(sends(&host), 1);
        let (to, prompt, agent, permission) = host.sent.lock().unwrap()[0].clone();
        assert_eq!(Some(to), factory.lead_session_id.clone());
        assert!(prompt.starts_with("# Lead brief"), "{prompt}");
        assert_eq!(agent.model.as_deref(), Some("lead-model"));
        assert_eq!(permission, LEAD_PERMISSION);
        assert!(!never_started(&db, &factory.id).unwrap());
        assert_eq!(
            state::get_factory(&db, &factory.id).unwrap().status,
            FactoryStatus::Active
        );
        assert!(
            host.woken.lock().unwrap().is_empty(),
            "the brief, not a wake"
        );

        // Later pause/resume cycles are ordinary: a wake, no brief.
        pause_factory_with(&host, &factory.id).unwrap();
        resume_or_start_factory_with(&host, &factory.id, true)
            .await
            .unwrap();
        assert_eq!(sends(&host), 1);
        assert_eq!(host.woken.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_draft_whose_brief_cannot_be_sent_fails_its_lead_run_and_asks_the_owner() {
        let fx = fixture().await;
        let host = TestHost {
            send_error: Some("no backend".into()),
            ..fx.host()
        };
        let factory = create_factory_with(
            &host,
            CreateFactoryInput {
                start: Some(false),
                ..fx.input("Draft Factory")
            },
        )
        .await
        .unwrap();
        resume_or_start_factory_with(&host, &factory.id, false)
            .await
            .unwrap();
        let db = fx.db();
        assert_eq!(lead_run(&db, &factory).status, RunStatus::Failed);
        let actions = journal::list_open_owner_actions(&db, &factory.id).unwrap();
        assert!(actions[0].body.contains("no backend"));
    }

    #[tokio::test]
    async fn the_source_chat_comes_along_in_the_first_brief_without_system_rows() {
        let fx = fixture().await;
        let host = fx.host();
        let chat = chat_with_history(&fx, &host).await;
        let factory = create_factory_with(
            &host,
            CreateFactoryInput {
                source_chat_session_id: Some(chat.clone()),
                ..fx.input("From Chat")
            },
        )
        .await
        .unwrap();
        let prompt = host.sent.lock().unwrap()[0].1.clone();
        assert!(prompt.contains("<source_chat name="), "{prompt}");
        let title = fx.db().get_chat_session(&chat).unwrap().unwrap().name;
        assert!(
            prompt.contains(&format!("chat \"{}\"", title.trim())),
            "the chat's title"
        );
        assert!(prompt.contains("Can you work through the checkout audit?"));
        assert!(prompt.contains("It splits into nine separate jobs."));
        assert!(!prompt.contains("SYSTEM: tool output"));
        let noted = fx
            .db()
            .list_factory_events(&factory.id)
            .unwrap()
            .into_iter()
            .any(|e| {
                e.data.is_some_and(|d| {
                    d["event"] == "source_chat" && d["chat_session_id"] == chat.as_str()
                })
            });
        assert!(noted);

        // A draft keeps it for its first brief.
        let draft = create_factory_with(
            &host,
            CreateFactoryInput {
                source_chat_session_id: Some(chat),
                start: Some(false),
                ..fx.input("From Chat Draft")
            },
        )
        .await
        .unwrap();
        resume_or_start_factory_with(&host, &draft.id, false)
            .await
            .unwrap();
        let prompt = host.sent.lock().unwrap().last().unwrap().1.clone();
        assert!(prompt.contains("nine separate jobs"), "{prompt}");
    }

    #[tokio::test]
    async fn a_source_chat_of_another_repository_is_refused_before_anything_exists() {
        let fx = fixture().await;
        let host = fx.host();
        let db = fx.db();
        let mut other = fx.repo.clone();
        other.id = "r2".into();
        other.path_slug = "r2".into();
        other.path = fx
            .worktrees
            .path()
            .join("not-a-repo")
            .to_string_lossy()
            .to_string();
        db.insert_repository(&other).unwrap();
        db.insert_workspace(&claudette::model::Workspace {
            id: "w-other".into(),
            repository_id: "r2".into(),
            name: "w-other".into(),
            branch_name: "x".into(),
            worktree_path: None,
            status: WorkspaceStatus::Active,
            agent_status: claudette::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        })
        .unwrap();
        let foreign = db
            .default_session_id_for_workspace("w-other")
            .unwrap()
            .unwrap();
        let err = create_factory_with(
            &host,
            CreateFactoryInput {
                source_chat_session_id: Some(foreign),
                ..fx.input("Cross")
            },
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("another repository"), "{err}");
        assert!(host.created().is_empty());
        assert_eq!(sends(&host), 0);
    }

    #[tokio::test]
    async fn initial_tasks_may_depend_on_each_other_by_position() {
        let fx = fixture().await;
        let host = fx.host();
        let mut later = task("later");
        later.depends_on_index = vec![0];
        let factory = create_factory_with(
            &host,
            CreateFactoryInput {
                tasks: vec![task("first"), later],
                ..fx.input("Deps")
            },
        )
        .await
        .unwrap();
        let tasks = state::list_tasks(&fx.db(), &factory.id).unwrap();
        assert_eq!(tasks[1].depends_on, [tasks[0].id.clone()]);

        let mut cyclic = task("self");
        cyclic.depends_on_index = vec![0];
        let err = create_factory_with(
            &host,
            CreateFactoryInput {
                tasks: vec![cyclic],
                ..fx.input("Cycle")
            },
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("itself"), "{err}");
        assert_eq!(host.created().len(), 1, "refused before a workspace");
    }

    async fn proposal_in(fx: &Fixture, host: &TestHost) -> String {
        let chat = chat_with_history(fx, host).await;
        proposal::propose(
            &fx.db(),
            &chat,
            ProposalPayload {
                goal: "Revamp checkout".into(),
                tasks: vec![ProposedTask {
                    title: "a".into(),
                    ..Default::default()
                }],
                reason: "Separate files.".into(),
                ..Default::default()
            },
        )
        .map_err(|_| "propose")
        .unwrap()
        .id
    }

    #[tokio::test]
    async fn accepting_a_proposal_links_it_once() {
        let fx = fixture().await;
        let host = fx.host();
        let id = proposal_in(&fx, &host).await;
        let factory = create_factory_with(
            &host,
            CreateFactoryInput {
                proposal_id: Some(id.clone()),
                ..fx.input("Accepted")
            },
        )
        .await
        .unwrap();
        let p = proposal::get(&fx.db(), &id).unwrap();
        assert_eq!(p.status, ProposalStatus::Accepted);
        assert_eq!(p.factory_id.as_deref(), Some(factory.id.as_str()));
        let workspaces = host.created().len();
        let again = create_factory_with(
            &host,
            CreateFactoryInput {
                proposal_id: Some(id),
                ..fx.input("Twice")
            },
        )
        .await
        .unwrap_err();
        assert!(again.message.contains("already accepted"), "{again}");
        assert_eq!(host.created().len(), workspaces, "no second workspace");
    }

    #[tokio::test]
    async fn a_failed_creation_gives_the_proposal_back() {
        let fx = fixture().await;
        let host = TestHost {
            fail_at: Some(CreateStep::FactoryWritten),
            ..fx.host()
        };
        let id = proposal_in(&fx, &host).await;
        create_factory_with(
            &host,
            CreateFactoryInput {
                proposal_id: Some(id.clone()),
                ..fx.input("Fails")
            },
        )
        .await
        .unwrap_err();
        let p = proposal::get(&fx.db(), &id).unwrap();
        assert_eq!(p.status, ProposalStatus::Open);
        assert_eq!(p.factory_id, None);
    }

    #[tokio::test]
    async fn validate_factory_setup_lists_every_issue_with_core_rules() {
        let fx = fixture().await;
        let db = fx.db();
        let mut cyclic = task("x");
        cyclic.depends_on_index = vec![0];
        let issues = validate_factory_setup_in(
            &db,
            &CreateFactoryInput {
                name: " ".into(),
                max_workers: Some(0),
                budget_usd: Some(-1.0),
                tasks: vec![cyclic],
                proposal_id: Some("missing".into()),
                ..fx.input("ignored")
            },
        )
        .unwrap();
        let fields: Vec<_> = issues.iter().map(|i| i.field.as_str()).collect();
        assert_eq!(
            fields,
            ["name", "max_workers", "budget_usd", "tasks", "proposal_id"]
        );
        // Budget 0 passes, as create allows it.
        let ok = validate_factory_setup_in(
            &db,
            &CreateFactoryInput {
                budget_usd: Some(0.0),
                ..fx.input("Fine")
            },
        )
        .unwrap();
        assert!(ok.is_empty(), "{ok:?}");
        assert_eq!(
            validate_factory_setup_in(
                &db,
                &CreateFactoryInput {
                    repository_id: "nope".into(),
                    ..fx.input("x")
                }
            )
            .unwrap_err()
            .code,
            "not_found"
        );
    }
}

/// Ending a factory sweeps its review rounds at once (T24): a review
/// loop's ask on it is closed then, not at the next launch.
#[tokio::test]
async fn ending_a_factory_closes_its_review_loop_asks() {
    use claudette::factory::review_rounds::{
        self as rounds, REVIEW_LOOP_ASK, REVIEW_ROUND_RESOLVED, RoundOpened,
    };
    let fx = fixture().await;
    let host = TestHost {
        send_error: Some("backend offline".into()),
        ..fx.host()
    };
    let factory = create_factory_with(&host, fx.input("F")).await.unwrap();
    let db = fx.db();
    let mut with_loop = db.get_factory(&factory.id).unwrap().unwrap();
    for role in &mut with_loop.recipe.roles {
        if role.kind == RoleKind::Review {
            role.review_loop = Some(Default::default());
        }
    }
    db.update_factory(&with_loop).unwrap();
    let task = claudette::factory::state::create_task(
        &db,
        claudette::factory::state::NewTask {
            factory_id: factory.id.clone(),
            title: "t".into(),
            ..Default::default()
        },
    )
    .unwrap();
    // Round 1 resolved at the cap with its ask open, as the engine writes it.
    let opened = RoundOpened {
        round: 1,
        role_id: "review".into(),
        loop_on: true,
        ..Default::default()
    };
    let key = rounds::claim_round(&db, &factory.id, &task.id, &opened)
        .unwrap()
        .unwrap();
    db.insert_factory_event(
        &factory.id,
        Some(&task.id),
        Some(&key),
        FactoryEventKind::Note,
        "resolved",
        Some(&serde_json::json!({
            "event": REVIEW_ROUND_RESOLVED,
            "record": {"round": 1, "counts": true,
                       "step": {"step": "ask_owner", "reason": {"kind": "round_cap", "rounds": 1}}},
            "loop_on": true, "open_blocking": 1,
        })),
    )
    .unwrap();
    let ask = db
        .insert_factory_event(
            &factory.id,
            Some(&task.id),
            Some(&key),
            FactoryEventKind::OwnerAction,
            "ask",
            Some(&serde_json::json!({ "event": REVIEW_LOOP_ASK, "round": 1 })),
        )
        .unwrap();
    let open = |db: &Database| {
        journal::list_open_owner_actions(db, &factory.id)
            .unwrap()
            .iter()
            .any(|e| e.id == ask.id)
    };
    assert!(open(&db));
    complete_factory_with(&host, &factory.id).await.unwrap();
    assert!(!open(&fx.db()), "closed when the factory ended");
}

#[tokio::test]
async fn create_factory_integration_branch_supports_custom_auto_derived_and_repo_default() {
    let fx = fixture().await;
    let host = fx.host();

    // 1. Custom integration branch name.
    let mut input = fx.input("Release Train");
    input.delivery_mode = Some(DeliveryMode::IntegrationBranch);
    input.integration_branch = Some("feat/release-v2".into());
    let f1 = create_factory_with(&host, input).await.unwrap();
    assert_eq!(f1.delivery_mode, DeliveryMode::IntegrationBranch);
    assert_eq!(f1.integration_branch.as_deref(), Some("feat/release-v2"));
    let ws1 = fx
        .db()
        .list_workspaces()
        .unwrap()
        .into_iter()
        .find(|w| w.id == f1.lead_workspace_id)
        .unwrap();
    assert_eq!(ws1.name, "release-train-lead");
    assert_eq!(ws1.branch_name, "feat/release-v2");
    assert!(fx.branches().await.iter().any(|b| b == "feat/release-v2"));
    let sent_brief = host.sent.lock().unwrap().last().unwrap().1.clone();
    assert!(sent_brief.contains("feat/release-v2"), "{sent_brief}");
    assert!(sent_brief.contains("factory_link_pr"), "{sent_brief}");

    // 2. Duplicate custom branch name is refused and leaves no orphan workspace/factory.
    let mut dup = fx.input("Another");
    dup.delivery_mode = Some(DeliveryMode::IntegrationBranch);
    dup.integration_branch = Some("feat/release-v2".into());
    let err = create_factory_with(&host, dup).await.unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_CREATE_FAILED);
    assert_eq!(fx.db().list_factories().unwrap().len(), 1);

    // 3. Auto-derived integration branch (no -lead suffix, uses prefix + slug).
    let mut auto = fx.input("Release Train");
    auto.delivery_mode = Some(DeliveryMode::IntegrationBranch);
    let f2 = create_factory_with(&host, auto).await.unwrap();
    assert_eq!(f2.delivery_mode, DeliveryMode::IntegrationBranch);
    assert_eq!(f2.integration_branch.as_deref(), Some("test/release-train"));

    // 4. Repo `.claudette.json` default `factory.delivery_mode: "integration_branch"`
    //    is surfaced by `recipe_for_new_factory_in` and inherited when input omits it.
    std::fs::write(
        Path::new(&fx.repo.path).join(".claudette.json"),
        r#"{"factory": {"delivery_mode": "integration_branch"}}"#,
    )
    .unwrap();
    let defaults = recipe_for_new_factory_in(&fx.db(), &fx.repo.id).unwrap();
    assert_eq!(
        defaults.delivery_mode,
        Some(DeliveryMode::IntegrationBranch)
    );

    let f3 = create_factory_with(&host, fx.input("Release Train"))
        .await
        .unwrap();
    assert_eq!(f3.delivery_mode, DeliveryMode::IntegrationBranch);
    // Auto-derived name avoids colliding with `test/release-train`.
    assert_eq!(
        f3.integration_branch.as_deref(),
        Some("test/release-train-2")
    );
}
