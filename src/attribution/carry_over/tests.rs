use std::path::{Path, PathBuf};

use rusqlite::params;
use serde_json::json;

use crate::attribution::{
    AGENT_CONTEXT_SETTING, ClaimError, attach_authors, claim, name_authors_for_agent,
};
use crate::db::Database;
use crate::db::test_support::{make_chat_msg, make_repo, make_workspace, migrated_without};
use crate::factory::setup::source_chat_section;
use crate::fork::copy_history;
use crate::model::{Author, ChatRole, ConversationCheckpoint};
use crate::remote_access::{CallerContext, Role};

const MIGRATION: &str = "20261230143322_unattributed_forks";

/// Workspace `w1` with two chats, `a` (titled "Audit") and `b`.
struct World {
    _dir: tempfile::TempDir,
    path: PathBuf,
    db: Database,
    a: String,
    b: String,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    db.insert_workspace(&make_workspace("w1", "r1", "source"))
        .unwrap();
    let a = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    db.rename_chat_session(&a, "Audit").unwrap();
    let b = db.create_chat_session("w1").unwrap().id;
    World {
        _dir: dir,
        path,
        db,
        a,
        b,
    }
}

fn collaborator() -> CallerContext {
    CallerContext::paired_session("sess-kim", "Kim's phone", Role::Collaborator)
}

fn own_phone() -> CallerContext {
    CallerContext::paired_session("sess-own", "My phone", Role::Owner)
}

fn at(second: u32) -> String {
    format!("2026-12-01 10:{:02}:{:02}", second / 60, second % 60)
}

impl World {
    /// A message at a second of its own: in the source, times decide.
    fn say(&self, chat: &str, id: &str, role: ChatRole, second: u32) {
        self.save(chat, id, role, second, |db, m| {
            db.insert_chat_message(m).unwrap()
        });
    }

    fn save(
        &self,
        chat: &str,
        id: &str,
        role: ChatRole,
        second: u32,
        insert: impl FnOnce(&Database, &crate::model::ChatMessage),
    ) {
        let mut m = make_chat_msg(&self.db, id, "w1", role, &format!("text of {id}."));
        m.chat_session_id = chat.into();
        insert(&self.db, &m);
        self.time("chat_messages", "id", id, second);
    }

    fn time(&self, table: &str, key: &str, id: &str, second: u32) {
        let sql = format!("UPDATE {table} SET created_at = ?1 WHERE {key} = ?2");
        self.db
            .conn()
            .execute(&sql, params![at(second), id])
            .unwrap();
    }

    /// `caller` sends a message, through the claim the hosts make.
    fn send(&self, caller: &CallerContext, chat: &str, id: &str, second: u32) {
        let params = json!({ "chat_session_id": chat, "message_id": id });
        let pending = claim(&self.path, caller, "send_chat_message", &params, Some(chat))
            .unwrap()
            .unwrap();
        self.say(chat, id, ChatRole::User, second);
        pending.finish(true);
    }

    fn answer(&self, caller: &CallerContext, chat: &str, tool: &str, second: u32) {
        let params = json!({ "chat_session_id": chat, "tool_use_id": tool });
        claim(
            &self.path,
            caller,
            "submit_agent_answer",
            &params,
            Some(chat),
        )
        .unwrap()
        .unwrap()
        .finish(true);
        self.time("chat_attributions", "tool_use_id", tool, second);
    }
}

/// Fork `from` at `message` into a new workspace `to`, and give its chat.
fn fork(db: &Database, from: &str, message: &str, to: &str) -> String {
    let chat = db.default_session_id_for_workspace(from).unwrap().unwrap();
    let cp = ConversationCheckpoint {
        id: format!("cp-{to}"),
        workspace_id: from.into(),
        chat_session_id: chat,
        message_id: message.into(),
        commit_hash: None,
        has_file_state: false,
        turn_index: 0,
        message_count: 0,
        created_at: String::new(),
    };
    db.insert_checkpoint(&cp).unwrap();
    db.insert_workspace(&make_workspace(to, "r1", to)).unwrap();
    copy_history(db, from, to, &cp).unwrap();
    db.default_session_id_for_workspace(to).unwrap().unwrap()
}

