use std::sync::atomic::AtomicBool;

use super::*;

const PAUSE: Duration = Duration::from_millis(5);

/// A chat whose agent process is a number, and whose sends are written down.
#[derive(Clone)]
struct Fake(Arc<Inner>);

struct Inner {
    turn: Mutex<Turn>,
    process: Mutex<Option<Process>>,
    checks: AtomicU64,
    sent: Mutex<Vec<String>>,
    given_up: Mutex<Vec<String>>,
    /// Messages whose sender may not prompt the chat any more.
    refused: Mutex<Vec<&'static str>>,
    /// The check of the sender fails.
    unchecked: AtomicBool,
    /// Runs during the next check of a sender.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    send_fails: bool,
    /// Set: a send says that it began, and waits to be told to go on.
    hold: Option<(tokio::sync::Notify, tokio::sync::Notify)>,
}

impl Chat for Fake {
    fn turn(&self) -> Turn {
        self.0.checks.fetch_add(1, Ordering::SeqCst);
        self.0.turn.lock().unwrap().clone()
    }

    fn process(&self, _: &AgentSessionState) -> Option<Process> {
        *self.0.process.lock().unwrap()
    }

    fn may_send(&self, message: &QueuedMessage) -> QueuedPrompt {
        if let Some(meanwhile) = self.0.meanwhile.lock().unwrap().take() {
            meanwhile();
        }
        if self.0.unchecked.load(Ordering::SeqCst) {
            return QueuedPrompt::Unchecked("the sender is unknown".into());
        }
        match self.0.refused.lock().unwrap().contains(&&*message.content) {
            true => QueuedPrompt::Refused("a factory has it".into()),
            false => QueuedPrompt::Allowed,
        }
    }

    async fn send(&self, message: QueuedMessage) -> Result<(), String> {
        self.0.sent.lock().unwrap().push(message.content);
        if let Some((began, go_on)) = &self.0.hold {
            began.notify_one();
            go_on.notified().await;
        }
        if self.0.send_fails {
            return Err("the process is dead".into());
        }
        Ok(())
    }

    fn give_up(&self, messages: &[QueuedMessage], why: &str) {
        let mut given_up = self.0.given_up.lock().unwrap();
        given_up.extend(messages.iter().map(|m| format!("{}: {why}", m.content)));
    }
}

impl Fake {
    fn set(&self, turn: Turn) {
        *self.0.turn.lock().unwrap() = turn;
    }

    fn sent(&self) -> Vec<String> {
        self.0.sent.lock().unwrap().clone()
    }

    fn given_up(&self) -> Vec<String> {
        self.0.given_up.lock().unwrap().clone()
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    state: Arc<ServerState>,
    fake: Fake,
}

fn message(content: &str) -> QueuedMessage {
    QueuedMessage {
        content: content.into(),
        message_id: None,
        mentioned_files: Vec::new(),
    }
}

/// A session with these messages queued, and its turn still running.
async fn fx(turn: Turn, queued: &[&str], send_fails: bool) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let state = ServerState::new(dir.path().join("claudette.db"), dir.path().join("w"));
    let session = AgentSessionState {
        workspace_id: "w".into(),
        session_id: "cli".into(),
        turn_count: 1,
        active_pid: Some(7),
        custom_instructions: None,
        session_resolved_env: Default::default(),
        persistent_session: None,
        pending_permissions: Default::default(),
        pending_message_queue: queued.iter().map(|q| message(q)).collect(),
        queue_ticket: None,
        spawn_signature: String::new(),
        session_allowed_tools: Vec::new(),
        session_plan_mode: false,
        session_exited_plan: false,
    };
    state.agents.write().await.insert("s".into(), session);
    let fake = Fake(Arc::new(Inner {
        turn: Mutex::new(turn),
        process: Mutex::new(Some(1)),
        checks: AtomicU64::new(0),
        sent: Mutex::default(),
        given_up: Mutex::default(),
        refused: Mutex::default(),
        unchecked: AtomicBool::new(false),
        meanwhile: Mutex::default(),
        send_fails,
        hold: None,
    }));
    Fx {
        _dir: dir,
        state: Arc::new(state),
        fake,
    }
}

impl Fx {
    async fn session<T>(&self, change: impl FnOnce(&mut AgentSessionState) -> T) -> T {
        change(self.state.agents.write().await.get_mut("s").unwrap())
    }

