use super::*;
use crate::backend::Emitter;
use crate::state::tests_support::{repository, workspace};
use claudette::agent::background::{BackgroundTaskBinding, BashStart};

#[tokio::test]
async fn newer_jobs_survive_foreground_results_stale_notifications_and_session_teardown() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("app.db");
    let db = claudette::db::Database::open(&db_path).unwrap();
    let ws = uuid::Uuid::new_v4().to_string();
    db.insert_repository(&repository("r")).unwrap();
    db.insert_workspace(&workspace(&ws)).unwrap();
    let (emitter, events) = Emitter::test_pair();
    let w = Worker {
        db_path,
        emitter,
        running: Default::default(),
        runtime: Default::default(),
    };
    let saved = || {
        db.get_agent_shell_terminal_tab_by_workspace(&ws)
            .unwrap()
            .unwrap()
    };
    let start = |tool: &str, background: bool| Change::Start {
        tool: tool.into(),
        bash: BashStart {
            command: Some(format!("echo {tool}")),
            run_in_background: background,
        },
    };
    let bind = |tool: &str, task: &str| Change::Bound {
        tool: tool.into(),
        binding: BackgroundTaskBinding {
            task_id: task.into(),
            output_path: "ignored".into(),
        },
    };
    let done = |task: &str| Change::Done {
        task: task.into(),
        tool: None,
        status: "completed".into(),
        summary: Some("ok".into()),
    };
    apply(&w, &ws, "a", 1, start("tool1", true)).await;
    apply(&w, &ws, "a", 1, bind("tool1", "one")).await;
    let first = saved();
    assert_eq!(first.agent_task_id.as_deref(), Some("one"));
    apply(&w, &ws, "b", 2, start("tool2", true)).await;
    apply(&w, &ws, "b", 2, bind("tool2", "two")).await;
    apply(&w, &ws, "a", 1, start("tool3", false)).await;
    apply(
        &w,
        &ws,
        "a",
        1,
        Change::Result {
            tool: "tool3".into(),
            text: "foreground".into(),
            error: false,
        },
    )
    .await;
    apply(&w, &ws, "b", 99, done("two")).await;
    apply(&w, &ws, "a", 1, done("two")).await;
    assert_eq!(saved().id, first.id);
    assert_eq!(saved().agent_chat_session_id.as_deref(), Some("b"));
    assert_eq!(saved().agent_task_id.as_deref(), Some("two"));
    assert_eq!(saved().output_path, first.output_path);
    assert!(w.runtime.shell_tasks.running("b", 2).await);
    apply(&w, &ws, "b", 2, done("two")).await;
    assert!(!w.runtime.shell_tasks.running("b", 2).await);
    assert_eq!(saved().agent_task_id.as_deref(), Some("one"));
    assert_eq!(saved().task_status.as_deref(), Some("running"));
    apply(&w, &ws, "a", 1, Change::Exit).await;
    assert_eq!(saved().task_status.as_deref(), Some("stopped"));
    assert!(w.runtime.shell_tasks.active.lock().await.is_empty());
    let emitted: Vec<_> = events
        .try_iter()
        .filter_map(|e| match e {
            Event::BackgroundTask(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(emitted.len(), 6);
    assert_eq!(emitted[1].kind, Kind::Bound);
    assert_eq!(emitted[5].kind, Kind::Status);
    let path = transcript::path(&ws).unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .ends_with("$ echo tool3\r\nforeground\r\n")
    );
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn agents_that_cannot_be_stopped_are_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let (emitter, events) = Emitter::test_pair();
    let w = Worker {
        db_path: dir.path().join("app.db"),
        emitter,
        running: Default::default(),
        runtime: Default::default(),
    };
    stop_agents(&w, "cs".into(), vec!["a".into(), "b".into()]).await;
    let toasts: Vec<String> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|e| match e {
            Event::Toast { message, .. } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(
        toasts,
        ["Couldn't stop 2 agents: Agent session is not running"]
    );
}

/// Its chat may not be opened again for hours, and another window must be able
/// to review the pull request again.
#[cfg(unix)]
#[tokio::test]
async fn an_agent_that_exits_between_turns_lets_go_of_the_worktree() {
    use claudette::agent::PersistentSession;
    use claudette::code_trust::in_use::in_use_blocking;
    let f = crate::backend::turn::test_live::Fixture::new();
    let chat = f.workspace("w");
    let mut child = claudette::process::std_command("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let (session, _stdin, output) = PersistentSession::new_in_memory_for_test(child.id());
    let session = AgentSession::from_claude_code(session);
    let held = std::sync::Arc::new(in_use_blocking(&f.w.db_path, f.dir.path()).unwrap());
    let progress = crate::backend::turn::progress::Store::default();
    // The chat keeps this for as long as it lists the process.
    let _listed = watch(
        &f.w,
        &session,
        "w",
        &chat,
        Default::default(),
        crate::backend::subagents::Observer::new(&f.w, &session, &chat, "r", 1, progress),
        UntilExit::new(held, child.id()),
    );
    let locks = std::fs::read_dir(f.dir.path().join("worktree-locks")).unwrap();
    let lock = locks.map(|e| e.unwrap().path()).next().unwrap();
    let lock = std::fs::File::open(lock).unwrap();
    assert!(lock.try_lock().is_err());
    child.kill().unwrap();
    child.wait().unwrap();
    output.send(AgentEvent::ProcessExited(Some(0))).unwrap();
    for _ in 0..200 {
        if lock.try_lock().is_ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("still held");
}
