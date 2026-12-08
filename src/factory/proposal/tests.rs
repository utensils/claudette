use super::*;
use crate::db::test_support::make_workspace;
use crate::factory::test_support::{open, seed};
use crate::model::factory_proposal::ProposedTask;

fn payload() -> ProposalPayload {
    ProposalPayload {
        goal: "Ship it".into(),
        tasks: vec![ProposedTask {
            title: "a".into(),
            ..Default::default()
        }],
        reason: "Separate files.".into(),
        ..Default::default()
    }
}

fn file_db() -> (tempfile::TempDir, std::path::PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = open(&path);
    seed(&db);
    db.insert_workspace(&make_workspace("plain", "r1", "plain"))
        .unwrap();
    let session = db
        .default_session_id_for_workspace("plain")
        .unwrap()
        .unwrap();
    (dir, path, session)
}

#[test]
fn a_proposal_is_accepted_at_most_once_under_concurrency() {
    let (_dir, path, session) = file_db();
    let p = propose(&open(&path), &session, payload()).unwrap();
    for _ in 0..8 {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, id, barrier) = (path.clone(), p.id.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    claim_for_create(&db, &id, "r1").is_ok()
                })
            })
            .collect();
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|w| *w)
            .count();
        assert_eq!(wins, 1);
        // Give it back for the next round.
        release(&open(&path), &p.id).unwrap();
    }
}

#[test]
fn claim_link_release_and_refusals() {
    let (_dir, path, session) = file_db();
    let db = open(&path);
    let p = propose(&db, &session, payload()).unwrap();
    assert!(
        claim_for_create(&db, &p.id, "r2")
            .unwrap_err()
            .to_string()
            .contains("another repository")
    );
    assert_eq!(get(&db, &p.id).unwrap().status, ProposalStatus::Open);
    claim_for_create(&db, &p.id, "r1").unwrap();
    assert!(
        claim_for_create(&db, &p.id, "r1")
            .unwrap_err()
            .to_string()
            .contains("already accepted")
    );
    // A failed creation gives it back; a linked one cannot be given back.
    release(&db, &p.id).unwrap();
    assert_eq!(get(&db, &p.id).unwrap().status, ProposalStatus::Open);
    claim_for_create(&db, &p.id, "r1").unwrap();
    let real =
        crate::factory::state::create_factory(&db, crate::factory::test_support::new_factory("w3"))
            .unwrap();
    link(&db, &p.id, &real.id).unwrap();
    release(&db, &p.id).unwrap();
    let linked = get(&db, &p.id).unwrap();
    assert_eq!(linked.status, ProposalStatus::Accepted);
    assert_eq!(linked.factory_id.as_deref(), Some(real.id.as_str()));
    // Dismissing an accepted proposal is refused; a missing one is not found.
    assert!(dismiss(&db, &p.id).is_err());
    assert!(matches!(
        dismiss(&db, "nope"),
        Err(FactoryError::NotFound { .. })
    ));
    assert_eq!(list(&db, &session).unwrap().len(), 1);
}

#[test]
fn a_dismissed_proposal_cannot_be_accepted() {
    let (_dir, path, session) = file_db();
    let db = open(&path);
    let p = propose(&db, &session, payload()).unwrap();
    let d = dismiss(&db, &p.id).unwrap();
    assert_eq!(d.status, ProposalStatus::Dismissed);
    assert!(d.resolved_at.is_some());
    assert!(claim_for_create(&db, &p.id, "r1").is_err());
    assert_eq!(refusal(&db, &session).unwrap(), Some(Refusal::Declined));
}

#[test]
fn oversized_proposals_are_refused_field_by_field_and_in_total() {
    let invalid = |p: &ProposalPayload| match validate_payload(p) {
        Err(FactoryError::Invalid(m)) => m,
        other => panic!("expected invalid, got {other:?}"),
    };
    let ok = payload();
    validate_payload(&ok).unwrap();

    let at_cap = |mut p: ProposalPayload| {
        p.goal = "g".repeat(MAX_TEXT_BYTES);
        p.tasks[0].title = "t".repeat(MAX_TITLE_CHARS);
        p.tasks[0].spec = "s".repeat(MAX_TEXT_BYTES);
        p.tasks[0].hot_files = vec!["h".repeat(MAX_HOT_FILE_BYTES); MAX_HOT_FILES];
        p
    };
    validate_payload(&at_cap(ok.clone())).unwrap();

    let mut p = ok.clone();
    p.goal = "g".repeat(MAX_TEXT_BYTES + 1);
    assert!(invalid(&p).starts_with("goal is longer"));
    let mut p = ok.clone();
    p.tasks[0].title = "é".repeat(MAX_TITLE_CHARS + 1);
    assert!(invalid(&p).starts_with("tasks[0].title"));
    let mut p = ok.clone();
    p.tasks[0].spec = "s".repeat(MAX_TEXT_BYTES + 1);
    assert!(invalid(&p).starts_with("tasks[0].spec"));
    let mut p = ok.clone();
    p.tasks[0].acceptance = vec!["a".into(), "a".repeat(MAX_TEXT_BYTES + 1)];
    assert!(invalid(&p).starts_with("tasks[0].acceptance[1]"));
    let mut p = ok.clone();
    p.tasks[0].acceptance = vec!["a".into(); MAX_ACCEPTANCE_ITEMS + 1];
    assert!(invalid(&p).contains("acceptance has more than"));
    let mut p = ok.clone();
    p.tasks[0].hot_files = vec!["f".into(); MAX_HOT_FILES + 1];
    assert!(invalid(&p).contains("hot_files has more than"));
    let mut p = ok.clone();
    p.tasks[0].hot_files = vec!["h".repeat(MAX_HOT_FILE_BYTES + 1)];
    assert!(invalid(&p).starts_with("tasks[0].hot_files[0]"));

    // Every field within its cap, the whole still too big.
    let mut p = ok.clone();
    p.tasks = (0..20)
        .map(|i| ProposedTask {
            title: format!("t{i}"),
            spec: "s".repeat(MAX_TEXT_BYTES),
            ..Default::default()
        })
        .collect();
    assert!(invalid(&p).contains(&format!("under {MAX_PAYLOAD_BYTES}")));
}
