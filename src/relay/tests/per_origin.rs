//! One device identity per relay origin (#1176, D68): two relays never see
//! the same device key, switching relays and back restores the first
//! relay's enrolment, and an install enrolled before #1176 keeps its key,
//! tokens, pins, trust, grants and settings.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, params};

use super::control::{Hooks, channels, wait_for};
use super::fake::{FakePhoenix, FakeRelay};
use super::leave_keychain::StubbornStore;
use crate::db::Database;
use crate::device_identity::SecretStore;
use crate::relay::client::{RelayDeps, SETTING_DIRECT, SETTING_ENABLED, SETTING_URL};
use crate::relay::control::{
    DepsFactory, RelayControl, RelayControlHooks, RelayPhase, RelayStatus,
};
use crate::relay::grants::SETTING_ASK_BEFORE_JOIN;
use crate::relay::http::{HttpBackend, HttpRequest, HttpResponse};
use crate::relay::identities::origin_account;
use crate::relay::tokens::token_account;

const MIGRATION: &str = "20261210172517_relay_identity_per_origin";

/// HTTP to whichever fake relay the URL names: one process, two relays.
struct Router(Vec<FakeRelay>);

#[async_trait::async_trait]
impl HttpBackend for Router {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        let relay = self
            .0
            .iter()
            .find(|r| {
                let o = r.origin.as_str();
                request.url == o || request.url.starts_with(&format!("{o}/"))
            })
            .ok_or_else(|| format!("no fake relay for {}", request.url))?;
        relay.send(request).await
    }
}

pub(super) struct Install {
    _dir: tempfile::TempDir,
    db_path: PathBuf,
    pub(super) store: Arc<StubbornStore>,
    pub(super) base: String,
    relays: Vec<FakeRelay>,
}

impl Install {
    pub(super) fn new(relays: &[&FakePhoenix], url: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        db.set_app_setting(SETTING_ENABLED, "true").unwrap();
        db.set_app_setting(SETTING_URL, url).unwrap();
        Self {
            _dir: dir,
            db_path,
            store: Arc::new(StubbornStore::default()),
            base: "relay-device-identity:5eed5eed5eed5eed".into(),
            relays: relays.iter().map(|p| p.relay.clone()).collect(),
        }
    }

    /// The control as the app builds it at launch.
    fn control(&self) -> Arc<RelayControl> {
        self.control_with(Arc::new(Hooks::default()))
    }

    pub(super) fn control_with(&self, hooks: Arc<dyn RelayControlHooks>) -> Arc<RelayControl> {
        let relays = self.relays.clone();
        let store = Arc::clone(&self.store);
        let base = self.base.clone();
        let db_path = self.db_path.clone();
        let deps: DepsFactory = Arc::new(move || {
            Ok(RelayDeps {
                http: Arc::new(Router(relays.clone())),
                store: Arc::clone(&store) as _,
                identity_account: base.clone(),
                db_path: db_path.clone(),
                app_version: "0.31.0-test".into(),
                channels: channels(),
                clock: None,
            })
        });
        RelayControl::new(self.db_path.clone(), "Studio Mac".into(), deps, hooks).unwrap()
    }

    pub(super) fn db(&self) -> Database {
        Database::open(&self.db_path).unwrap()
    }
}

/// Sign in to the configured relay with a new account and enrol as root.
pub(super) async fn enrol(
    control: &Arc<RelayControl>,
    phoenix: &FakePhoenix,
    code: &str,
) -> RelayStatus {
    phoenix.relay.lock().invites.insert(code.into());
    control.start().await.unwrap();
    control.sign_in_with_invite(code, "Sean").await.unwrap();
    wait_for(control, "enrolled and ready", |s| s.ready).await
}

fn raw(device_id: &str) -> [u8; 32] {
    crate::relay::encoding::b64_decode_fixed::<32>("device_id", device_id).unwrap()
}

/// Whether a fake relay was ever shown `key`: in a device-bound token, a
/// socket, or a log record of one of its accounts.
fn saw(relay: &FakeRelay, key: &[u8; 32]) -> bool {
    let st = relay.lock();
    st.access.values().any(|r| r.device.as_ref() == Some(key))
        || st.refresh.values().any(|r| r.device.as_ref() == Some(key))
        || st.socket_accounts.contains_key(key)
        || st.accounts.values().any(|(_, log)| {
            log.iter()
                .any(|e| e.record.windows(32).any(|w| w == key.as_slice()))
        })
}