    /// The turn ends, and its bridge sends what is queued.
    async fn end_turn(&self) {
        let Some(ticket) = self.session(turn_ended).await else {
            return;
        };
        let queue = Queue {
            state: Arc::clone(&self.state),
            chat_session_id: "s".into(),
            ticket: Ticket {
                process: *self.fake.0.process.lock().unwrap(),
                ..ticket
            },
            chat: self.fake.clone(),
        };
        queue.start(PAUSE).await;
    }

    /// Long enough for a few more looks.
    async fn looks(&self) {
        let before = self.fake.0.checks.load(Ordering::SeqCst);
        let more = async {
            while self.fake.0.checks.load(Ordering::SeqCst) < before + 3 {
                tokio::time::sleep(PAUSE).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), more)
            .await
            .expect("it looks again");
    }

    async fn until(&self, what: impl Fn(&Fake) -> bool) {
        let there = async {
            while !what(&self.fake) {
                tokio::time::sleep(PAUSE).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), there)
            .await
            .expect("in time");
    }

    async fn settled(&self) {
        tokio::time::sleep(PAUSE * 10).await;
    }

    async fn queued(&self) -> usize {
        self.session(|s| s.pending_message_queue.len()).await
    }
}

#[tokio::test]
async fn without_a_bot_the_next_message_goes_out_at_once() {
    let f = fx(Turn::Free, &["one", "two"], false).await;
    f.end_turn().await;
    assert_eq!(f.fake.sent(), ["one"], "one for each turn");
    f.end_turn().await;
    assert_eq!(f.fake.sent(), ["one", "two"]);
    f.end_turn().await;
    assert_eq!(f.fake.sent().len(), 2);
}

/// The chat became a factory's while these waited: the ones that may not go
/// there any more are told, and the next one goes out in their place.
#[tokio::test]
async fn a_message_whose_sender_may_not_prompt_any_more_is_not_sent() {
    let f = fx(Turn::Busy, &["one", "two", "three", "four"], false).await;
    f.end_turn().await;
    *f.fake.0.refused.lock().unwrap() = vec!["one", "two", "four"];
    f.fake.set(Turn::Free);
    f.until(|fake| !fake.sent().is_empty()).await;
    assert_eq!(f.fake.sent(), ["three"]);
    let told = ["one: a factory has it", "two: a factory has it"];
    assert_eq!(f.fake.given_up(), told);
    assert_eq!(
        (f.session(|s| s.turn_count).await, f.queued().await),
        (2, 1)
    );
    // Only refused ones are left: the session works on nothing.
    f.session(|s| s.active_pid = Some(7)).await;
    f.end_turn().await;
    assert_eq!(f.fake.given_up().len(), 3);
    assert_eq!(f.session(|s| (s.turn_count, s.active_pid)).await, (2, None));
}

/// Rows for the chat "s", in a workspace whose directory is `worktree`.
fn rows(f: &Fx, worktree: &std::path::Path) {
    claudette::db::Database::open(&f.state.db_path).unwrap();
    let conn = rusqlite::Connection::open(&f.state.db_path).unwrap();
    conn.execute_batch(
        "INSERT INTO repositories (id, path, name) VALUES ('r', '/r', 'r');
         INSERT INTO workspaces (id, repository_id, name, branch_name)
           VALUES ('w', 'r', 'w', 'b');
         INSERT INTO chat_sessions (id, workspace_id, name) VALUES ('s', 'w', 's');",
    )
    .unwrap();
    conn.execute(
        "UPDATE workspaces SET worktree_path = ?1",
        [worktree.to_string_lossy()],
    )
    .unwrap();
}

/// A steer: a repeat of one is refused as long as its claim is there.
fn steer(f: &Fx, id: &str) -> Result<claudette::attribution::Pending, String> {
    use claudette::remote_access::{CallerContext, Role};
    let phone = CallerContext::paired_session("pairing", "Phone", Role::Collaborator);
    let params = serde_json::json!({"chat_session_id": "s", "message_id": id});
    let method = "steer_queued_chat_message";
    claudette::attribution::claim(&f.state.db_path, &phone, method, &params, Some("s"))
        .map(|pending| pending.unwrap())
        .map_err(|e| e.to_string())
}

