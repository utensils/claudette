//! Creating a factory stores who the authenticated caller is (#1210).

use std::sync::Arc;

use claudette::factory::starter::{PersonKey, Starter};
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{CallerContext, Role};

use super::*;
use crate::commands::factory::orchestrator::as_remote_caller;
use crate::commands::factory::start::{deliver_first_brief, resume_or_start_factory_with};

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

/// Removed after the factory was written and before its brief went out: the
/// lead hears nothing until somebody with access resumes the factory, which
/// then sends the brief.
#[tokio::test]
async fn a_person_removed_before_the_first_brief_has_none_sent() {
    let fx = fixture().await;
    let host = fx.host();
    let db = fx.db();
    admit_kim(&db);
    // A draft, so that the brief is not sent by creating it.
    let input = CreateFactoryInput {
        start: Some(false),
        ..fx.input("Late")
    };
    let f = create_factory_with(&host, input).await.unwrap();
    let kims = kim_as_starter();
    claudette::factory::lead::start_draft(&db, &f.id, &kims).unwrap();
    db.relay_grant_delete(ORIGIN, "kim").unwrap();
    let lead = f.lead_session_id.clone().unwrap();
    let agent = RecipeAgent::default();
    deliver_first_brief(&host, &f.id, &lead, "brief".into(), &agent, None)
        .await
        .unwrap();
    assert!(host.sent.lock().unwrap().is_empty());
    assert!(host.stopped.lock().unwrap().is_empty());

    let resumed = resume_or_start_factory_with(&host, &f.id, false).await;
    assert_eq!(resumed.unwrap().status, FactoryStatus::Active);
    assert_eq!(host.sent.lock().unwrap().len(), 1);
}

/// Removed while the brief is on its way: the lead it started is stopped.
#[tokio::test]
async fn a_person_removed_during_the_first_brief_has_the_lead_stopped() {
    let fx = fixture().await;
    let host = fx.host();
    admit_kim(&fx.db());
    *host.removed_by_send.lock().unwrap() = Some((ORIGIN, "kim"));
    let create = create_factory_with(&host, fx.input("Late"));
    let f = as_remote_caller(&kim(), create).await.unwrap();
    assert_eq!(f.status, FactoryStatus::Paused);
    let lead = f.lead_session_id.clone().unwrap();
    assert_eq!(*host.stopped.lock().unwrap(), [lead]);
}

/// Both ways to a first brief go through the check.
#[test]
fn every_first_brief_is_checked() {
    let start = include_str!("../../start.rs");
    let manage = include_str!("../../manage.rs");
    assert_eq!(start.matches(".send_prompt(").count(), 1);
    assert_eq!(start.matches("deliver_first_brief(").count(), 1);
    assert_eq!(manage.matches(".send_prompt(").count(), 0);
    assert_eq!(manage.matches("deliver_first_brief(").count(), 1);
}
