//! Fixtures for the factory service tests.

use std::path::{Path, PathBuf};

use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::model::{
    Factory, FactoryPermissions, FactoryTask, Recipe, RecipeRole, RoleKind, TaskStage, TurnUsage,
};

use super::runs::{PlanRun, plan_run};
use super::state::{NewFactory, NewTask, create_factory, create_task};

/// Repository `r1` with lead workspace `lead` and worker workspaces
/// `w1`..`w3`; repository `r2` with workspace `other`.
pub(crate) fn seed(db: &Database) {
    db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
        .unwrap();
    db.insert_repository(&make_repo("r2", "/tmp/r2", "r2"))
        .unwrap();
    for ws in ["lead", "w1", "w2", "w3"] {
        db.insert_workspace(&make_workspace(ws, "r1", ws)).unwrap();
    }
    db.insert_workspace(&make_workspace("other", "r2", "other"))
        .unwrap();
}

/// One role per non-lead kind, each with the kind's name as its id.
pub(crate) fn recipe() -> Recipe {
    Recipe {
        roles: [
            RoleKind::Implement,
            RoleKind::Fix,
            RoleKind::Review,
            RoleKind::MergeReview,
        ]
        .into_iter()
        .map(|kind| RecipeRole {
            id: kind.as_str().into(),
            kind,
            ..Default::default()
        })
        .collect(),
        guidance: String::new(),
        workflow_lua: None,
    }
}

/// Put a task in `stage` directly, bypassing the stage machine.
pub(crate) fn force_stage(db: &Database, task: &FactoryTask, stage: TaskStage) -> FactoryTask {
    db.conn()
        .execute(
            "UPDATE factory_tasks SET stage = ?2 WHERE id = ?1",
            [task.id.as_str(), stage.as_str()],
        )
        .unwrap();
    db.get_factory_task(&task.id).unwrap().unwrap()
}

/// An empty live-session snapshot taken now, with no spawns in progress.
pub(crate) fn no_live_sessions() -> crate::factory::runs::LiveSessions {
    crate::factory::runs::LiveSessions {
        session_ids: Default::default(),
        captured_at: chrono::Utc::now(),
        spawning_run_ids: Default::default(),
    }
}

pub(crate) fn new_factory(lead: &str) -> NewFactory {
    NewFactory {
        repository_id: "r1".into(),
        lead_workspace_id: lead.into(),
        lead_session_id: None,
        name: "Factory".into(),
        goal: "Ship".into(),
        recipe: recipe(),
        permissions: FactoryPermissions::default(),
        max_workers: 2,
        budget_usd: None,
        delivery_mode: None,
        integration_branch: None,
    }
}

/// An in-memory DB with [`seed`] and an active factory led by `lead`.
pub(crate) fn db_with_factory() -> (Database, Factory) {
    let db = Database::open_in_memory().unwrap();
    seed(&db);
    let f = create_factory(&db, new_factory("lead")).unwrap();
    (db, f)
}

/// A file-backed DB (for tests that need several connections) with
/// [`seed`] and a factory. Keep the returned dir alive.
pub(crate) fn file_db_with_factory() -> (tempfile::TempDir, PathBuf, Factory) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    seed(&db);
    let f = create_factory(&db, new_factory("lead")).unwrap();
    (dir, path, f)
}

pub(crate) fn open(path: &Path) -> Database {
    Database::open(path).unwrap()
}

pub(crate) fn add_task(db: &Database, factory: &Factory, title: &str) -> FactoryTask {
    add_task_with(db, factory, title, &[], &[])
}

pub(crate) fn add_task_with(
    db: &Database,
    factory: &Factory,
    title: &str,
    depends_on: &[&str],
    hot_files: &[&str],
) -> FactoryTask {
    create_task(
        db,
        NewTask {
            factory_id: factory.id.clone(),
            title: title.into(),
            depends_on: depends_on.iter().map(|s| s.to_string()).collect(),
            hot_files: hot_files.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        },
    )
    .unwrap()
}

pub(crate) fn plan(factory: &Factory, task: Option<&FactoryTask>, kind: RoleKind) -> PlanRun {
    PlanRun {
        factory_id: factory.id.clone(),
        task_id: task.map(|t| t.id.clone()),
        role_kind: kind,
        role_id: kind.as_str().into(),
        agent: Default::default(),
        permission: Some("full".into()),
        deadline_at: None,
        choice_reason: Some("test".into()),
        parent_run_id: None,
        case_insensitive_paths: false,
    }
}

pub(crate) fn plan_ok(
    db: &Database,
    factory: &Factory,
    task: Option<&FactoryTask>,
    kind: RoleKind,
) -> crate::model::FactoryRun {
    plan_run(db, plan(factory, task, kind)).unwrap()
}

pub(crate) fn usage(message_id: &str, session: &str, cost: Option<f64>) -> TurnUsage {
    TurnUsage {
        message_id: message_id.into(),
        chat_session_id: session.into(),
        workspace_id: "w1".into(),
        repository_id: Some("r1".into()),
        backend_id: None,
        backend_kind: None,
        harness: None,
        model: None,
        effort: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        subagent_tokens: None,
        cost_usd: cost,
        cost_source: None,
        duration_ms: None,
        created_at: chrono::Utc::now().to_rfc3339(),
    }
}

pub(crate) fn count(db: &Database, table: &str) -> i64 {
    db.conn()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
