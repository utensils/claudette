use chrono::Duration;

use super::*;
use crate::factory::orchestration::{AttentionPrompt, set_attention, set_attention_for_prompt};
use crate::factory::runs::mark_running;
use crate::factory::test_support::*;
use crate::model::{Factory, FactoryEventKind};

const T: Option<i64> = Some(DEFAULT_PROMPT_ESCALATION_SECONDS);

fn member(db: &Database, f: &Factory) -> FactoryRun {
    let task = add_task(db, f, "Export CSV");
    let run = plan_ok(db, f, Some(&task), RoleKind::Implement);
    mark_running(db, &run.id, "w1", &format!("s-{}", run.id)).unwrap()
}

fn ask(db: &Database, run: &FactoryRun, request_id: &str) {
    set_attention_for_prompt(
        db,
        &run.id,
        &AttentionPrompt {
            request_id: request_id.into(),
            kind: "question".into(),
            tool_name: "AskUserQuestion".into(),
            summary: "Commas or semicolons?".into(),
        },
    )
    .unwrap()
    .unwrap();
}

fn lead_responds(db: &Database, run: &FactoryRun, request_id: &str) {
    db.insert_factory_event(
        &run.factory_id,
        run.task_id.as_deref(),
        Some(&run.id),
        FactoryEventKind::Note,
        "Lead answered question",
        Some(&serde_json::json!({
            "event": LEAD_RESPONDED, "run_id": run.id, "request_id": request_id,
        })),
    )
    .unwrap();
}

fn reload(db: &Database, run: &FactoryRun) -> FactoryRun {
    db.get_factory_run(&run.id).unwrap().unwrap()
}

fn notes(db: &Database, f: &Factory) -> Vec<FactoryEvent> {
    db.list_factory_notes_any(&f.id, KEYS).unwrap()
}

/// The due prompts of `run` at `now`, from the log.
fn due_of(db: &Database, f: &Factory, run: &FactoryRun, now: DateTime<Utc>) -> Vec<OpenPrompt> {
    let notes = notes(db, f);
    let refs: Vec<&FactoryEvent> = notes.iter().collect();
    due_prompts(&reload(db, run), &refs, now, T)
}

fn sees(db: &Database, f: &Factory, run: &FactoryRun, now: DateTime<Utc>, lead: bool) -> bool {
    let notes = notes(db, f);
    let refs: Vec<&FactoryEvent> = notes.iter().collect();
    owner_sees(&reload(db, run), &refs, now, T, lead)
}

fn before_due() -> DateTime<Utc> {
    Utc::now() + Duration::seconds(DEFAULT_PROMPT_ESCALATION_SECONDS - 60)
}

fn after_due() -> DateTime<Utc> {
    Utc::now() + Duration::seconds(DEFAULT_PROMPT_ESCALATION_SECONDS + 1)
}

// ----- the threshold -----

#[test]
fn the_threshold_defaults_to_300_zero_turns_it_off_and_small_values_are_raised() {
    assert_eq!(threshold_from(None), Some(300));
    assert_eq!(threshold_from(Some("")), Some(300));
    assert_eq!(threshold_from(Some("soon")), Some(300));
    assert_eq!(threshold_from(Some("-5")), Some(300));
    assert_eq!(threshold_from(Some("0")), None);
    assert_eq!(threshold_from(Some(" 0 ")), None);
    assert_eq!(
        threshold_from(Some("5")),
        Some(MIN_PROMPT_ESCALATION_SECONDS)
    );
    assert_eq!(threshold_from(Some("900")), Some(900));

    let db = Database::open_in_memory().unwrap();
    assert_eq!(escalation_threshold(&db).unwrap(), Some(300));
    db.set_app_setting(PROMPT_ESCALATION_SETTING, "120")
        .unwrap();
    assert_eq!(escalation_threshold(&db).unwrap(), Some(120));
    db.set_app_setting(PROMPT_ESCALATION_SETTING, "0").unwrap();
    assert_eq!(escalation_threshold(&db).unwrap(), None);
}

