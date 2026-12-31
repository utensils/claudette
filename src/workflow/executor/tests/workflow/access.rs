//! A step's access limits its bots, and never gives them more.

use std::collections::BTreeMap;

use super::super::super::access::{ReadOnlyWriter, in_step, read_only_writers};
use super::*;
use crate::workflow::format::Access;

/// One step, with one bot in it.
fn one(bot: &str, access: &str) -> Workflow {
    workflow(
        "ask",
        json!({
            "ask": {"type": "agents", "stage": "in_flight", "use": [bot], "access": access,
                    "report": "text", "on": {"answered": "done"}},
            "done": {"type": "end", "stage": "done"},
        }),
    )
}

fn bots(name: &str, permission: BotPermission) -> Bots {
    Bots::from([(name.into(), copy(name, AnswerFormat::Text, permission))])
}

#[test]
fn a_step_never_gives_a_bot_more_than_it_has() {
    use BotPermission::{Full, Readonly, Review, Standard};
    for (own, read) in [
        (Readonly, Readonly),
        (Review, Review),
        (Standard, Readonly),
        (Full, Review),
    ] {
        assert_eq!(in_step(Access::Read, own), read);
        assert_eq!(in_step(Access::Write, own), own);
        assert!(!read.edits_files() && read <= own);
    }
}

#[tokio::test]
async fn a_bot_that_edits_files_only_reads_in_a_step_that_reads() {
    for (own, level) in [
        (BotPermission::Standard, "readonly"),
        (BotPermission::Full, "review"),
    ] {
        let f = Fixture::with_git();
        let run = f.start(&one("coder", "read"), &bots("coder", own)).await;
        let agent = f.agent(&run);
        let (to, prompt, spec) = f.last_send();
        assert_eq!(spec.permission, level, "what it is sent with");
        // The ceiling of whatever else is sent into its chat.
        let ceiling = session_bot(&f.db(), &to).unwrap().unwrap();
        assert_eq!(ceiling.as_level(), level);
        assert_eq!(ceiling.cap(Some("full")), level);
        assert!(prompt.contains("You have read-only access"), "{prompt}");
        assert!(!prompt.contains("You may change files"));

        // It has no turn, so a chat may work beside it.
        let live = f.host.live_sessions();
        let editor = f.executor.turns().editor(&f.path, "w1", live).await;
        assert_eq!(editor.unwrap(), None);
        let begun = f.executor.turns();
        let live = f.host.live_sessions();
        drop(begun.begin(&f.path, &f.chat, live).await.unwrap());
        // Its reminder keeps the level too.
        f.turn_ends(session(&agent)).await;
        assert_eq!(f.last_send().2.permission, level);
    }
}

#[tokio::test]
async fn the_same_bot_edits_files_in_a_step_that_writes() {
    let f = Fixture::with_git();
    let bots = bots("coder", BotPermission::Standard);
    f.start(&one("coder", "write"), &bots).await;
    let (to, prompt, spec) = f.last_send();
    assert_eq!(spec.permission, "standard");
    assert!(prompt.contains("You may change files"));
    let live = f.host.live_sessions();
    let editor = f.executor.turns().editor(&f.path, "w1", live).await;
    assert_eq!(editor.unwrap().unwrap().session_id, to);
}

/// The same definition and bot, started from a chat, is not limited.
#[tokio::test]
async fn bots_called_from_a_chat_keep_their_own_access() {
    let f = Fixture::with_git();
    let head = f.head_sha();
    let mut def = one("coder", "read").definition().clone();
    // A name says nothing about where a run comes from.
    def.id = "ship".into();
    let def = Workflow::from_value(serde_json::to_value(def).unwrap()).unwrap();
    let bots = bots("coder", BotPermission::Standard);
    let run = store::start_run(&f.db(), &f.new_run(&def, &bots, &head)).unwrap();
    f.executor.drive(Some(&run)).await;
    let (_, prompt, spec) = f.last_send();
    assert_eq!(spec.permission, "standard");
    assert!(prompt.contains("called you from a chat"));
    // Stored as every run before workflows could be started was.
    let marked = "SELECT COUNT(*) FROM workflow_runs WHERE extra_json IS NOT NULL";
    let marked: i64 = (f.db().conn())
        .query_row(marked, [], |row| row.get(0))
        .unwrap();
    assert_eq!(marked, 0);
    assert_eq!(store::load(&f.db(), &run).unwrap().origin, None);
}

/// Anybody may call a workflow what the run of bots is called.
#[tokio::test]
async fn a_workflow_named_bots_is_still_a_workflow() {
    let f = Fixture::with_git();
    let mut def = one("coder", "read").definition().clone();
    def.id = "bots".into();
    let def = Workflow::from_value(serde_json::to_value(def).unwrap()).unwrap();
    f.start(&def, &bots("coder", BotPermission::Standard)).await;
    assert_eq!(f.last_send().2.permission, "readonly");
}