/// Queue messages that were claimed.
async fn fill(f: &Fx, ids: &[&str]) {
    for id in ids {
        steer(f, id).unwrap().finish(true);
        assert!(steer(f, id).is_err());
        let queued = QueuedMessage {
            message_id: Some((*id).into()),
            ..message(id)
        };
        f.session(|s| s.pending_message_queue.push_back(queued))
            .await;
    }
}

/// What the chat was told about messages that were not sent.
fn told(events: &mut tokio::sync::broadcast::Receiver<serde_json::Value>) -> Vec<String> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|e| e["event"] == "chat-system-message")
        .map(|e| e["payload"]["content"].as_str().unwrap().to_string())
        .collect()
}

/// Every way to give up on a queued message lets its sender use the id again,
/// and none does while a repeat of theirs runs or for a stored message.
#[tokio::test]
async fn a_message_given_up_on_frees_its_id() {
    let f = fx(Turn::Free, &[], true).await;
    rows(&f, &f._dir.path().join("gone"));
    let queued = |id: &str| QueuedMessage {
        message_id: Some(id.into()),
        ..message(id)
    };
    let free = |ids: &[&str]| ids.iter().all(|id| steer(&f, id).is_ok());

    // Its sender may not prompt the chat any more.
    fill(&f, &["refused"]).await;
    f.fake.0.refused.lock().unwrap().push("refused");
    f.end_turn().await;
    assert!(free(&["refused"]));
    // A stop.
    fill(&f, &["stopped"]).await;
    crate::handler::dispatch(
        &f.state,
        "stop_agent",
        serde_json::json!({"chat_session_id": "s"}),
    )
    .await
    .unwrap();
    assert!(free(&["stopped"]));
    // The send failed, and with it the rest of the queue.
    fill(&f, &["failed", "rest"]).await;
    f.end_turn().await;
    assert_eq!(f.fake.sent(), ["failed"]);
    assert!(free(&["failed"]));
    assert!(free(&["rest"]));
    // Another process, seen by the one that waits.
    fill(&f, &["waited"]).await;
    f.fake.set(Turn::Busy);
    f.end_turn().await;
    *f.fake.0.process.lock().unwrap() = Some(2);
    f.until(|fake| fake.given_up().len() == 4).await;
    assert!(free(&["waited"]));
    // A repeat that runs now keeps its claim, and so does a stored message.
    let running = steer(&f, "running").unwrap();
    release(&f.state, &[queued("running")]);
    running.finish(true);
    assert!(steer(&f, "running").is_err());
    fill(&f, &["stored"]).await;
    let db = claudette::db::Database::open(&f.state.db_path).unwrap();
    rusqlite::Connection::open(&f.state.db_path)
        .unwrap()
        .execute(
            "INSERT INTO chat_messages (id, workspace_id, chat_session_id, role, content)
               VALUES ('stored', 'w', 's', 'user', 'stored')",
            [],
        )
        .unwrap();
    f.session(|s| take_all(&f.state, s)).await;
    let authors = db.message_attributions(&["stored"]).unwrap();
    assert!(authors.contains_key("stored"), "it keeps its author");
    // A new environment.
    fill(&f, &["env"]).await;
    f.session(|s| crate::handler::reset_for_new_env(&f.state, "s", s))
        .await;
    assert!(free(&["env"]));
    // The process ended.
    fill(&f, &["ended"]).await;
    process_ended(&f.state, "s").await;
    assert!(free(&["ended"]));
    // Its process could not be used.
    let mut next = fx(Turn::Free, &[], false)
        .await
        .state
        .agents
        .write()
        .await
        .remove("s");
    f.state
        .agents
        .write()
        .await
        .insert("s".into(), next.take().unwrap());
    fill(&f, &["dropped"]).await;
    drop_session(&f.state, &mut *f.state.agents.write().await, "s", None);
    assert!(free(&["dropped"]));
}

