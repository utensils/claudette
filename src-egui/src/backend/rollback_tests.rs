//! Rollback against a throwaway git repository and SQLite database.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use claudette::model::{ChatMessage, Workspace, WorkspaceStatus};

use super::*;
use crate::backend::{Emitter, agent_runtime};

async fn git(dir: &Path, args: &[&str]) -> String {
    let out = claudette::process::command("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed in {dir:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn message(id: &str, role: ChatRole, content: &str) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        workspace_id: "w1".into(),
        chat_session_id: String::new(),
        role,
        content: content.into(),
        cost_usd: None,
        duration_ms: None,
        created_at: String::new(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
    }
}

fn checkpoint(
    id: &str,
    cs: &str,
    message_id: &str,
    turn: i32,
    commit: Option<&str>,
) -> ConversationCheckpoint {
    ConversationCheckpoint {
        id: id.into(),
        workspace_id: "w1".into(),
        chat_session_id: cs.into(),
        message_id: message_id.into(),
        commit_hash: commit.map(str::to_string),
        has_file_state: false,
        turn_index: turn,
        message_count: 0,
        created_at: String::new(),
    }
}

struct Fixture {
    _db_dir: tempfile::TempDir,
    repo_dir: tempfile::TempDir,
    db_path: std::path::PathBuf,
    cs: String,
    first_commit: String,
}

/// A repo with two commits, a workspace on it, and a chat session with two
/// turns (a checkpoint after each) and a prior agent session id.
async fn fixture() -> Fixture {
    let repo_dir = tempfile::tempdir().unwrap();
    let p = repo_dir.path();
    git(p, &["init", "-b", "main"]).await;
    git(p, &["config", "user.email", "test@test.com"]).await;
    git(p, &["config", "user.name", "Test"]).await;
    std::fs::write(p.join("a.txt"), "turn one\n").unwrap();
    git(p, &["add", "-A"]).await;
    git(p, &["commit", "-m", "one"]).await;
    let first_commit = git(p, &["rev-parse", "HEAD"]).await;
    std::fs::write(p.join("a.txt"), "turn two\n").unwrap();
    git(p, &["commit", "-am", "two"]).await;

    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&crate::state::tests_support::repository("r1"))
        .unwrap();
    db.insert_workspace(&Workspace {
        id: "w1".into(),
        repository_id: "r1".into(),
        name: "w1".into(),
        branch_name: "main".into(),
        worktree_path: Some(p.to_string_lossy().into_owned()),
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
    let cs = db.create_chat_session("w1").unwrap().id;
    for (id, role, text) in [
        ("m1", ChatRole::User, "first question"),
        ("m2", ChatRole::Assistant, "first answer"),
        ("m3", ChatRole::User, "second question"),
        ("m4", ChatRole::System, "agent stopped"),
        ("m5", ChatRole::Assistant, "second answer"),
    ] {
        let mut m = message(id, role, text);
        m.chat_session_id = cs.clone();
        db.insert_chat_message(&m).unwrap();
    }
    db.insert_checkpoint(&checkpoint("cp1", &cs, "m2", 0, Some(&first_commit)))
        .unwrap();
    db.insert_checkpoint(&checkpoint("cp2", &cs, "m5", 1, None))
        .unwrap();
    db.insert_agent_session("old-sid", "w1", "r1").unwrap();
    db.save_chat_session_state(&cs, "old-sid", 2).unwrap();
    Fixture {
        _db_dir: db_dir,
        repo_dir,
        db_path,
        cs,
        first_commit,
    }
}

fn worker(db_path: &Path) -> (Worker, std::sync::mpsc::Receiver<Event>) {
    let (emitter, rx) = Emitter::test_pair();
    (
        Worker {
            db_path: db_path.to_path_buf(),
            emitter,
            running: Arc::new(Mutex::new(HashMap::new())),
            runtime: Arc::new(agent_runtime::Runtime::default()),
        },
        rx,
    )
}

fn restored(rx: &std::sync::mpsc::Receiver<Event>) -> (Option<String>, bool) {
    rx.try_iter()
        .find_map(|e| match e {
            Event::CheckpointRestored {
                chat_session_id,
                ok,
                ..
            } => Some((chat_session_id, ok)),
            _ => None,
        })
        .expect("CheckpointRestored")
}

fn request(f: &Fixture, cp: &str, with_chat: bool) -> RestoreRequest {
    RestoreRequest {
        workspace_id: "w1".into(),
        worktree: f.repo_dir.path().to_string_lossy().into_owned(),
        checkpoint_id: cp.into(),
        chat_session_id: with_chat.then(|| f.cs.clone()),
    }
}

#[test]
fn owner_check_accepts_own_and_legacy_checkpoints() {
    assert!(check_owner(&checkpoint("c", "cs1", "m", 0, None), "cs1").is_ok());
    assert!(check_owner(&checkpoint("c", "", "m", 0, None), "cs2").is_ok());
    assert_eq!(
        check_owner(&checkpoint("c", "cs1", "m", 0, None), "cs2").unwrap_err(),
        "Checkpoint does not belong to this session"
    );
}

#[test]
fn checkpoint_list_scopes_to_the_session_plus_legacy_rows() {
    let list = vec![
        checkpoint("a", "cs1", "m", 0, None),
        checkpoint("b", "cs2", "m", 1, None),
        checkpoint("legacy", "", "m", 2, None),
    ];
    let ids = |v: Vec<ConversationCheckpoint>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(
        ids(scope_to_session(list.clone(), Some("cs1"))),
        ["a", "legacy"]
    );
    assert_eq!(ids(scope_to_session(list, None)), ["a", "b", "legacy"]);
}

#[tokio::test]
async fn restore_files_and_chat_truncates_and_starts_a_fresh_session() {
    let f = fixture().await;
    let (w, rx) = worker(&f.db_path);
    restore(&w, request(&f, "cp1", true)).await;
    assert_eq!(restored(&rx), (Some(f.cs.clone()), true));

    // Files are back at turn one.
    let a = std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap();
    assert_eq!(a, "turn one\n");
    assert_eq!(
        git(f.repo_dir.path(), &["rev-parse", "HEAD"]).await,
        f.first_commit
    );

    let db = Database::open(&f.db_path).unwrap();
    let ids: Vec<String> = db
        .list_chat_messages_for_session(&f.cs)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, ["m1", "m2"]);
    let cps: Vec<String> = db
        .list_checkpoints_for_session(&f.cs)
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(cps, ["cp1"]);
    let session = db.get_chat_session(&f.cs).unwrap().unwrap();
    assert_eq!(session.turn_count, 0);
    assert_ne!(session.session_id.as_deref(), Some("old-sid"));
    let end = db.get_agent_session_end("old-sid").unwrap().unwrap();
    assert_eq!(end.2.as_deref(), Some("rolled_back"));

    // The next turn carries what survived.
    let prelude = w.runtime.take_history_prelude(&f.cs).expect("prelude");
    assert!(prelude.contains("first question") && prelude.contains("first answer"));
    assert!(!prelude.contains("second question"));
}

#[tokio::test]
async fn restore_files_only_keeps_the_conversation() {
    let f = fixture().await;
    let (w, rx) = worker(&f.db_path);
    restore(&w, request(&f, "cp1", false)).await;
    assert_eq!(restored(&rx), (None, true));
    let a = std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap();
    assert_eq!(a, "turn one\n");
    let db = Database::open(&f.db_path).unwrap();
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 5);
    assert_eq!(db.list_checkpoints_for_session(&f.cs).unwrap().len(), 2);
    assert!(w.runtime.take_history_prelude(&f.cs).is_none());
}

