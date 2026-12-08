//! The setup checks and the estimate over IPC. Drafts, the first brief and
//! the source chat are tested with the create path in `manage/tests.rs`.

use super::*;

#[test]
fn the_setup_methods_are_advertised_with_the_proposal_methods() {
    let all: Vec<_> = ipc_methods().copied().collect();
    for m in IPC_METHODS
        .iter()
        .chain(super::super::proposals::IPC_METHODS)
    {
        assert!(all.contains(m), "{m}");
    }
}

#[test]
fn setup_checks_and_the_estimate_answer_over_ipc() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    Database::open(&db_path).unwrap();
    let none = |_: &claudette::model::factory_proposal::FactoryProposal| {};

    let unknown = ipc_with(
        &db_path,
        "factory_validate_setup",
        &json!({ "repository_id": "nope", "name": "F", "goal": "G" }),
        &none,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(unknown.code, "not_found");

    let bad = ipc_with(
        &db_path,
        "factory_validate_setup",
        &json!({ "name": 3 }),
        &none,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(bad.code, "invalid");

    // No history in a new repository: no estimate, not a guess.
    let est = ipc_with(
        &db_path,
        "factory_setup_estimate",
        &json!({ "repository_id": "nope", "task_count": 4, "max_workers": 2 }),
        &none,
    )
    .unwrap()
    .unwrap();
    assert!(est.is_null(), "{est}");

    assert!(ipc_with(&db_path, "factory_list", &json!({}), &none).is_none());
}