/// Whoever drops the whole session deals with its queue, during a turn and
/// while the messages wait for a bot: the ids are free again, and where the chat
/// stays it names the messages, once.
#[tokio::test]
async fn a_dropped_session_frees_and_names_its_queue() {
    for (method, named) in [
        ("reset_agent_session", true),
        ("archive_chat_session", false),
        ("archive_workspace", false),
    ] {
        for waiting in [false, true] {
            let f = fx(Turn::Busy, &[], false).await;
            rows(&f, &f._dir.path().join("gone"));
            // No process of ours has this id.
            f.session(|s| s.active_pid = None).await;
            fill(&f, &["one", "two"]).await;
            if waiting {
                f.end_turn().await;
            }
            let mut events = f.state.events.subscribe();
            let params = serde_json::json!({"chat_session_id": "s", "workspace_id": "w"});
            // Archiving may fail on this repository, after it stopped the agents.
            let _ = crate::handler::dispatch(&f.state, method, params).await;
            assert!(!f.state.agents.read().await.contains_key("s"), "{method}");
            f.settled().await;
            let told = told(&mut events);
            assert_eq!(told.len(), if named { 2 } else { 0 }, "{method}: {told:?}");
            assert_eq!(f.fake.given_up(), [""; 0], "{method}: not twice");
            assert!(f.state.sending.told().is_empty(), "{method}");
            if named {
                assert!(told[0].contains("was reset") && told[1].ends_with("two"));
            }
            let claims = claudette::db::Database::open(&f.state.db_path)
                .unwrap()
                .message_attributions(&["one", "two"])
                .unwrap();
            assert!(claims.is_empty(), "{method}");
        }
    }
}

/// A send that finds no usable agent drops the session, with what was queued
/// during the turn.
#[tokio::test]
async fn a_send_without_an_agent_frees_and_names_the_queue() {
    for (starts, why) in [
        (true, "the agent could not be started"),
        (false, "the agent process ended"),
    ] {
        let f = fx(Turn::Free, &[], false).await;
        // No agent can start here.
        rows(&f, &f._dir.path().join("gone"));
        fill(&f, &["one"]).await;
        if !starts {
            // Nobody reads what this process is told.
            let (process, stdin, _agent) =
                claudette::agent::PersistentSession::new_in_memory_for_test(4300);
            drop(stdin);
            f.session(|s| {
                s.persistent_session = Some(Arc::new(process));
                s.spawn_signature = crate::handler::spawn_signature(
                    "full",
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &[],
                ) + "|";
            })
            .await;
        }
        let mut events = f.state.events.subscribe();
        let params = serde_json::json!({
            "chat_session_id": "s", "content": "hi", "permission_level": "full",
        });
        crate::handler::dispatch(&f.state, "send_chat_message", params)
            .await
            .unwrap_err();
        let told = told(&mut events);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains(why) && told[0].ends_with("one"),
            "{told:?}"
        );
        assert!(steer(&f, "one").is_ok(), "{why}");
    }
}

/// A message sent while the next one is checked goes behind the queue, and
/// nothing marks its turn as over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_sent_during_the_check_waits_its_turn() {
    let f = fx(Turn::Free, &[], false).await;
    rows(&f, f._dir.path());
    f.session(|s| s.pending_message_queue.push_back(message("refused")))
        .await;
    *f.fake.0.refused.lock().unwrap() = vec!["refused"];
    let state = Arc::clone(&f.state);
    let handle = tokio::runtime::Handle::current();
    *f.fake.0.meanwhile.lock().unwrap() = Some(Box::new(move || {
        let params = serde_json::json!({"chat_session_id": "s", "content": "direct"});
        let sent = crate::handler::dispatch(&state, "send_chat_message", params);
        let sent = tokio::task::block_in_place(|| handle.block_on(sent));
        assert_eq!(sent, Ok(serde_json::Value::Null));
    }));
    f.end_turn().await;
    assert_eq!(f.fake.given_up(), ["refused: a factory has it"]);
    assert_eq!(f.fake.sent(), ["direct"]);
    assert_eq!(
        (f.session(|s| s.turn_count).await, f.queued().await),
        (2, 0)
    );
}

/// A stop during the check: what was checked is gone, and what came after it is
/// checked for itself.
#[tokio::test]
async fn a_queue_that_changed_during_the_check_is_checked_again() {
    let f = fx(Turn::Free, &["stopped"], false).await;
    *f.fake.0.refused.lock().unwrap() = vec!["later"];
    let state = Arc::clone(&f.state);
    *f.fake.0.meanwhile.lock().unwrap() = Some(Box::new(move || {
        let mut agents = state.agents.try_write().unwrap();
        let queue = &mut agents.get_mut("s").unwrap().pending_message_queue;
        queue.clear();
        queue.push_back(message("later"));
    }));
    f.end_turn().await;
    assert_eq!(f.fake.sent(), [""; 0]);
    assert_eq!(f.fake.given_up(), ["later: a factory has it"]);
}