/// `joiner` (started on the relay) joins `root`'s account with a ticket.
pub(super) async fn join(root: &Arc<RelayControl>, joiner: &Arc<RelayControl>) -> RelayStatus {
    let ticket = root.create_ticket(false).await.unwrap();
    joiner.redeem(&ticket.ticket.code).await.unwrap();
    let s = wait_for(root, "request", |s| !s.requests.is_empty()).await;
    let r = &s.requests[0];
    root.approve_request(
        &r.enrolment_id.to_string(),
        &crate::relay::encoding::b64(&r.device_id),
        crate::relay::enrol::UserConfirmed::fingerprints_match(),
    )
    .await
    .unwrap();
    wait_for(joiner, "confirm", |s| s.phase == RelayPhase::ConfirmAccount).await;
    joiner
        .confirm_account(Some(
            crate::relay::enrol::UserConfirmed::fingerprints_match(),
        ))
        .await
        .unwrap();
    wait_for(joiner, "joined", |s| s.ready).await
}

/// A started client for the configured relay, before any sign-in.
pub(super) async fn started(control: &RelayControl) -> RelayStatus {
    wait_for(control, "a started client", |s| s.device_id.is_some()).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_relays_get_unrelated_keys_and_switching_back_restores_the_first() {
    let a = FakePhoenix::start().await;
    let b = FakePhoenix::start().await;
    let install = Install::new(&[&a, &b], a.relay.origin.as_str());
    let control = install.control();

    let on_a = enrol(&control, &a, "AAAA2345").await;
    let id_a = on_a.device_id.clone().unwrap();
    let account_a = on_a.account.clone().unwrap().account_id;
    control.set_direct_connections(false).await.unwrap();
    install
        .db()
        .set_app_setting(SETTING_ASK_BEFORE_JOIN, "true")
        .unwrap();

    // Relay B: a new key, and B's settings start at their defaults.
    control.set_url(b.relay.origin.as_str()).await.unwrap();
    let fresh = started(&control).await;
    assert_eq!(fresh.phase, RelayPhase::SignedOut);
    assert!(fresh.direct_connections, "B starts with the default");
    assert_eq!(
        install
            .db()
            .get_app_setting(SETTING_ASK_BEFORE_JOIN)
            .unwrap(),
        None
    );
    assert!(!fresh.local_account, "no account on B yet");
    let on_b = enrol(&control, &b, "BBBB2345").await;
    let id_b = on_b.device_id.clone().unwrap();
    assert_ne!(id_a, id_b, "two relays, two unrelated device keys");
    assert_ne!(on_a.device_fingerprint, on_b.device_fingerprint);
    assert_ne!(on_b.account.unwrap().account_id, account_a);
    // B never saw A's key, and A never saw B's.
    let (raw_a, raw_b) = (raw(&id_a), raw(&id_b));
    assert!(saw(&a.relay, &raw_a) && saw(&b.relay, &raw_b));
    assert!(!saw(&a.relay, &raw_b), "A saw B's key");
    assert!(!saw(&b.relay, &raw_a), "B saw A's key");

    // Back to A: the same key and account, without enrolling again, and
    // A's settings are back.
    let device_calls = a.relay.lock().token_device_calls;
    control.set_url(a.relay.origin.as_str()).await.unwrap();
    let back = wait_for(&control, "A ready again", |s| s.ready).await;
    assert_eq!(back.device_id.as_deref(), Some(id_a.as_str()));
    assert_eq!(back.account.unwrap().account_id, account_a);
    assert_eq!(back.phase, RelayPhase::Enrolled);
    assert!(!back.direct_connections, "A's setting is restored");
    assert_eq!(
        install
            .db()
            .get_app_setting(SETTING_ASK_BEFORE_JOIN)
            .unwrap()
            .as_deref(),
        Some("true")
    );
    assert_eq!(
        a.relay.lock().token_device_calls,
        device_calls,
        "A's stored tokens still work"
    );
    // Each relay's key is its own keychain item, beside the instance's
    // tokens for each relay.
    for origin in [&a.relay.origin, &b.relay.origin] {
        assert!(
            install
                .store
                .get(&origin_account(&install.base, origin))
                .unwrap()
                .is_some()
        );
        assert!(
            install
                .store
                .get(&token_account(&install.base, origin))
                .unwrap()
                .is_some()
        );
    }
    assert!(
        install.store.get(&install.base).unwrap().is_none(),
        "no instance-wide key on a new install"
    );
    control.shutdown().await;
}

/// The schema as `sqlite_master` shows it, without the migration ledger.
fn schema(conn: &Connection) -> Vec<(String, Option<String>)> {
    let mut stmt = conn
        .prepare(
            "SELECT name, sql FROM sqlite_master
             WHERE name NOT LIKE 'sqlite_%' AND name <> 'schema_migrations'
             ORDER BY name",
        )
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Put the database at `path` back to the schema it had before this
/// migration (#1176), keeping its rows, and check that it matches the
/// schema of every other migration exactly.
fn rewind_to_before_per_origin(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "DROP TABLE relay_identity_schemes;
         DROP TABLE relay_origin_settings;",
    )
    .unwrap();
    conn.execute(
        "DELETE FROM schema_migrations WHERE id = ?1",
        params![MIGRATION],
    )
    .unwrap();
    // Every migration but this one, so a migration registered later (on
    // feat/relay or main) is in both schemas.
    let reference = crate::db::test_support::migrated_without(MIGRATION);
    assert_eq!(
        schema(&conn),
        schema(reference.conn()),
        "the rewound database has feat/relay's schema"
    );
}

/// What an upgrade must keep, read straight from the tables.
fn kept_state(db: &Database, origin: &str) -> Vec<String> {
    let conn = db.conn();
    let rows = |sql: &str| -> Vec<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        stmt.query_map(params![origin], |r| {
            let n = r.as_ref().column_count();
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let v: rusqlite::types::Value = r.get(i)?;
                out.push(format!("{v:?}"));
            }
            Ok(out.join("|"))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let mut out = Vec::new();
    for sql in [
        "SELECT account_id, root_device_id, is_own FROM relay_pins
         WHERE relay_origin = ?1 ORDER BY account_id",
        "SELECT account_id, expected_fingerprint, expected_confirmed, refused_reason, verified_by
         FROM relay_contact_trust WHERE relay_origin = ?1 ORDER BY account_id",
        "SELECT team_id FROM relay_team_quarantine WHERE relay_origin = ?1 ORDER BY team_id",
        "SELECT team_id FROM relay_known_teams WHERE relay_origin = ?1 ORDER BY team_id",
        "SELECT team_id FROM relay_unconfirmed_leaves WHERE relay_origin = ?1 ORDER BY team_id",
        "SELECT account_id, account_fingerprint, role, whole_machine FROM relay_person_grants
         WHERE relay_origin = ?1 ORDER BY account_id",
        "SELECT account_id, kind, target_id FROM relay_person_grant_targets
         WHERE relay_origin = ?1 ORDER BY account_id, kind, target_id",
    ] {
        out.extend(rows(sql));
    }
    for key in [
        SETTING_ENABLED,
        SETTING_URL,
        SETTING_DIRECT,
        SETTING_ASK_BEFORE_JOIN,
    ] {
        out.push(format!("{key}={:?}", db.get_app_setting(key).unwrap()));
    }
    out
}

/// An install enrolled before #1176, its database at feat/relay's schema
/// and its key under the instance-wide keychain account, upgrades with
/// nothing re-enrolled: the same key, account, tokens, pins, trust,
/// grants and settings for its relay. Another relay then gets a new key,
/// and switching back restores the old one. Removing the relay retires the
/// old key for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_install_enrolled_before_per_relay_keys_keeps_everything() {
    let a = FakePhoenix::start().await;
    let b = FakePhoenix::start().await;
    let origin_a = a.relay.origin.clone();
    let install = Install::new(&[&a, &b], origin_a.as_str());

    // Enrol, and give the install the per-relay state an old one has.
    let control = install.control();
    let before = enrol(&control, &a, "AAAA2346").await;
    let id_a = before.device_id.clone().unwrap();
    let account_a = before.account.clone().unwrap().account_id;
    control.set_direct_connections(false).await.unwrap();
    control.shutdown().await;
    drop(control);
    // A real teammate pin: another install signs in to A on its own.
    let other = Install::new(&[&a], origin_a.as_str());
    let other_control = other.control();
    let other_status = enrol(&other_control, &a, "AAAA2347").await;
    other_control.shutdown().await;
    let teammate_account = other_status.account.unwrap().account_id;
    let teammate = teammate_account.as_str();
    let teammate_pin = other
        .db()
        .relay_pin_load(origin_a.as_str(), teammate)
        .unwrap()
        .unwrap();
    {
        let db = install.db();
        let o = origin_a.as_str();
        db.set_app_setting(SETTING_ASK_BEFORE_JOIN, "true").unwrap();
        db.relay_pin_insert(&crate::db::RelayPinRow {
            is_own: false,
            ..teammate_pin
        })
        .unwrap();
        db.relay_trust_set_expected(o, teammate, &"3".repeat(30))
            .unwrap();
        db.relay_trust_confirm_expected(o, teammate, &"3".repeat(30))
            .unwrap();
        db.relay_trust_set_verified_by(o, teammate, "link").unwrap();
        db.relay_quarantine_add(o, "0190f5a6-0000-7000-8000-000000000001")
            .unwrap();
        db.relay_known_teams_add(o, &["0190f5a6-0000-7000-8000-000000000002".into()])
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO relay_person_grants
                   (relay_origin, account_id, account_fingerprint, role, whole_machine)
                 VALUES (?1, ?2, ?3, 'viewer', 0)",
                params![o, teammate, "3".repeat(30)],
            )
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO relay_person_grant_targets (relay_origin, account_id, kind, target_id)
                 VALUES (?1, ?2, 'workspace', 'ws-1')",
                params![o, teammate],
            )
            .unwrap();
    }
    let kept = kept_state(&install.db(), origin_a.as_str());

    // Back to before #1176: feat/relay's schema, and the key filed under
    // the instance-wide account. The tokens' account never changed.
    rewind_to_before_per_origin(&install.db_path);
    let per_origin = origin_account(&install.base, &origin_a);
    let key = install.store.get(&per_origin).unwrap().unwrap().to_vec();
    install.store.set(&install.base, &key).unwrap();
    install.store.delete(&per_origin).unwrap();
    let tokens = token_account(&install.base, &origin_a);
    assert!(install.store.get(&tokens).unwrap().is_some());
    let device_calls = a.relay.lock().token_device_calls;

    // Upgrade: open the database (migrations run), then launch.
    assert_eq!(
        kept_state(&install.db(), origin_a.as_str()),
        kept,
        "the migration changes no row"
    );
    let control = install.control();
    control.start_if_enrolled().await.unwrap();
    let after = wait_for(&control, "A ready after the upgrade", |s| s.ready).await;
    assert_eq!(after.phase, RelayPhase::Enrolled, "no re-enrolment");
    assert_eq!(after.device_id.as_deref(), Some(id_a.as_str()), "same key");
    assert_eq!(after.account.unwrap().account_id, account_a);
    assert!(!after.direct_connections, "settings kept");
    assert!(after.local_account);
    assert_eq!(
        a.relay.lock().token_device_calls,
        device_calls,
        "the old tokens work as they are"
    );
    assert!(
        install.store.get(&per_origin).unwrap().is_none(),
        "the old key is used in place, not copied"
    );
    assert_eq!(
        install.store.get(&install.base).unwrap().unwrap().to_vec(),
        key
    );
    assert_eq!(kept_state(&install.db(), origin_a.as_str()), kept);

    // Another relay gets a key of its own; back to A restores the old one.
    control.set_url(b.relay.origin.as_str()).await.unwrap();
    let on_b = started(&control).await;
    assert_ne!(on_b.device_id.as_deref(), Some(id_a.as_str()));
    assert!(
        install
            .store
            .get(&origin_account(&install.base, &b.relay.origin))
            .unwrap()
            .is_some()
    );
    control.set_url(origin_a.as_str()).await.unwrap();
    let back = wait_for(&control, "A ready again", |s| s.ready).await;
    assert_eq!(back.device_id.as_deref(), Some(id_a.as_str()));
    assert_eq!(kept_state(&install.db(), origin_a.as_str()), kept);

    // Removing the relay retires the old key: the next key is a new one,
    // under A's own account, and the old item is gone.
    control.remove_here().await.unwrap();
    assert!(install.store.get(&install.base).unwrap().is_none());
    control.set_url(origin_a.as_str()).await.unwrap();
    control.set_enabled(true).await.unwrap();
    let again = started(&control).await;
    assert_ne!(again.device_id.as_deref(), Some(id_a.as_str()));
    assert!(install.store.get(&install.base).unwrap().is_none());
    assert!(install.store.get(&per_origin).unwrap().is_some());
    control.shutdown().await;
}