#[tokio::test]
async fn a_failed_file_restore_leaves_the_chat_intact() {
    let f = fixture().await;
    let (w, rx) = worker(&f.db_path);
    // cp2 has neither a snapshot nor a commit.
    restore(&w, request(&f, "cp2", true)).await;
    assert_eq!(restored(&rx), (Some(f.cs.clone()), false));
    let db = Database::open(&f.db_path).unwrap();
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 5);
    let session = db.get_chat_session(&f.cs).unwrap().unwrap();
    assert_eq!(session.session_id.as_deref(), Some("old-sid"));
}

#[tokio::test]
async fn rollback_is_refused_while_the_session_runs() {
    let f = fixture().await;
    let (w, rx) = worker(&f.db_path);
    w.running.lock().unwrap().insert(f.cs.clone(), 42);
    restore(&w, request(&f, "cp1", true)).await;
    assert_eq!(restored(&rx), (Some(f.cs.clone()), false));
    let a = std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap();
    assert_eq!(a, "turn two\n", "files untouched");
}

#[tokio::test]
async fn rollback_refuses_another_sessions_checkpoint() {
    let f = fixture().await;
    let (w, rx) = worker(&f.db_path);
    let mut req = request(&f, "cp1", true);
    req.chat_session_id = Some("someone-else".into());
    restore(&w, req).await;
    assert!(!restored(&rx).1);
    let db = Database::open(&f.db_path).unwrap();
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 5);
}