/// A database that cannot be read for a moment costs no message, and lets none
/// through either.
#[tokio::test]
async fn a_sender_that_cannot_be_checked_waits_for_a_while() {
    let f = fx(Turn::Free, &["one", "two"], false).await;
    f.fake.0.unchecked.store(true, Ordering::SeqCst);
    f.end_turn().await;
    f.looks().await;
    assert_eq!(f.fake.sent(), [""; 0]);
    assert_eq!((f.fake.given_up().len(), f.queued().await), (0, 2));
    f.fake.0.unchecked.store(false, Ordering::SeqCst);
    f.until(|fake| !fake.sent().is_empty()).await;
    assert_eq!(f.fake.sent(), ["one"]);
    // Not for ever.
    f.fake.0.unchecked.store(true, Ordering::SeqCst);
    f.end_turn().await;
    f.until(|fake| !fake.given_up().is_empty()).await;
    assert_eq!(f.fake.given_up(), ["two: the sender is unknown"]);
    assert_eq!(f.fake.sent(), ["one"]);
}

#[tokio::test]
async fn messages_wait_for_a_bot_and_keep_their_order() {
    let f = fx(Turn::Busy, &["one", "two"], false).await;
    f.end_turn().await;
    f.looks().await;
    assert_eq!((f.fake.sent().len(), f.queued().await), (0, 2));
    f.session(|s| s.pending_message_queue.push_back(message("three")))
        .await;
    f.fake.set(Turn::Free);
    f.until(|fake| fake.sent().len() == 1).await;
    f.end_turn().await;
    f.end_turn().await;
    assert_eq!(f.fake.sent(), ["one", "two", "three"]);
    assert_eq!(f.fake.given_up(), [""; 0]);
}

/// A bot may take hours, a broken database may not.
#[tokio::test]
async fn a_database_that_cannot_be_read_counts_as_a_bot_for_a_while() {
    let unknown = || Turn::Unknown("database is locked".into());
    let f = fx(unknown(), &["one", "two"], false).await;
    f.end_turn().await;
    f.looks().await;
    assert_eq!(f.fake.sent(), [""; 0]);
    // A look that works starts the count again.
    f.fake.set(Turn::Busy);
    f.looks().await;
    f.fake.set(unknown());
    f.until(|fake| !fake.given_up().is_empty()).await;
    let checks = f.fake.0.checks.load(Ordering::SeqCst);
    assert!(checks >= u64::from(FAILED_CHECKS), "{checks}");
    let given_up = f.fake.given_up();
    assert_eq!(given_up.len(), 2);
    assert!(given_up[0].starts_with("one: ") && given_up[0].contains("database is locked"));
    assert_eq!((f.fake.sent().len(), f.queued().await), (0, 0));
}

#[tokio::test]
async fn a_stop_ends_the_wait() {
    let f = fx(Turn::Busy, &["one"], false).await;
    f.end_turn().await;
    // As `handle_stop_agent` does.
    f.session(|s| s.pending_message_queue.clear()).await;
    *f.fake.0.process.lock().unwrap() = None;
    f.fake.set(Turn::Free);
    f.settled().await;
    assert_eq!(f.fake.sent(), [""; 0]);
    // A message queued now would not join the wait that ended.
    let later = |s: &mut AgentSessionState| {
        s.pending_message_queue.push_back(message("later"));
        waits(s)
    };
    assert!(!f.session(later).await);
}

#[tokio::test]
async fn a_message_is_not_sent_into_another_process_and_the_client_hears_of_it() {
    // The process was replaced.
    let f = fx(Turn::Busy, &["one"], false).await;
    f.end_turn().await;
    *f.fake.0.process.lock().unwrap() = Some(2);
    f.fake.set(Turn::Free);
    f.until(|fake| !fake.given_up().is_empty()).await;
    assert_eq!(f.fake.given_up(), ["one: the agent session ended"]);
    // The whole session is gone, and its queue with it.
    let f = fx(Turn::Busy, &["one"], false).await;
    f.end_turn().await;
    f.state.agents.write().await.remove("s");
    f.until(|fake| !fake.given_up().is_empty()).await;
    assert_eq!(f.fake.given_up(), ["one: the agent session ended"]);
    assert_eq!(f.fake.sent(), [""; 0]);
}

