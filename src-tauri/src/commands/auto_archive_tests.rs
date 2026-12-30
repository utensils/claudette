use claudette::db::NewChildRun;
use claudette::model::ChildRunStatus;
use claudette::scm::auto_archive::AutoArchiveVerdict;
use claudette::scm::types::{PrState, PullRequest};
use serde_json::json;

use super::*;
use crate::commands::chat::session::tests as session_tests;
use crate::commands::review_workspace::tests::system_event;
use crate::commands::workflow::turn::begin_turn;
use crate::state::AgentSessionState;
use crate::window_work::tests::queued;

struct Fixture {
    state: AppState,
    workspace: String,
    chat: String,
    _dir: tempfile::TempDir,
}

impl Fixture {
    /// Turns are kept for the whole process, so every workspace has its own id.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let db = Database::open(&path).unwrap();
        db.insert_repository(&session_tests::make_repo("r"))
            .unwrap();
        let workspace = uuid::Uuid::new_v4().to_string();
        db.insert_workspace(&session_tests::make_workspace(&workspace, "r"))
            .unwrap();
        let chat = db.create_chat_session(&workspace).unwrap().id;
        let plugins = claudette::plugin_runtime::PluginRegistry::discover(dir.path());
        Self {
            state: AppState::new(path, dir.path().join("worktrees"), plugins),
            workspace,
            chat,
            _dir: dir,
        }
    }

    async fn agent(&self, set: impl FnOnce(&mut AgentSessionState)) {
        let mut session = crate::ipc::tests::fresh_agent_state("sid", None);
        session.workspace_id = self.workspace.clone();
        set(&mut session);
        let mut agents = self.state.agents.write().await;
        agents.insert(self.chat.clone(), session);
    }

    /// Why the workspace may not be archived now.
    async fn waits(&self) -> Option<String> {
        let mut waiting = Waiting::default();
        waiting.wait(&self.workspace, 1);
        let ready = ready(&self.state, &mut waiting).await;
        let claimed = claim(&self.state, &self.workspace).await;
        // Both ask the same.
        assert_eq!(ready.is_empty(), claimed.is_err());
        claimed.err().map(|e| e.to_string())
    }
}

/// An idle agent, with its process kept for the next message, is no reason to
/// wait. Everything it can be in the middle of is.
#[tokio::test]
async fn a_merged_workspace_is_kept_while_something_works_in_it() {
    let f = Fixture::new();
    assert_eq!(f.waits().await, None);
    f.agent(|_| ()).await;
    assert_eq!(f.waits().await, None);

    type Set = fn(&mut AgentSessionState);
    let request = |s: &mut AgentSessionState| {
        let plan = crate::state::PendingPermission {
            child_owned: false,
            request_id: "r".into(),
            tool_name: "ExitPlanMode".into(),
            original_input: json!({}),
        };
        s.pending_permissions.insert("t".into(), plan);
    };
    let works: [(&str, Set); 5] = [
        ("at work", |s| s.active_pid = Some(1)),
        ("at work", |s| {
            s.running_background_tasks.insert("t".into());
        }),
        ("at work", |s| s.background_wake_active = true),
        ("question", |s| s.needs_attention = true),
        // Its owner has looked at it, and not answered.
        ("approval", request),
    ];
    for (why, set) in works {
        f.agent(set).await;
        let waits = f.waits().await.unwrap_or_default();
        assert!(waits.contains(why), "{why}: {waits:?}");
        f.agent(|_| ()).await;
        assert_eq!(f.waits().await, None, "{why}");
    }

    // A sub-agent that outlived its turn.
    let observe = crate::commands::review_workspace::observe_process;
    observe(&f.chat, 1, &system_event("task_started", "c", None));
    assert!(f.waits().await.unwrap().contains("at work"));
    observe(
        &f.chat,
        1,
        &system_event("task_notification", "c", Some("completed")),
    );
    assert_eq!(f.waits().await, None);

    // Another workspace's agent is none of its business.
    f.agent(|s| {
        s.workspace_id = "another".into();
        s.active_pid = Some(1);
    })
    .await;
    assert_eq!(f.waits().await, None);

    f.state
        .window_work
        .report(queued(&[&f.workspace]), Instant::now());
    assert!(f.waits().await.unwrap().contains("queued"));
}