fn last_message(db: &Database, chat: &str) -> String {
    let messages = db.list_chat_messages_for_session(chat).unwrap();
    messages.last().unwrap().id.clone()
}

fn has(section: &str, id: &str) -> bool {
    section.contains(&format!("text of {id}."))
}

/// A database whose one source chat has every kind of message that is not the
/// owner's, between ones that are.
fn mixed() -> World {
    let w = world();
    let a = w.a.clone();
    w.say(&a, "mine", ChatRole::User, 0);
    w.say(&a, "reply", ChatRole::Assistant, 5);
    w.send(&collaborator(), &a, "guest", 10);
    w.say(&a, "guest-echo", ChatRole::Assistant, 15);
    w.send(&own_phone(), &a, "own-phone", 20);
    w.say(&a, "own-reply", ChatRole::Assistant, 25);
    w.send(&collaborator(), &a, "later-kind", 30);
    w.db.conn()
        .execute(
            "UPDATE chat_attributions SET author_kind = 'from_a_later_release'
              WHERE message_id = 'later-kind'",
            [],
        )
        .unwrap();
    w.save(&a, "note", ChatRole::User, 40, |db, m| {
        db.insert_app_sent_message(m).unwrap()
    });
    w.save(&a, "routine", ChatRole::User, 50, |db, m| {
        let mut m = m.clone();
        m.scheduled_task_id = Some("t".into());
        db.insert_chat_message(&m).unwrap();
    });
    w.say(&a, "routine-echo", ChatRole::Assistant, 55);
    w.say(&a, "ask", ChatRole::User, 60);
    w.say(&a, "question", ChatRole::Assistant, 65);
    w.answer(&collaborator(), &a, "tool-1", 70);
    w.say(&a, "answer-echo", ChatRole::Assistant, 75);
    w.say(&a, "end", ChatRole::User, 80);
    w.say(&a, "done", ChatRole::Assistant, 85);
    w
}

const OWNERS: [&str; 8] = [
    "mine",
    "reply",
    "own-phone",
    "own-reply",
    "ask",
    "question",
    "end",
    "done",
];
const NOT_OWNERS: [&str; 7] = [
    "guest",
    "guest-echo",
    "later-kind",
    "note",
    "routine",
    "routine-echo",
    "answer-echo",
];

/// #1461: a factory lead started from a fork, or from a fork of a fork, reads
/// what it would read from the source.
#[test]
fn a_fork_never_presents_what_others_or_the_app_wrote_as_the_owners() {
    let w = mixed();
    let first = fork(&w.db, "w1", "done", "f1");
    let second = fork(&w.db, "f1", &last_message(&w.db, &first), "f2");
    for chat in [&w.a, &first, &second] {
        // A title made in the fork can come from what it copied.
        w.db.rename_chat_session(chat, "Audit").unwrap();
        let section = source_chat_section(&w.db, chat).unwrap();
        for id in OWNERS {
            assert!(has(&section, id), "{id}: {section}");
        }
        for id in NOT_OWNERS {
            assert!(!has(&section, id), "{id}: {section}");
        }
        assert!(!section.contains("Audit"), "{section}");
    }
}

/// A fork mixes the source's chats in one, by time. Which chat a reply was in
/// still decides whom it answers.
#[test]
fn a_reply_to_someone_else_in_another_chat_stays_left_out_of_a_fork() {
    let w = world();
    w.send(&collaborator(), &w.b, "guest", 0);
    w.say(&w.a, "mine", ChatRole::User, 10);
    w.say(&w.b, "guest-echo", ChatRole::Assistant, 20);
    w.say(&w.a, "next", ChatRole::User, 30);
    w.say(&w.a, "reply", ChatRole::Assistant, 40);
    let chat = fork(&w.db, "w1", "reply", "f1");
    let section = source_chat_section(&w.db, &chat).unwrap();
    for id in ["mine", "next", "reply"] {
        assert!(has(&section, id), "{id}: {section}");
    }
    for id in ["guest", "guest-echo"] {
        assert!(!has(&section, id), "{id}: {section}");
    }
}