/// D91: Sign out on one relay leaves another relay's key, tokens and own
/// pin alone, and this relay's next key is a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_out_leaves_another_relays_enrolment_alone() {
    let a = FakePhoenix::start().await;
    let b = FakePhoenix::start().await;
    let install = Install::new(&[&a, &b], a.relay.origin.as_str());
    let control = install.control();
    let on_a = enrol(&control, &a, "AAAA2348").await;
    let key_a = origin_account(&install.base, &a.relay.origin);
    let tokens_a = token_account(&install.base, &a.relay.origin);
    let a_key_bytes = install.store.get(&key_a).unwrap().unwrap().to_vec();
    let a_tokens = install.store.get(&tokens_a).unwrap().unwrap().to_vec();

    // On B this install joins an account whose root is elsewhere, so it
    // can sign out (the last device of an account cannot).
    let root_b = Install::new(&[&b], b.relay.origin.as_str());
    let root_b_control = root_b.control();
    enrol(&root_b_control, &b, "BBBB2348").await;
    control.set_url(b.relay.origin.as_str()).await.unwrap();
    started(&control).await;
    let on_b = join(&root_b_control, &control).await;
    control.sign_out().await.unwrap();
    root_b_control.shutdown().await;
    let after = started(&control).await;
    assert_eq!(after.phase, RelayPhase::SignedOut);
    assert_ne!(after.device_id, on_b.device_id, "B's next key is new");

    assert_eq!(
        install.store.get(&key_a).unwrap().unwrap().to_vec(),
        a_key_bytes,
        "A's key stays"
    );
    assert_eq!(
        install.store.get(&tokens_a).unwrap().unwrap().to_vec(),
        a_tokens,
        "A's tokens stay"
    );
    let own: Vec<String> = install
        .db()
        .relay_own_pins()
        .unwrap()
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    assert_eq!(
        own,
        vec![a.relay.origin.as_str().to_string()],
        "A's pin stays"
    );

    control.set_url(a.relay.origin.as_str()).await.unwrap();
    let back = wait_for(&control, "A ready again", |s| s.ready).await;
    assert_eq!(back.device_id, on_a.device_id);
    control.shutdown().await;
}

