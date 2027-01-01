use std::sync::Arc;

use super::*;
use crate::db::Database;
use crate::factory::approval::{TaskApproval, task_approval};
use crate::factory::journal::{add_owner_action, complete_owner_action_by};
use crate::factory::orchestration::{format_wake_message, pending_wake};
use crate::factory::owner_review::request_task_changes_by;
use crate::factory::state::{NewTask, create_task_by_owner};
use crate::factory::test_support::*;
use crate::model::TaskStage;
use crate::remote_access::{Role, scope::Scope};

fn over_the_relay(own_account: bool) -> CallerContext {
    CallerContext::relay_session(
        "s",
        "laptop",
        Role::Owner,
        Arc::new(Scope::Machine),
        "dev",
        "acct",
    )
    .with_account_identity("FP-1", Some("Kim".into()), own_account)
}

/// The lead's one wake line after `by` approved a task with a note.
fn line_after_approval(by: Option<&DecidedBy>) -> String {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "T");
    force_stage(&db, &t, TaskStage::InReview);
    crate::factory::state::move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve T").unwrap();
    let done = complete_owner_action_by(&db, &f.id, ask.id, "ship it", by).unwrap();
    let stored = done.data.unwrap().get(KEY).cloned();
    assert_eq!(stored, by.map(|by| serde_json::json!(by)));
    // Whoever holds the Owner role may approve.
    let approval = task_approval(&db, &f.id, &t.id).unwrap();
    assert_eq!(approval, TaskApproval::Approved);
    wake_line(&db, &f.id)
}

fn wake_line(db: &Database, factory_id: &str) -> String {
    let message = format_wake_message(&pending_wake(db, factory_id).unwrap().unwrap());
    let line = message.lines().find(|l| l.starts_with("- "));
    line.unwrap_or_else(|| panic!("no line: {message}")).into()
}

/// The lead is told "Owner" only for the machine's owner (D101).
#[test]
fn another_accounts_owner_is_never_quoted_as_the_owner() {
    let own = [
        None,
        Some(CallerContext::paired_session("p", "phone", Role::Owner)),
        Some(over_the_relay(true)),
    ];
    for caller in own {
        let by = caller.as_ref().map(DecidedBy::from_caller);
        let line = line_after_approval(by.as_ref());
        assert_eq!(line, "- Owner approved T: ship it", "{caller:?}");
    }
    let theirs = DecidedBy::from_caller(&over_the_relay(false));
    assert_eq!(
        line_after_approval(Some(&theirs)),
        "- Someone with the Owner role, not the owner, approved T: ship it"
    );
    let Author::Relay {
        account_fingerprint,
        ..
    } = theirs.author
    else {
        panic!("{theirs:?}");
    };
    assert_eq!(account_fingerprint, "FP-1");
}

/// A change request and an added task name the same person, in the wake line
/// and in the log.
#[test]
fn a_change_request_and_an_added_task_from_another_account_say_so() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "T");
    force_stage(&db, &t, TaskStage::InReview);
    crate::factory::state::move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    let theirs = DecidedBy::from_caller(&over_the_relay(false));
    let who = "Someone with the Owner role, not the owner,";
    let change = request_task_changes_by(&db, &f.id, &t.id, "add tests", Some(&theirs)).unwrap();
    assert_eq!(change.body, format!("{who} requested changes: add tests"));
    let new = NewTask {
        factory_id: f.id.clone(),
        title: "More".into(),
        ..Default::default()
    };
    let more = create_task_by_owner(&db, new, Some(&theirs)).unwrap().id;
    let message = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    for line in [
        format!("- {who} requested changes on T: add tests\n"),
        format!("- {who} added task {more} to the backlog: More\n"),
    ] {
        assert!(message.contains(&line), "{message}");
    }
    assert!(!message.contains("- Owner "), "{message}");
}