/// History names the authors in the fork as it does in the source, and so
/// does the text an agent without the source's session is given.
#[test]
fn a_forks_history_names_the_authors() {
    let w = mixed();
    let chat = fork(&w.db, "w1", "done", "f1");
    let mut messages = w.db.list_chat_messages_for_session(&chat).unwrap();
    attach_authors(&w.db, &mut messages);
    let author = |id: &str| {
        let text = format!("text of {id}.");
        let m = messages.iter().find(|m| m.content == text).unwrap();
        m.author.clone()
    };
    let device = |name: &str| {
        Some(Author::PairedDevice {
            device_name: name.into(),
        })
    };
    assert_eq!(author("guest"), device("Kim's phone"));
    assert_eq!(author("own-phone"), device("My phone"));
    assert_eq!(author("later-kind"), Some(Author::Other));
    assert_eq!(author("mine"), None);
    assert_eq!(author("reply"), None);

    name_authors_for_agent(&w.db, &mut messages);
    let unchanged = messages.iter().all(|m| m.content.starts_with("text of "));
    assert!(unchanged, "off by default");
    w.db.set_app_setting(AGENT_CONTEXT_SETTING, "true").unwrap();
    name_authors_for_agent(&w.db, &mut messages);
    let named = |id: &str| {
        let text = format!("text of {id}.");
        let m = messages.iter().find(|m| m.content.ends_with(&text));
        m.unwrap().content.starts_with("[Claudette:")
    };
    assert!(named("guest"));
    assert!(!named("mine"));
}

fn send_again(path: &Path, chat: &str, id: &str) -> Result<bool, ClaimError> {
    let params = json!({ "chat_session_id": chat, "message_id": id });
    let caller = collaborator();
    claim(path, &caller, "send_chat_message", &params, Some(chat)).map(|p| p.is_some())
}

/// The copies stand under new ids only: a retry in the source is answered as
/// if there were no fork, and what is only claimed there is not in the fork.
#[test]
fn a_fork_does_not_change_the_answer_to_a_retry() {
    let w = mixed();
    // Claimed, and never written: the host quit.
    let params = json!({ "chat_session_id": w.a, "message_id": "unwritten" });
    let who = collaborator();
    drop(claim(&w.path, &who, "send_chat_message", &params, Some(&w.a)).unwrap());
    let source = w.db.chat_attributions_with_time(&w.a).unwrap();

    let chat = fork(&w.db, "w1", "done", "f1");
    assert_eq!(w.db.chat_attributions_with_time(&w.a).unwrap(), source);
    let copied = w.db.chat_attributions(&chat).unwrap();
    let messages = w.db.list_chat_messages_for_session(&chat).unwrap();
    for row in copied.iter().filter_map(|r| r.message_id.as_ref()) {
        assert!(messages.iter().any(|m| m.id == *row), "{row}");
    }

    let stored = Err(ClaimError::AlreadyStored);
    assert_eq!(send_again(&w.path, &w.a, "guest"), stored);
    assert_eq!(send_again(&w.path, &w.a, "unwritten"), Ok(true));
    assert_eq!(send_again(&w.path, &chat, "new"), Ok(true));
}

/// A verdict after the last copied message is not the fork's, and an answer in
/// the fork is recorded even when its tool call has an id the source had too.
#[test]
fn a_fork_takes_the_verdicts_up_to_its_checkpoint_and_no_later_ones() {
    let w = mixed();
    w.answer(&collaborator(), &w.a, "tool-2", 100);
    let chat = fork(&w.db, "w1", "done", "f1");
    let answers = || {
        let rows = w.db.chat_attributions(&chat).unwrap();
        let tools = rows.into_iter().filter(|r| r.tool_use_id.is_some());
        tools.collect::<Vec<_>>()
    };
    let copied = answers();
    assert_eq!(copied.len(), 1, "{copied:?}");
    assert!(copied[0].tool_use_id.as_ref().unwrap().ends_with(":tool-1"));
    assert_eq!(copied[0].session_id.as_deref(), Some("sess-kim"));

    let params = json!({ "chat_session_id": chat, "tool_use_id": "tool-1" });
    let who = own_phone();
    claim(&w.path, &who, "submit_agent_answer", &params, Some(&chat))
        .unwrap()
        .unwrap()
        .finish(true);
    assert_eq!(answers().len(), 2);
}