/// A run whose origin is damaged must not go on without its limits.
#[tokio::test]
async fn an_unreadable_origin_ends_the_run() {
    for damaged in [
        "'nonsense'",
        "'{\"workflow\": {\"source\": \"moon\"}}'",
        "7",
    ] {
        let f = Fixture::with_git();
        let bots = bots("coder", BotPermission::Standard);
        let run = f.start(&one("coder", "read"), &bots).await;
        f.db()
            .execute_batch(&format!("UPDATE workflow_runs SET extra_json = {damaged}"))
            .unwrap();
        assert!(store::load(&f.db(), &run).unwrap_err().ends_run());
        assert_eq!(f.status(&run), R::Failed);
    }
}

#[test]
fn a_workflow_whose_writer_only_reads_is_named_before_it_starts() {
    let mut steps = steps();
    steps["fix"]["use"] = json!(["Planner"]);
    let def = workflow("plan", steps);
    let bots = cast();
    let of = |bot: &str| {
        let copy = store::copy_of(&bots, bot)?;
        Some(BotCopy::read(copy).unwrap().bot.permission)
    };
    let found = read_only_writers(def.definition(), of);
    let expected = ReadOnlyWriter {
        step: "fix".into(),
        bot: "Planner".into(),
    };
    assert_eq!(found, [expected]);
    // A bot nobody knows is another problem.
    assert_eq!(read_only_writers(def.definition(), |_| None), []);
}

#[tokio::test]
async fn a_step_that_writes_does_not_begin_with_a_bot_that_only_reads() {
    let f = Fixture::with_git();
    let bots = bots("reader", BotPermission::Review);
    let run = f.start(&one("reader", "write"), &bots).await;
    f.step_on(&run).await;
    assert_eq!(f.sends(), []);
    assert_eq!(f.created(), 0);
    let agents = BTreeMap::from([("reader".into(), "cannot_edit: reader".into())]);
    assert_eq!(f.why(&run), Why::AgentsFailed { agents });
}

/// Two reviewers that may edit files review side by side, only reading.
#[tokio::test]
async fn editing_bots_may_review_together() {
    let f = Fixture::with_git();
    let run = f.start(&workflow("review", steps()), &cast()).await;
    let levels: Vec<_> = f.sends().into_iter().map(|s| s.2.permission).collect();
    assert_eq!(levels, ["review", "readonly"]);
    assert!(f.agents(&run).iter().all(|a| a.status == A::Running));
}

/// A step finds its bot however the repository spells it, and keeps finding
/// it: the retry, the turn and the combined review go by the step's name.
#[tokio::test]
async fn a_bot_is_found_by_the_steps_own_spelling() {
    let f = Fixture::with_git();
    let mut bots = cast();
    for (own, name) in [("Builder", "builder"), ("CRITIC", "critic")] {
        let copy = bots.remove(name).unwrap();
        bots.insert(own.into(), copy);
    }
    let run = f.start(&workflow("review", steps()), &bots).await;
    assert_eq!(f.agents(&run).len(), 2);
    f.reports(&run, "critic", &reviewed(Some(("a.rs", 3, "it breaks"))))
        .await;
    f.reports(&run, "guard", &reviewed(None)).await;
    let agent = f.latest(&run, "builder");
    assert_eq!(agent.status, A::Running);
    assert!(f.last_send().1.starts_with("You are builder."));
}

/// What a plugin may choose follows the step's access too.
#[tokio::test]
async fn a_plugin_may_choose_an_editing_bot_to_read_and_no_reader_to_write() {
    use crate::workflow::routing::{check, check_in_workflow};
    let f = Fixture::with_git();
    let db = f.db();
    add_writer(&db, "coder");
    let w1 = db.list_workspaces().unwrap().remove(0);
    let copies: Bots = [
        ("Coder", BotPermission::Standard),
        ("talker", BotPermission::Readonly),
    ]
    .into_iter()
    .map(|(name, p)| {
        (
            name.into(),
            copy(&name.to_lowercase(), AnswerFormat::Text, p),
        )
    })
    .collect();
    let step = |access: &str| {
        let step = json!({"stage": "in_flight", "choose": "lua:x", "access": access,
                          "report": "text", "on": {"answered": "done"}});
        serde_json::from_value(step).unwrap()
    };
    let (read, write) = (step("read"), step("write"));
    let of = |step, bot: &str| check_in_workflow(&db, &w1, ("ask", step), &copies, &[bot.into()]);
    assert_eq!(of(&read, "coder"), Ok(()));
    assert_eq!(of(&write, "coder"), Ok(()));
    assert_eq!(of(&read, "talker"), Ok(()));
    let why = of(&write, "talker").unwrap_err();
    assert!(why.contains("may not edit files"), "{why}");
    // Bots called from a chat have no such limit to rely on.
    let coder = ["coder".to_string()];
    let why = check(&db, &w1, ("ask", &read), &copies, &coder).unwrap_err();
    assert!(why.contains("this step only reads"), "{why}");
}