#[tokio::test]
async fn an_agent_started_by_another_one_keeps_the_workspace() {
    let f = Fixture::new();
    let db = Database::open(&f.state.db_path).unwrap();
    let run = |id, observer, pid| {
        db.insert_child_run(&NewChildRun {
            id,
            session_id: &f.chat,
            observer_id: observer,
            name: None,
            command: "codex exec",
            harness: None,
            pid,
            log_path: "/tmp/log",
        })
        .unwrap();
    };
    let own = f.state.child_auth.instance_id();
    run("gone", own, i32::MAX as u32);
    run("gone earlier", "earlier", i32::MAX as u32);
    assert_eq!(f.waits().await, None);
    let finish = |id, observer| {
        db.finish_child_run(&f.chat, id, observer, ChildRunStatus::Completed, Some(0))
            .unwrap();
    };
    run("live", own, std::process::id());
    assert!(f.waits().await.unwrap().contains("started"));
    finish("live", own);
    assert_eq!(f.waits().await, None);
    // The app ended without its agents, and its next start gives them up.
    run("old", "earlier", std::process::id());
    assert!(f.waits().await.unwrap().contains("started"));
    db.mark_child_run_lost("old").unwrap().unwrap();
    assert!(f.waits().await.unwrap().contains("started"));
    finish("old", "earlier");
    assert_eq!(f.waits().await, None);
}

/// What can't be read may be work.
#[tokio::test]
async fn a_database_that_cannot_be_read_keeps_the_workspace() {
    let mut f = Fixture::new();
    f.state.db_path = f._dir.path().to_path_buf();
    assert!(f.waits().await.unwrap().contains("could not tell"));
}

/// The race with somebody who sends a message at the same moment.
#[tokio::test]
async fn a_send_begins_before_the_archive_or_not_at_all() {
    let f = Fixture::new();
    let begun = begin_turn(&f.state, &f.chat).await.unwrap();
    assert_eq!(
        claim(&f.state, &f.workspace).await.unwrap_err(),
        InUse::TurnStarting
    );
    drop(begun);
    let closing = claim(&f.state, &f.workspace).await.unwrap();
    let refused = begin_turn(&f.state, &f.chat).await.err().unwrap();
    assert!(refused.contains("being archived"), "{refused}");
    drop(closing);
    assert!(begin_turn(&f.state, &f.chat).await.is_ok());
}

#[tokio::test]
async fn the_removal_runs_once_and_only_when_nothing_works() {
    let f = Fixture::new();
    let calls = std::cell::Cell::new(0);
    let archive = || {
        archive_when_idle(&f.state, &f.workspace, || async {
            calls.set(calls.get() + 1);
            let refused = begin_turn(&f.state, &f.chat).await.err().unwrap();
            assert!(refused.contains("being archived"), "{refused}");
        })
    };
    f.agent(|s| s.active_pid = Some(1)).await;
    assert!(matches!(archive().await, Outcome::Waits(_)));
    f.agent(|_| ()).await;
    let begun = begin_turn(&f.state, &f.chat).await.unwrap();
    assert!(matches!(archive().await, Outcome::Waits(_)));
    drop(begun);
    assert_eq!(calls.get(), 0);

    assert!(matches!(archive().await, Outcome::Settled));
    assert_eq!(calls.get(), 1);
    // The removal left the workspace as it was, so it can be used again.
    assert!(begin_turn(&f.state, &f.chat).await.is_ok());
}

/// One that was archived by hand meanwhile is not archived again when it is
/// restored.
#[tokio::test]
async fn a_wait_ends_with_its_workspace() {
    let f = Fixture::new();
    let merged = PullRequest {
        number: 1,
        state: PrState::Merged,
        ..Default::default()
    };
    let mut waiting = Waiting::default();
    waiting.wait(&f.workspace, 1);
    let verdict = |waiting: &mut Waiting| {
        waiting.evaluate(
            &f.workspace,
            Some(&merged),
            false,
            "2026-08-07 17:06:00",
            None,
        )
    };
    assert_eq!(ready(&f.state, &mut waiting).await.len(), 1);
    assert_eq!(verdict(&mut waiting), AutoArchiveVerdict::Archive);
    let db = Database::open(&f.state.db_path).unwrap();
    db.update_workspace_status(&f.workspace, &WorkspaceStatus::Archived, None)
        .unwrap();
    assert!(ready(&f.state, &mut waiting).await.is_empty());
    assert_eq!(verdict(&mut waiting), AutoArchiveVerdict::Unverifiable);
}