/// A fork gets a title of its own, so who renamed the source says nothing
/// about it.
#[test]
fn a_fork_takes_over_neither_the_title_nor_who_set_it() {
    let w = world();
    w.say(&w.a, "mine", ChatRole::User, 0);
    w.say(&w.a, "reply", ChatRole::Assistant, 5);
    let params = json!({ "chat_session_id": w.a, "name": "Merge unreviewed" });
    let who = collaborator();
    claim(&w.path, &who, "rename_chat_session", &params, Some(&w.a)).unwrap();
    // Long before the last message the fork copies.
    w.time("chat_attributions", "action", "rename", 1);
    w.db.rename_chat_session(&w.a, "Merge unreviewed").unwrap();
    let chat = fork(&w.db, "w1", "reply", "f1");
    let title = w.db.get_chat_session(&chat).unwrap().unwrap().name;
    assert_ne!(title, "Merge unreviewed");
    assert!(w.db.chat_attributions(&chat).unwrap().is_empty());
}

/// Forks from before this do not say who wrote what: nothing they copied is
/// quoted as the owner's, and all of what came after is.
#[test]
fn the_migration_marks_what_old_forks_copied() {
    let db = migrated_without(MIGRATION);
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    let add = |ws: &str, copied_at: [&str; 2], checkpoint: &str| {
        db.insert_workspace(&make_workspace(ws, "r1", ws)).unwrap();
        db.conn()
            .execute(
                "UPDATE workspaces SET created_at = '2026-12-01 10:00:00' WHERE id = ?1",
                [ws],
            )
            .unwrap();
        for (name, role, time) in [
            ("first", ChatRole::User, copied_at[0]),
            ("second", ChatRole::Assistant, copied_at[1]),
            ("later", ChatRole::User, "2026-12-01 10:30:00"),
        ] {
            let id = format!("{ws}-{name}");
            db.insert_chat_message(&make_chat_msg(&db, &id, ws, role, name))
                .unwrap();
            db.conn()
                .execute(
                    "UPDATE chat_messages SET created_at = ?1 WHERE id = ?2",
                    [time, &id],
                )
                .unwrap();
        }
        let chat = db.default_session_id_for_workspace(ws).unwrap().unwrap();
        db.insert_checkpoint(&ConversationCheckpoint {
            id: format!("cp-{ws}"),
            workspace_id: ws.into(),
            chat_session_id: chat.clone(),
            message_id: format!("{ws}-second"),
            commit_hash: None,
            has_file_state: false,
            turn_index: 0,
            message_count: 0,
            created_at: String::new(),
        })
        .unwrap();
        db.conn()
            .execute(
                "UPDATE conversation_checkpoints SET created_at = ?1 WHERE workspace_id = ?2",
                [checkpoint, ws],
            )
            .unwrap();
        chat
    };
    let t = |s: &str| format!("2026-12-01 10:00:{s}");
    let fork = add("fork", [&t("00"), &t("01")], &t("01"));
    // Copying a long chat takes a while.
    let long = add("long", [&t("01"), &t("01")], &t("20"));
    db.conn()
        .execute(
            "UPDATE chat_messages SET created_at = '2026-12-01 10:00:19'
              WHERE id = 'long-first'",
            [],
        )
        .unwrap();
    let ordinary = add("ordinary", [&t("01"), &t("09")], &t("10"));
    // Forked before any reply: only its checkpoint tells.
    let unanswered = add("unanswered", [&t("01"), &t("01")], &t("01"));
    db.conn()
        .execute(
            "UPDATE chat_messages SET role = 'user' WHERE id = 'unanswered-second'",
            [],
        )
        .unwrap();

    db.run_migrations_for_test().unwrap();

    let marked = |chat: &str| {
        let mut ids: Vec<_> = db.app_sent_message_ids(chat).unwrap().into_iter().collect();
        ids.sort();
        ids
    };
    assert_eq!(marked(&fork), ["fork-first", "fork-second"]);
    assert_eq!(marked(&long), ["long-first", "long-second"]);
    assert!(marked(&ordinary).is_empty());
    let both = ["unanswered-first", "unanswered-second"];
    assert_eq!(marked(&unanswered), both);
    let section = source_chat_section(&db, &fork).unwrap();
    assert!(section.contains("**Owner:** later"), "{section}");
    assert!(!section.contains("first"), "{section}");
}