#[test]
fn the_footer_distinguishes_fork_after_from_rollback_before_and_handles_paging() {
    use crate::chat_state::history::{History, Rollback};
    let mut history = History::default();
    let messages = [
        message("u", ChatRole::User, "first"),
        message("a", ChatRole::Assistant, "one"),
        message("v", ChatRole::User, "second"),
        message("b", ChatRole::Assistant, "two"),
        message("c", ChatRole::Assistant, "three"),
    ];
    let cp = vec![
        checkpoint("first", "cs", "a", 0, Some("same")),
        checkpoint("interim", "cs", "b", 1, None),
        checkpoint("last", "cs", "c", 2, Some("same")),
    ];
    history.page(&messages[2..], true, Some(cp));
    assert!(history.get("v").unwrap().rollback.is_none());
    assert_eq!(history.get("v").unwrap().fork.as_deref(), Some("last"));
    history.page(&messages, false, None);
    let u = history.get("u").unwrap();
    assert_eq!(u.fork.as_deref(), Some("first"));
    assert_eq!(
        u.rollback,
        Some(Rollback {
            checkpoint: None,
            files: true
        })
    );
    let v = history.get("v").unwrap();
    assert_eq!(v.fork.as_deref(), Some("last"));
    assert_eq!(
        v.rollback,
        Some(Rollback {
            checkpoint: Some("first".into()),
            files: false
        })
    );
    history.page(&messages[1..], true, None);
    assert!(history.get("u").is_none());
    assert_eq!(
        history
            .get("v")
            .unwrap()
            .rollback
            .as_ref()
            .unwrap()
            .checkpoint
            .as_deref(),
        Some("first")
    );
    history.page(&messages, false, Some(vec![]));
    assert_eq!(
        history.get("u").unwrap().rollback,
        Some(Rollback {
            checkpoint: None,
            files: false
        })
    );
    assert!(
        history.get("v").unwrap().fork.is_none() && history.get("v").unwrap().rollback.is_none()
    );
}

fn footer_request(f: &Fixture) -> turn::Request {
    turn::Request {
        workspace_id: "w1".into(),
        session_id: f.cs.clone(),
        prompt_id: "m3".into(),
        last_id: "m5".into(),
        checkpoint_id: Some("cp1".into()),
        restore_files: false,
    }
}

#[tokio::test]
async fn chat_only_footer_rollback_recovers_the_original_prompt_and_attachments() {
    use claudette::model::{Attachment, AttachmentOrigin};
    let f = fixture().await;
    let db = Database::open(&f.db_path).unwrap();
    for (id, origin) in [
        ("note", AttachmentOrigin::User),
        ("delivery", AttachmentOrigin::Agent),
    ] {
        db.insert_attachment(&Attachment {
            id: id.into(),
            message_id: "m3".into(),
            filename: format!("{id}.txt"),
            media_type: "text/plain".into(),
            data: b"bytes\n".to_vec(),
            width: None,
            height: None,
            size_bytes: 6,
            created_at: String::new(),
            origin,
            tool_use_id: None,
        })
        .unwrap();
    }
    let (w, _) = worker(&f.db_path);
    let draft = turn::run(&w, &footer_request(&f)).await.unwrap();
    assert_eq!(draft.text, "second question");
    assert_eq!(draft.files.len(), 1);
    assert_eq!(draft.files[0].filename, "note.txt");
    assert_eq!(draft.files[0].text.as_deref(), Some("bytes\n"));
    assert!(db.get_attachment("note").unwrap().is_none());
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 2);
    assert_eq!(db.list_checkpoints_for_session(&f.cs).unwrap().len(), 1);
    assert_eq!(
        std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap(),
        "turn two\n"
    );
    let prelude = w.runtime.take_history_prelude(&f.cs).unwrap();
    assert!(prelude.contains("first answer") && !prelude.contains("second question"));
}