/// The board's snapshot is where the lead reads the whole note, and all it
/// has after a context reset: it says when the note is not the owner's. So
/// do the overview and the task's story, which the board shows.
#[test]
fn the_snapshot_says_when_a_change_request_is_not_the_owners() {
    let own = [
        None,
        Some(DecidedBy::from_caller(&over_the_relay(true))),
        Some(DecidedBy::from_caller(&CallerContext::paired_session(
            "p",
            "phone",
            Role::Owner,
        ))),
    ];
    let theirs = DecidedBy::from_caller(&over_the_relay(false));
    let cases = own.iter().map(|by| (by.as_ref(), false));
    for (by, someone_else) in cases.chain([(Some(&theirs), true)]) {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "T");
        force_stage(&db, &t, TaskStage::InReview);
        crate::factory::state::move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
        add_owner_action(&db, &f.id, Some(&t.id), "approve T").unwrap();
        request_task_changes_by(&db, &f.id, &t.id, "add tests", by).unwrap();

        let key = "changes_requested_by_someone_else";
        let flag = someone_else.then_some(true);
        let status = crate::factory::status::factory_status(&db, &f.id).unwrap();
        let status = serde_json::json!(status);
        let cards = status["stages"].as_array().unwrap().iter();
        let card = cards
            .flat_map(|c| c["tasks"].as_array().unwrap())
            .find(|c| c["id"] == t.id.as_str())
            .unwrap();
        assert_eq!(card["changes_requested"], "add tests");
        assert_eq!(card.get(key).and_then(Value::as_bool), flag, "{by:?}");

        let now = chrono::Utc::now();
        let overview = crate::factory::overview::factory_overview(&db, &f.id, now, now).unwrap();
        let row = serde_json::json!(overview.finished[0]);
        assert_eq!(row["changes_requested"], true);
        assert_eq!(row.get(key).and_then(Value::as_bool), flag, "{by:?}");

        let story = crate::factory::overview::task_story(&db, &t.id, now).unwrap();
        let story = serde_json::json!(story.entries);
        for (kind, key) in [
            ("change_request", "by_someone_else"),
            ("owner_action", "done_by_someone_else"),
        ] {
            let mut entries = story.as_array().unwrap().iter();
            let entry = entries.find(|e| e["kind"] == kind).unwrap();
            assert_eq!(entry.get(key).and_then(Value::as_bool), flag, "{entry}");
        }
    }
}

/// A round starts without the flag of the one before it, and the owner's
/// newer note replaces another person's.
#[test]
fn the_flag_follows_the_newest_change_request() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "T");
    force_stage(&db, &t, TaskStage::InReview);
    crate::factory::state::move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    let theirs = DecidedBy::from_caller(&over_the_relay(false));
    for (note, by, someone_else) in [("a", Some(&theirs), true), ("b", None, false)] {
        request_task_changes_by(&db, &f.id, &t.id, note, by).unwrap();
        let round = crate::factory::approval::round_states(&db, &f.id)
            .unwrap()
            .remove(&t.id)
            .unwrap();
        assert_eq!(round.change_request.as_ref().unwrap().1, note);
        assert_eq!(round.change_request_by_someone_else, someone_else);
    }
}

/// The same words from another person are their own request: the owner's is
/// never left marked as someone else's. From the same person they are a
/// double click, whichever device of the owner's it comes from.
#[test]
fn the_same_note_from_another_person_is_a_new_request() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "T");
    force_stage(&db, &t, TaskStage::InReview);
    crate::factory::state::move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    let theirs = DecidedBy::from_caller(&over_the_relay(false));
    let phone = DecidedBy::from_caller(&over_the_relay(true));
    let ask = |by: Option<&DecidedBy>| {
        let event = request_task_changes_by(&db, &f.id, &t.id, "add tests", by).unwrap();
        (event.id, is_the_owners(&event))
    };
    let kims = ask(Some(&theirs));
    assert!(!kims.1);
    assert_eq!(ask(Some(&theirs)), kims);
    let owners = ask(None);
    assert!(owners.0 > kims.0 && owners.1, "{owners:?}");
    assert_eq!(ask(Some(&phone)), owners);
    assert!(ask(Some(&theirs)).0 > owners.0);
}

/// An answer from before authors were stored is the local user's; a record
/// a later release wrote differently is not taken for the owner's.
#[test]
fn an_event_without_an_author_is_the_owners_and_an_unreadable_one_is_not() {
    let (db, f) = db_with_factory();
    let event = |data: Value| {
        let kind = crate::model::FactoryEventKind::OwnerActionDone;
        db.insert_factory_event(&f.id, None, None, kind, "ok", Some(&data))
            .unwrap()
    };
    assert!(is_the_owners(&event(serde_json::json!({"action_id": 1}))));
    for odd in [
        serde_json::json!({"action_id": 1, KEY: "someone"}),
        serde_json::json!({"action_id": 1, KEY: {"author": {"kind": "agent"}}}),
        serde_json::json!({"action_id": 1, KEY: null}),
    ] {
        assert!(!is_the_owners(&event(odd.clone())), "{odd}");
    }
}