#[test]
fn threshold_zero_escalates_nothing_and_lists_nothing() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    let far = Utc::now() + Duration::days(1);
    let n = notes(&db, &f);
    let refs: Vec<&FactoryEvent> = n.iter().collect();
    let run = reload(&db, &run);
    assert!(due_prompts(&run, &refs, far, None).is_empty());
    assert!(!owner_sees(&run, &refs, far, None, true));
    assert!(due(&db, &f.id, far, None).unwrap().is_empty());
}

// ----- when a prompt is due -----

#[test]
fn a_prompt_is_not_due_before_the_threshold() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    assert!(due_of(&db, &f, &run, before_due()).is_empty());
    assert!(!sees(&db, &f, &run, before_due(), true));
}

#[test]
fn a_prompt_open_past_the_threshold_is_due_once_per_request() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    // A repeat note for the same prompt does not make a second one.
    ask(&db, &run, "req-1");
    let due = due_of(&db, &f, &run, after_due());
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].request_id.as_deref(), Some("req-1"));
    assert_eq!(due[0].key, "req-1");
    assert_eq!(due[0].kind, "question");
    assert!(due[0].waited_seconds(after_due()) >= DEFAULT_PROMPT_ESCALATION_SECONDS);
    assert!(sees(&db, &f, &run, after_due(), true));
}

#[test]
fn an_escalated_prompt_is_not_due_again_but_stays_listed() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    let now = after_due();
    let found = due(&db, &f.id, now, T).unwrap();
    assert_eq!(found.len(), 1);
    assert!(claim(&db, &found[0], now).unwrap());
    // The second tick, or a racing one, finds the record.
    assert!(!claim(&db, &found[0], now).unwrap());
    assert!(due(&db, &f.id, now, T).unwrap().is_empty());
    assert!(due_of(&db, &f, &run, now + Duration::hours(1)).is_empty());
    assert!(sees(&db, &f, &run, now, true));

    let note = &db.list_factory_notes(&f.id, PROMPT_ESCALATED).unwrap()[0];
    let data = note.data.as_ref().unwrap();
    assert_eq!(note.run_id.as_deref(), Some(run.id.as_str()));
    assert_eq!(data["request_id"], "req-1");
    assert_eq!(data["episode"], "req-1");
    assert!(data["waited_seconds"].as_i64().unwrap() >= DEFAULT_PROMPT_ESCALATION_SECONDS);
    assert!(
        note.body
            .starts_with("Question unanswered for 5m; escalated to you")
    );
}

#[test]
fn a_second_prompt_on_the_same_run_escalates_on_its_own() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    let now = after_due();
    let first = due(&db, &f.id, now, T).unwrap();
    assert!(claim(&db, &first[0], now).unwrap());
    ask(&db, &run, "req-2");
    let later = Utc::now() + Duration::seconds(DEFAULT_PROMPT_ESCALATION_SECONDS + 1);
    let second = due(&db, &f.id, later, T).unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].prompt.key, "req-2");
    assert!(claim(&db, &second[0], later).unwrap());
}

#[test]
fn racing_claims_write_one_record() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    let now = after_due();
    let found = due(&db, &f.id, now, T).unwrap().remove(0);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let wins: usize = (0..4)
        .map(|_| {
            let (path, found, barrier) = (path.clone(), found.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = open(&path);
                barrier.wait();
                claim(&db, &found, now).unwrap()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| usize::from(h.join().unwrap()))
        .sum();
    assert_eq!(wins, 1);
    assert_eq!(
        db.list_factory_notes(&f.id, PROMPT_ESCALATED)
            .unwrap()
            .len(),
        1
    );
}

// ----- closed prompts -----

#[test]
fn a_prompt_cleared_before_it_is_due_never_escalates() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    set_attention(&db, &run.id, false).unwrap().unwrap();
    assert!(due_of(&db, &f, &run, after_due()).is_empty());
    assert!(due(&db, &f.id, after_due(), T).unwrap().is_empty());

    // Needing attention again starts a new episode: the old prompt stays
    // closed even though the run waits again.
    set_attention(&db, &run.id, true).unwrap().unwrap();
    ask(&db, &run, "req-2");
    let due = due_of(&db, &f, &run, after_due());
    assert_eq!(
        due.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(),
        ["req-2"]
    );
}

