//! Creating a factory stores who the authenticated caller is (#1210).

use std::sync::Arc;

use claudette::factory::starter::{PersonKey, Starter};
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{CallerContext, Role};

use super::*;
use crate::commands::factory::orchestrator::as_remote_caller;
use crate::commands::factory::start::resume_or_start_factory_with;

const ORIGIN: &str = "https://relay.example.com";

fn kim() -> CallerContext {
    CallerContext::relay_session(
        "session",
        "laptop",
        Role::Owner,
        Arc::new(Scope::Machine),
        "device",
        "kim",
    )
    .with_account_identity("fp-kim", None, false)
    .with_relay_origin(Some(ORIGIN.into()))
}

fn kim_as_starter() -> Starter {
    Starter::Person(PersonKey {
        relay_origin: ORIGIN.into(),
        account_id: "kim".into(),
        account_fingerprint: "fp-kim".into(),
    })
}

fn admit_kim(db: &Database) {
    db.relay_grant_put(&claudette::db::PersonGrantRow {
        relay_origin: ORIGIN.into(),
        account_id: "kim".into(),
        account_fingerprint: "fp-kim".into(),
        display_name: None,
        role: "owner".into(),
        whole_machine: true,
        targets: Vec::new(),
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .unwrap();
}

#[tokio::test]
async fn a_new_factory_is_its_authenticated_creators() {
    let fx = fixture().await;
    let (_, mine) = created(&fx, "Mine", &["t"]).await;
    let db = fx.db();
    assert_eq!(db.factory_starter(&mine.id).unwrap(), Some(Starter::Local));

    admit_kim(&db);
    let (_, theirs) = as_remote_caller(&kim(), created(&fx, "Theirs", &["t"])).await;
    assert_eq!(
        db.factory_starter(&theirs.id).unwrap(),
        Some(kim_as_starter())
    );
    db.relay_grant_delete(ORIGIN, "kim").unwrap();
    let status = |f: &Factory| state::get_factory(&db, &f.id).unwrap().status;
    assert_eq!(status(&theirs), FactoryStatus::Paused);
    assert_eq!(status(&mine), FactoryStatus::Active);
}

/// Creating takes a while (a worktree is made first). Someone removed
/// before the factory is written gets none, and no workspace is left.
#[tokio::test]
async fn a_person_removed_before_the_factory_is_written_creates_none() {
    let fx = fixture().await;
    let host = fx.host();
    let create = create_factory_with(&host, fx.input("Late"));
    let err = as_remote_caller(&kim(), create).await.unwrap_err();
    assert_eq!(err.code, "starter_without_access");
    assert_eq!(host.created().len(), 1, "it got as far as the workspace");
    assert!(fx.db().list_factories().unwrap().is_empty());
    assert_eq!(*host.discarded.lock().unwrap(), host.created());
    assert!(fx.db().list_workspaces().unwrap().is_empty());
}

#[tokio::test]
async fn whoever_first_starts_a_draft_is_its_starter() {
    let fx = fixture().await;
    let host = fx.host();
    let input = CreateFactoryInput {
        start: Some(false),
        ..fx.input("Draft")
    };
    let draft = create_factory_with(&host, input).await.unwrap();
    let db = fx.db();
    admit_kim(&db);
    let start = resume_or_start_factory_with(&host, &draft.id, false);
    as_remote_caller(&kim(), start).await.unwrap();
    assert_eq!(
        db.factory_starter(&draft.id).unwrap(),
        Some(kim_as_starter())
    );
}