/// D91: with no relay URL saved, Remove relay from this device leaves
/// every relay this instance knows: each enrolled one, one that was only
/// started, and one recorded as knowing the pre-#1176 key. Every relay's
/// tokens, pins and own key go, and the instance-wide key too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_with_no_relay_url_leaves_every_relay() {
    let a = FakePhoenix::start().await;
    let b = FakePhoenix::start().await;
    let c = FakePhoenix::start().await;
    let install = Install::new(&[&a, &b, &c], a.relay.origin.as_str());
    let control = install.control();
    enrol(&control, &a, "AAAA2349").await;
    control.set_url(b.relay.origin.as_str()).await.unwrap();
    started(&control).await;
    enrol(&control, &b, "BBBB2349").await;
    // C: started, never enrolled.
    control.set_url(c.relay.origin.as_str()).await.unwrap();
    started(&control).await;
    // D: a relay the migration recorded as knowing the old key, with the
    // old key and tokens in the keychain but no pin left.
    let d = crate::relay::encoding::RelayOrigin::parse("https://d.example.com").unwrap();
    install
        .db()
        .relay_identity_seed_legacy_for_test(d.as_str())
        .unwrap();
    install.store.set(&install.base, b"old key").unwrap();
    install
        .store
        .set(&token_account(&install.base, &d), b"old tokens")
        .unwrap();

    control.set_url("").await.unwrap();
    assert!(control.status().local_account, "own pins on A and B");
    control.remove_here().await.unwrap();

    let origins = [&a.relay.origin, &b.relay.origin, &c.relay.origin, &d];
    for o in origins {
        assert!(
            install
                .store
                .get(&token_account(&install.base, o))
                .unwrap()
                .is_none(),
            "{} tokens",
            o.as_str()
        );
        assert!(
            install
                .store
                .get(&origin_account(&install.base, o))
                .unwrap()
                .is_none(),
            "{} key",
            o.as_str()
        );
    }
    assert!(
        install.store.get(&install.base).unwrap().is_none(),
        "old key"
    );
    let db = install.db();
    assert!(db.relay_pin_origins().unwrap().is_empty(), "every pin");
    assert!(db.relay_identity_schemes().unwrap().is_empty());
    assert!(!control.status().local_account);
    control.shutdown().await;
}
