//! What the app sends by itself is saved so that a factory's lead is not
//! told it is the owner's (#1377, D101).

use claudette::db::Database;
use claudette::factory::setup::source_chat_section;
use claudette::remote_access::{CallerContext, Role, scope::Scope};
use serde_json::json;

use super::{persist_user_send, prepare_user_send};
use crate::commands::factory::orchestrator::{as_ipc_caller, as_remote_caller, not_the_owner};
use crate::ipc::tests::{make_repo, make_workspace};

struct Chat {
    db: Database,
    session: String,
}

impl Chat {
    fn new() -> Self {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r")).unwrap();
        db.insert_workspace(&make_workspace("w", "r")).unwrap();
        let session = db.create_chat_session("w").unwrap().id;
        db.rename_chat_session(&session, "Audit").unwrap();
        Self { db, session }
    }

    /// The part of a send that saves the user's message.
    async fn save(&self, text: &str, task: Option<&str>) {
        let task = task.map(String::from);
        let send = prepare_user_send("w", &self.session, None, text, None, task).unwrap();
        persist_user_send(&self.db, &send).unwrap();
    }

    fn section(&self) -> String {
        source_chat_section(&self.db, &self.session).unwrap()
    }
}

fn paired(role: Role) -> CallerContext {
    CallerContext::paired_session("s", "phone", role)
}

/// The owner's own sends are quoted, from the app, a terminal and their
/// paired phone, with the chat's title.
#[tokio::test]
async fn the_owners_own_messages_are_still_quoted() {
    let c = Chat::new();
    c.save("typed here", None).await;
    as_ipc_caller(&json!({}), c.save("from my terminal", None)).await;
    as_remote_caller(&paired(Role::Owner), c.save("from my phone", None)).await;
    let section = c.section();
    for text in ["typed here", "from my terminal", "from my phone"] {
        assert!(
            section.contains(&format!("**Owner:** {text}")),
            "{text}: {section}"
        );
    }
    assert!(section.contains("Audit"), "{section}");
    assert!(!section.contains("left out"), "{section}");
}

/// Each way the app sends by itself, in the scope that path runs in.
#[tokio::test]
async fn no_message_the_app_sent_is_quoted_as_the_owners() {
    // A review note, a Monitor event and a factory brief run in the same
    // scope as a routine, without a task.
    for (path, task) in [("routine", Some("task-1")), ("app", None)] {
        let c = Chat::new();
        c.save("Mine.", None).await;
        not_the_owner(c.save("THEIRS", task)).await;
        check(path, &c.section());
    }
    let c = Chat::new();
    c.save("Mine.", None).await;
    let from_an_agent = json!({ "caller_session_id": "agent" });
    as_ipc_caller(&from_an_agent, c.save("THEIRS", None)).await;
    check("an agent's shell", &c.section());
}

/// The prompt of an agent-team tab goes over IPC, as an agent's: a chat that
/// another person writes in can start a teammate.
#[tokio::test]
async fn a_teammates_prompt_is_not_quoted_as_the_owners() {
    for parent in [Some("parent"), None] {
        let c = Chat::new();
        c.save("Mine.", None).await;
        let params = json!({ "session_id": c.session, "content": "THEIRS" });
        let params = crate::claude_teammate_bridge::from_an_agent(params, parent);
        as_ipc_caller(&params, c.save("THEIRS", None)).await;
        check("agent team", &c.section());
    }
}

/// What the UI sends by itself (a CI auto-fix) says so with a parameter,
/// which a message the owner sent does not have.
#[tokio::test]
async fn what_the_ui_sends_by_itself_is_not_quoted_as_the_owners() {
    let c = Chat::new();
    for (text, app_sent) in [("Mine.", false), ("THEIRS", true)] {
        let mut send = prepare_user_send("w", &c.session, None, text, None, None).unwrap();
        assert!(!send.app_sent);
        send.app_sent = app_sent;
        persist_user_send(&c.db, &send).unwrap();
    }
    check("CI auto-fix", &c.section());
    // Both commands take it from their caller.
    let source = include_str!("../send.rs");
    let set = "prepared_user_send.app_sent = app_sent.unwrap_or(false);";
    assert_eq!(source.matches(set).count(), 2);
}

fn check(path: &str, section: &str) {
    assert!(section.contains("**Owner:** Mine."), "{path}: {section}");
    assert!(!section.contains("THEIRS"), "{path}: {section}");
    assert!(!section.contains("Audit"), "{path}: {section}");
}