#[tokio::test]
async fn a_turn_that_begins_meanwhile_sends_the_queue_when_it_ends() {
    let f = fx(Turn::Busy, &["one"], false).await;
    f.end_turn().await;
    f.session(|s| s.active_pid = Some(8)).await;
    f.fake.set(Turn::Free);
    f.settled().await;
    assert_eq!((f.fake.sent().len(), f.queued().await), (0, 1));
    // Nobody holds the ticket any more, so nothing may join the queue.
    assert!(!f.session(|s| waits(s)).await);
    f.end_turn().await;
    assert_eq!(f.fake.sent(), ["one"]);
}

/// Two turn ends, each with a queue to send: one message goes out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_waits_never_send_twice() {
    for _ in 0..20 {
        let f = fx(Turn::Busy, &["one", "two"], false).await;
        f.end_turn().await;
        f.end_turn().await;
        f.fake.set(Turn::Free);
        f.until(|fake| !fake.sent().is_empty()).await;
        f.settled().await;
        assert_eq!(f.fake.sent(), ["one"]);
        assert_eq!(f.queued().await, 1);
    }
}

#[tokio::test]
async fn a_send_that_fails_is_told_and_frees_the_session() {
    let f = fx(Turn::Free, &["one", "two"], true).await;
    f.end_turn().await;
    let told = ["one: the process is dead", "two: the process is dead"];
    assert_eq!(f.fake.given_up(), told);
    assert_eq!(f.session(|s| s.active_pid).await, None);
    assert_eq!(f.queued().await, 0);
}

#[tokio::test]
async fn a_message_given_up_on_is_shown_in_the_chat() {
    let f = fx(Turn::Free, &[], false).await;
    let mut events = f.state.events.subscribe();
    let chat = ServerChat {
        state: Arc::clone(&f.state),
        chat_session_id: "s".into(),
        workspace_id: "w".into(),
    };
    chat.give_up(&[message("my words")], "because");
    let event = events.try_recv().unwrap();
    assert_eq!(event["event"], "chat-system-message");
    assert_eq!(event["payload"]["chat_session_id"], "s");
    let content = event["payload"]["content"].as_str().unwrap();
    assert!(content.contains("because") && content.contains("my words"));
}

#[test]
fn a_database_that_cannot_be_opened_is_no_free_workspace() {
    let dir = tempfile::tempdir().unwrap();
    // A directory is no database file.
    let state = ServerState::new(dir.path().to_path_buf(), dir.path().join("w"));
    assert!(matches!(turn_of(&state, "s"), Turn::Unknown(_)));
    // Nor does a message go out whose sender cannot be checked.
    let chat = ServerChat {
        state: Arc::new(state),
        chat_session_id: "s".into(),
        workspace_id: "w".into(),
    };
    let unchecked = chat.may_send(&message("one"));
    assert!(matches!(unchecked, QueuedPrompt::Unchecked(_)));
}

/// A new environment starts a new conversation, and what was queued for the old
/// one is told rather than dropped.
#[tokio::test]
async fn a_reset_names_the_messages_that_wait() {
    let f = fx(Turn::Busy, &["one", "two"], false).await;
    f.end_turn().await;
    let mut events = f.state.events.subscribe();
    f.session(|s| crate::handler::reset_for_new_env(&f.state, "s", s))
        .await;
    for words in ["one", "two"] {
        let event = events.try_recv().unwrap();
        assert_eq!(event["event"], "chat-system-message");
        let content = event["payload"]["content"].as_str().unwrap();
        assert!(content.ends_with(words) && content.contains("environment changed"));
    }
    f.fake.set(Turn::Free);
    f.settled().await;
    assert_eq!((f.fake.sent().len(), f.queued().await), (0, 0));
    assert_eq!(f.fake.given_up(), [""; 0], "told once");
}