#[tokio::test]
async fn an_outdated_footer_or_mismatched_target_cannot_discard_new_turns() {
    let f = fixture().await;
    let (w, _) = worker(&f.db_path);
    let mut req = footer_request(&f);
    req.restore_files = true;
    req.last_id = "m2".into();
    assert!(
        turn::run(&w, &req)
            .await
            .unwrap_err()
            .contains("conversation changed")
    );
    req.last_id = "m5".into();
    req.checkpoint_id = None;
    assert!(turn::run(&w, &req).await.is_err());
    req.checkpoint_id = Some("cp2".into());
    assert!(turn::run(&w, &req).await.is_err());
    req.checkpoint_id = Some("cp1".into());
    let db = Database::open(&f.db_path).unwrap();
    let other = db.create_chat_session("w1").unwrap();
    w.running.lock().unwrap().insert(other.id.clone(), 42);
    assert!(turn::run(&w, &req).await.unwrap_err().contains("running"));
    w.running.lock().unwrap().remove(&other.id);
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 5);
    assert_eq!(
        std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap(),
        "turn two\n"
    );
    turn::run(&w, &req).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap(),
        "turn one\n"
    );
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 2);
}

#[tokio::test]
async fn first_prompt_resets_only_its_chat_and_restores_the_merge_base_only_when_requested() {
    for restore in [false, true] {
        let f = fixture().await;
        let (w, _) = worker(&f.db_path);
        let db = Database::open(&f.db_path).unwrap();
        let other = db.create_chat_session("w1").unwrap();
        let mut unrelated = message("other", ChatRole::User, "keep me");
        unrelated.chat_session_id = other.id.clone();
        db.insert_chat_message(&unrelated).unwrap();
        db.update_repository_base_branch("r1", Some("base"))
            .unwrap();
        git(f.repo_dir.path(), &["branch", "base", &f.first_commit]).await;
        let req = turn::Request {
            prompt_id: "m1".into(),
            checkpoint_id: None,
            restore_files: restore,
            ..footer_request(&f)
        };
        let draft = turn::run(&w, &req).await.unwrap();
        assert_eq!(draft.text, "first question");
        assert!(db.list_checkpoints_for_session(&f.cs).unwrap().is_empty());
        assert!(db.list_chat_messages_for_session(&f.cs).unwrap().is_empty());
        let session = db.get_chat_session(&f.cs).unwrap().unwrap();
        assert_eq!(session.session_id, None);
        assert_eq!(session.turn_count, 0);
        assert_eq!(
            db.list_chat_messages_for_session(&other.id).unwrap().len(),
            1
        );
        assert_eq!(
            std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap(),
            if restore { "turn one\n" } else { "turn two\n" }
        );
        assert!(w.runtime.take_history_prelude(&f.cs).is_none());
    }
}

#[tokio::test]
async fn restart_recovers_surviving_turns_but_a_deliberate_reset_does_not() {
    use crate::backend::chat_ops::continuation;
    let f = fixture().await;
    let (w, _) = worker(&f.db_path);
    turn::run(&w, &footer_request(&f)).await.unwrap();
    drop(w);
    let (w, _) = worker(&f.db_path);
    let db = Database::open(&f.db_path).unwrap();
    let chat = || db.get_chat_session(&f.cs).unwrap().unwrap();
    continuation::seed(&db, &w.runtime, &chat()).unwrap();
    let seed = w.runtime.take_history_prelude(&f.cs).unwrap();
    assert!(
        seed.contains("first question")
            && seed.contains("first answer")
            && !seed.contains("second question")
    );
    continuation::seed(&db, &w.runtime, &chat()).unwrap();
    crate::backend::turn::reset_session(&w, f.cs.clone())
        .await
        .unwrap();
    continuation::seed(&db, &w.runtime, &chat()).unwrap();
    assert!(w.runtime.take_history_prelude(&f.cs).is_none());
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 2);
}

