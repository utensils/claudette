//! Resuming over IPC stores the authenticated caller as the factory's
//! starter, whatever the request's params say (#1210).

use claudette::factory::starter::{PersonKey, Starter};
use claudette::model::FactoryStatus;
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{CallerContext, Role};

use super::*;
use crate::commands::factory::orchestrator::as_remote_caller;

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

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.rec.db_path).unwrap()
    }
    fn starter(&self) -> Option<Starter> {
        self.db().factory_starter(&self.factory.id).unwrap()
    }
    fn status(&self) -> FactoryStatus {
        state::get_factory(&self.db(), &self.factory.id)
            .unwrap()
            .status
    }
    fn admit_kim(&self) {
        self.db()
            .relay_grant_put(&claudette::db::PersonGrantRow {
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
    async fn pause(&self) {
        let params = json!({ "factory_id": self.factory.id });
        self.call("factory_pause", params).await.unwrap();
    }
    /// Resume as `caller` (`None`: the CLI here), with `extra` params.
    async fn resume(&self, caller: Option<&CallerContext>, extra: Value) -> CmdResult<Value> {
        let mut params = json!({ "factory_id": self.factory.id });
        for (k, v) in extra.as_object().unwrap() {
            params[k] = v.clone();
        }
        let call = self.call("factory_resume", params);
        match caller {
            Some(caller) => as_remote_caller(caller, call).await,
            None => call.await,
        }
    }
}

#[tokio::test]
async fn a_resume_stores_the_caller_and_never_what_the_params_claim() {
    let fx = fx();
    fx.admit_kim();
    // Kim says she is an agent, the owner, someone else. She is Kim.
    for claim in [
        json!({}),
        json!({ "caller_session_id": "some-chat" }),
        json!({ "starter": "local", "started_by": { "kind": "local" } }),
        json!({ "account_id": "lee", "session_id": "x", "relay_origin": "y" }),
    ] {
        // The owner had it last.
        fx.pause().await;
        fx.resume(None, json!({})).await.unwrap();
        assert_eq!(fx.starter(), Some(Starter::Local));
        fx.pause().await;
        fx.resume(Some(&kim()), claim.clone()).await.unwrap();
        assert_eq!(fx.starter(), Some(kim_as_starter()), "{claim}");
    }
    let (removed, paused) = fx.db().relay_grant_delete(ORIGIN, "kim").unwrap();
    assert!(removed);
    assert_eq!(paused, std::slice::from_ref(&fx.factory.id));
    assert_eq!(fx.status(), FactoryStatus::Paused);

    // Removed: neither Kim nor an agent here can bring it back.
    for (caller, extra) in [
        (Some(kim()), json!({})),
        (Some(kim()), json!({ "caller_session_id": "some-chat" })),
        (None, json!({ "caller_session_id": "lead-chat" })),
    ] {
        let err = fx.resume(caller.as_ref(), extra).await.unwrap_err();
        assert_eq!(err.code, "starter_without_access");
        assert_eq!(fx.status(), FactoryStatus::Paused);
    }
    // The owner can.
    fx.resume(None, json!({})).await.unwrap();
    assert_eq!(fx.status(), FactoryStatus::Active);
    assert_eq!(fx.starter(), Some(Starter::Local));
}

#[tokio::test]
async fn an_agents_resume_here_keeps_the_starter() {
    let fx = fx();
    fx.admit_kim();
    fx.pause().await;
    fx.resume(Some(&kim()), json!({})).await.unwrap();
    fx.pause().await;
    fx.resume(None, json!({ "caller_session_id": "lead-chat" }))
        .await
        .unwrap();
    assert_eq!(fx.starter(), Some(kim_as_starter()));
}

#[tokio::test]
async fn a_paired_device_is_stored_by_its_session_id() {
    let fx = fx();
    fx.pause().await;
    let phone = CallerContext::paired_session("paired-1", "phone", Role::Owner);
    fx.resume(Some(&phone), json!({})).await.unwrap();
    let session_id = "paired-1".to_string();
    assert_eq!(fx.starter(), Some(Starter::PairedDevice { session_id }));
}