/// Through the bridge of the turn, as the process ends in the middle of it.
#[tokio::test]
async fn a_process_that_ends_during_a_turn_names_what_was_queued() {
    let f = fx(Turn::Free, &["one", "two"], false).await;
    let mut events = f.state.events.subscribe();
    let (agent, event_rx) = tokio::sync::mpsc::channel(1);
    let turn = claudette::agent::TurnHandle { event_rx, pid: 7 };
    let context = crate::handler::TurnBridgeContext {
        workspace_id: "w".into(),
        chat_session_id: "s".into(),
        worktree_path: String::new(),
        user_msg_id: "m".into(),
    };
    crate::handler::spawn_turn_event_bridge(Arc::clone(&f.state), context, turn);
    let exited = claudette::agent::AgentEvent::ProcessExited(Some(1));
    agent.send(exited).await.unwrap();
    drop(agent);
    let mut told = Vec::new();
    while told.len() < 2 {
        let next = tokio::time::timeout(Duration::from_secs(20), events.recv());
        let event = next.await.expect("told").unwrap();
        if event["event"] == "chat-system-message" {
            told.push(event["payload"]["content"].as_str().unwrap().to_string());
        }
    }
    assert!(
        told[0].ends_with("one") && told[1].ends_with("two"),
        "{told:?}"
    );
    assert!(told[0].contains("process ended"));
    assert!(!f.state.agents.read().await.contains_key("s"));
}

/// The wait names them, also one that came after its last look, and once.
#[tokio::test]
async fn a_process_that_ends_while_messages_wait_leaves_them_to_the_wait() {
    let f = fx(Turn::Busy, &["one"], false).await;
    f.end_turn().await;
    let mut events = f.state.events.subscribe();
    f.session(|s| s.pending_message_queue.push_back(message("two")))
        .await;
    *f.fake.0.process.lock().unwrap() = None;
    process_ended(&f.state, "s").await;
    f.until(|fake| !fake.given_up().is_empty()).await;
    f.settled().await;
    let told = [
        "one: the agent session ended",
        "two: the agent session ended",
    ];
    assert_eq!(f.fake.given_up(), told);
    assert!(events.try_recv().is_err(), "not named twice");
}

/// Between the queue and the database a message is in neither, and a client
/// that got no reply may send it again just then.
#[tokio::test]
async fn a_retry_of_a_message_on_its_way_out_of_the_queue_is_not_sent() {
    use claudette::db::Database;
    use claudette::model::{AgentStatus, CodeTrust, Repository, Workspace, WorkspaceStatus};

    for send_fails in [false, true] {
        let f = fx(Turn::Free, &[], false).await;
        let db = Database::open(&f.state.db_path).unwrap();
        db.insert_repository(&Repository {
            id: "r".into(),
            path: "/tmp/r".into(),
            name: "r".into(),
            path_slug: "r".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        db.insert_workspace(&Workspace {
            id: "w".into(),
            repository_id: "r".into(),
            name: "w".into(),
            branch_name: "b".into(),
            // No agent can start here.
            worktree_path: Some(f._dir.path().join("gone").to_string_lossy().into()),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: CodeTrust::Trusted,
        })
        .unwrap();
        let chat = db.default_session_id_for_workspace("w").unwrap().unwrap();
        let mut session = f.state.agents.write().await.remove("s").unwrap();
        session.pending_message_queue.push_back(QueuedMessage {
            message_id: Some("m1".into()),
            ..message("hi")
        });
        let ticket = turn_ended(&mut session).unwrap();
        f.state.agents.write().await.insert(chat.clone(), session);

        let fake = Fake(Arc::new(Inner {
            turn: Mutex::new(Turn::Free),
            process: Mutex::new(Some(1)),
            checks: AtomicU64::new(0),
            sent: Mutex::default(),
            given_up: Mutex::default(),
            refused: Mutex::default(),
            unchecked: AtomicBool::new(false),
            meanwhile: Mutex::default(),
            send_fails,
            hold: Some(Default::default()),
        }));
        let queue = Queue {
            state: Arc::clone(&f.state),
            chat_session_id: chat.clone(),
            ticket: Ticket {
                process: Some(1),
                ..ticket
            },
            chat: fake.clone(),
        };
        let sending = tokio::spawn(queue.start(PAUSE));
        let (began, go_on) = fake.0.hold.as_ref().unwrap();
        began.notified().await;

        let retry = || {
            let params = serde_json::json!({
                "chat_session_id": chat, "message_id": "m1", "content": "hi",
            });
            crate::handler::dispatch(&f.state, "send_chat_message", params)
        };
        assert_eq!(retry().await, Ok(serde_json::Value::Null));
        assert_eq!(db.chat_session_of_message("m1").unwrap(), None);

        go_on.notify_one();
        sending.await.unwrap();
        assert_eq!(fake.sent(), ["hi"]);
        // The fake stored nothing, so the id is free again: this one is sent.
        let _ = retry().await;
        assert_eq!(db.chat_session_of_message("m1").unwrap(), Some(chat));
    }
}