#[tokio::test]
async fn slash_clear_checks_the_session_and_last_message_then_keeps_files_and_other_chats() {
    let f = fixture().await;
    let (w, _rx) = worker(&f.db_path);
    let db = Database::open(&f.db_path).unwrap();
    let other = db.create_chat_session("w1").unwrap().id;
    let mut m = message("other", ChatRole::User, "Keep me");
    m.chat_session_id = other.clone();
    db.insert_chat_message(&m).unwrap();
    let mut req = ClearRequest {
        workspace: "wrong".into(),
        session: f.cs.clone(),
        last_id: Some("m5".into()),
    };
    assert!(clear_conversation(&w, &req).await.is_err());
    req.workspace = "w1".into();
    w.runtime.reserve_turn("w1", &f.cs, 102).unwrap();
    assert!(clear_conversation(&w, &req).await.is_err());
    assert!(w.runtime.release_turn(&f.cs, 102));
    req.last_id = Some("m3".into());
    assert!(clear_conversation(&w, &req).await.is_err());
    assert_eq!(db.list_chat_messages_for_session(&f.cs).unwrap().len(), 5);
    req.last_id = Some("m5".into());
    w.runtime.reserve_turn("w1", &other, 107).unwrap();
    clear_conversation(&w, &req).await.unwrap();
    assert!(w.runtime.release_turn(&other, 107));
    assert!(db.list_chat_messages_for_session(&f.cs).unwrap().is_empty());
    assert!(db.get_checkpoint("cp1").unwrap().is_none());
    assert!(db.get_checkpoint("cp2").unwrap().is_none());
    assert_eq!(
        db.list_chat_messages_for_session(&other).unwrap()[0].content,
        "Keep me"
    );
    let session = db.get_chat_session(&f.cs).unwrap().unwrap();
    assert!(session.session_id.is_none());
    assert_eq!(session.turn_count, 0);
    assert_eq!(
        std::fs::read_to_string(f.repo_dir.path().join("a.txt")).unwrap(),
        "turn two\n"
    );
}

/// What the user allowed is a commit. The files of an earlier one, saved while
/// the workspace was untrusted, are not part of that.
#[tokio::test]
async fn a_checkpoint_from_before_the_permission_closes_the_gate_again() {
    use claudette::ops::code_trust::replace_with_untrusted;
    use claudette::ops::{NoopHooks, code_trust};
    let f = fixture().await;
    let wt = f.repo_dir.path();
    let path = wt.to_string_lossy().into_owned();
    let trust = || {
        let db = Database::open(&f.db_path).unwrap();
        let row = claudette::code_trust::for_workspace(&db, "w1");
        claudette::code_trust::effective(row, wt)
    };
    let (w, _rx) = worker(&f.db_path);
    let restore = async |id: &str| {
        let request = RestoreRequest {
            workspace_id: "w1".into(),
            worktree: path.clone(),
            checkpoint_id: id.into(),
            chat_session_id: None,
        };
        run(&w, &request).await.unwrap();
    };
    std::fs::write(wt.join("mise.toml"), "[env]\n").unwrap();
    claudette::snapshot::save_snapshot(&f.db_path, "w1", "cp2", &path, 50)
        .await
        .unwrap();
    std::fs::remove_file(wt.join("mise.toml")).unwrap();

    // No permission was ever needed here.
    restore("cp2").await;
    assert!(trust().is_trusted() && wt.join("mise.toml").exists());

    let mut db = Database::open(&f.db_path).unwrap();
    let sessions = WorkspaceSessions(&w);
    replace_with_untrusted(&mut db, &NoopHooks, &sessions, "w1", async { Ok(()) })
        .await
        .unwrap();
    std::fs::remove_file(wt.join("mise.toml")).unwrap();
    let head = code_trust::head(&mut db, "w1").await.unwrap();
    code_trust::allow(&mut db, &NoopHooks, "w1", &head)
        .await
        .unwrap();
    assert!(trust().is_trusted());
    restore("cp2").await;
    assert!(trust().is_untrusted() && wt.join("mise.toml").exists());

    // One from after it holds the code that was allowed.
    code_trust::allow(&mut db, &NoopHooks, "w1", &head)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    db.insert_checkpoint(&checkpoint("cp3", &f.cs, "m5", 2, Some(&head)))
        .unwrap();
    restore("cp3").await;
    assert!(trust().is_trusted());
}