#[test]
fn a_prompt_the_lead_answered_is_closed_while_another_stays_open() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    ask(&db, &run, "req-2");
    lead_responds(&db, &run, "req-1");
    let due = due_of(&db, &f, &run, after_due());
    assert_eq!(
        due.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(),
        ["req-2"]
    );
    lead_responds(&db, &run, "req-2");
    assert!(due_of(&db, &f, &run, after_due()).is_empty());
    assert!(!sees(&db, &f, &run, after_due(), true));
}

#[test]
fn an_escalated_prompt_leaves_needs_you_once_answered() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    let now = after_due();
    assert!(claim(&db, &due(&db, &f.id, now, T).unwrap()[0], now).unwrap());
    assert!(sees(&db, &f, &run, now, true));
    // The lead answered after the escalation.
    lead_responds(&db, &run, "req-1");
    assert!(!sees(&db, &f, &run, now, true));
    // Cleared by anyone (the owner answering in the run's chat).
    set_attention(&db, &run.id, false).unwrap().unwrap();
    assert!(!sees(&db, &f, &run, now, true));
    assert!(
        escalated_or_due_runs(&db, &f.id, &db.list_factory_runs(&f.id).unwrap(), now, T)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_settled_run_or_the_lead_run_never_escalates() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    crate::factory::runs::settle_run(&db, &run.id, crate::factory::runs::RunOutcome::TimedOut)
        .unwrap();
    assert!(due(&db, &f.id, after_due(), T).unwrap().is_empty());

    let lead = plan_ok(&db, &f, None, RoleKind::Lead);
    let lead = mark_running(&db, &lead.id, "lead", "s-lead").unwrap();
    set_attention(&db, &lead.id, true).unwrap().unwrap();
    assert!(due_of(&db, &f, &lead, after_due()).is_empty());
}

// ----- the lead cannot handle prompts -----

#[test]
fn while_the_lead_cannot_handle_prompts_the_run_is_listed_as_before() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    ask(&db, &run, "req-1");
    // Listed at once, due or not: the existing rule, not this one.
    assert!(sees(&db, &f, &run, before_due(), false));
    assert!(sees(&db, &f, &run, after_due(), false));
}

// ----- notes without a request id -----

#[test]
fn a_note_without_a_request_id_escalates_once_by_its_note() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    set_attention(&db, &run.id, true).unwrap().unwrap();
    let legacy_id = db.list_factory_notes(&f.id, RUN_NEEDS_ATTENTION).unwrap()[0].id;
    assert!(due_of(&db, &f, &run, before_due()).is_empty());
    let now = after_due();
    let found = due(&db, &f.id, now, T).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].prompt.request_id, None);
    assert_eq!(found[0].prompt.key, format!("legacy:{legacy_id}"));
    assert_eq!(found[0].prompt.kind, "prompt");
    assert!(claim(&db, &found[0], now).unwrap());
    assert!(due(&db, &f.id, now, T).unwrap().is_empty());
    assert!(sees(&db, &f, &run, now, true));
}

#[test]
fn a_note_without_a_request_id_is_ignored_next_to_a_prompt_note() {
    let (db, f) = db_with_factory();
    let run = member(&db, &f);
    // The stream hook's note, then the prompt's own.
    set_attention(&db, &run.id, true).unwrap().unwrap();
    ask(&db, &run, "req-1");
    let due = due_of(&db, &f, &run, after_due());
    assert_eq!(
        due.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(),
        ["req-1"]
    );
    // Once the lead answered it, the bare note does not stand in for it.
    lead_responds(&db, &run, "req-1");
    assert!(due_of(&db, &f, &run, after_due()).is_empty());
}
