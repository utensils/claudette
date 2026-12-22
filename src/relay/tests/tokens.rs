//! Token storage, single-flight refresh, reuse handling and device-key
//! recovery (§5.1, §5.4), against the fake relay.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::fake::{FakeRelay, TokenTamper};
use super::vectors::vector_log;
use super::{account, device_b, origin};
use crate::device_identity::{DeviceIdentity, MemoryStore, SecretStore};
use crate::relay::api::{RelayApi, WireTokens};
use crate::relay::error::RelayError;
use crate::relay::tokens::{TokenManager, TokenVault, token_account};

struct Setup {
    relay: FakeRelay,
    store: Arc<MemoryStore>,
    vault_account: String,
    clock: Arc<AtomicU64>,
    tokens: Arc<TokenManager>,
    identity: Arc<DeviceIdentity>,
}

const NOW: u64 = 1_765_300_000_000;

async fn setup(device_bound: bool) -> Setup {
    let relay = FakeRelay::new(origin());
    relay
        .lock()
        .accounts
        .insert(account(), ("Sean".into(), vector_log()));
    let identity = Arc::new(device_b());
    let store = Arc::new(MemoryStore::new());
    let vault_account = token_account("relay-device-identity:0011223344556677", &origin());
    let vault = TokenVault::new(store.clone(), vault_account.clone());
    let api = RelayApi::new(origin(), Arc::new(relay.clone()), 1);
    let clock = Arc::new(AtomicU64::new(NOW));
    let c = clock.clone();
    let tokens = Arc::new(
        TokenManager::load(
            api,
            vault,
            identity.clone(),
            Some(Arc::new(move || c.load(Ordering::SeqCst))),
        )
        .await
        .unwrap(),
    );
    let device = device_bound.then(|| identity.public_identity().ed25519_public);
    let wire = relay.lock().issue_for_test(account(), device);
    tokens.install(wire).await.unwrap();
    if device_bound {
        tokens.set_enrolled_account(account()).await;
    }
    Setup {
        relay,
        store,
        vault_account,
        clock,
        tokens,
        identity,
    }
}

impl super::fake::FakeState {
    pub fn issue_for_test(&mut self, account: uuid::Uuid, device: Option<[u8; 32]>) -> WireTokens {
        let v = self.issue(account, device, None);
        serde_json::from_value(v).unwrap()
    }
}

fn stored(s: &Setup) -> Option<Vec<u8>> {
    s.store
        .get(&s.vault_account)
        .unwrap()
        .map(|z| z.to_vec())
        .filter(|b| !b.is_empty())
}

#[tokio::test]
async fn tokens_are_stored_only_in_the_keychain_item_and_never_shown() {
    let s = setup(true).await;
    let raw = stored(&s).expect("tokens in the keychain item");
    let text = String::from_utf8(raw).unwrap();
    assert!(text.contains("cra_") && text.contains("crr_"));
    assert!(
        s.vault_account
            .starts_with("relay-tokens:0011223344556677:")
    );
    let shown = format!("{:?}", s.tokens);
    assert!(
        !shown.contains("cra_") && !shown.contains("crr_"),
        "{shown}"
    );
}

/// Exactly-once: concurrent callers needing a refresh share one refresh
/// call, so the relay never sees a refresh token twice (which it would
/// treat as theft and answer by revoking the family).
#[tokio::test]
async fn concurrent_callers_refresh_exactly_once() {
    let s = setup(true).await;
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let t = s.tokens.clone();
            tokio::spawn(async move { t.access_token().await })
        })
        .collect();
    let mut got = Vec::new();
    for c in calls {
        got.push(c.await.unwrap().unwrap());
    }
    assert!(got.windows(2).all(|w| w[0] == w[1]));
    let st = s.relay.lock();
    assert_eq!(st.refresh_calls, 1);
    assert!(st.revoked_families.is_empty());
}

#[tokio::test]
async fn rotated_pair_is_persisted_before_use() {
    let s = setup(true).await;
    let before = stored(&s).unwrap();
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    let token = s.tokens.access_token().await.unwrap();
    let after = String::from_utf8(stored(&s).unwrap()).unwrap();
    assert_ne!(before, after.as_bytes());
    assert!(after.contains(token.expose()));
}

/// §5.1: a reused refresh token gets 401 `refresh_reused`; the client
/// discards its tokens and, being enrolled, re-issues with its key (§5.4).
#[tokio::test]
async fn refresh_reuse_discards_tokens_and_recovers_with_the_device_key() {
    let s = setup(true).await;
    // Someone (a thief, or a crashed earlier process) used the token.
    for r in s.relay.lock().refresh.values_mut() {
        r.consumed = true;
    }
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    let token = s.tokens.access_token().await.unwrap();
    let st = s.relay.lock();
    assert_eq!(st.refresh_calls, 1);
    assert_eq!(st.token_device_calls, 1);
    assert!(!st.revoked_families.is_empty(), "relay revoked the family");
    let rec = st.access.get(token.expose()).unwrap();
    assert_eq!(
        rec.device,
        Some(s.identity.public_identity().ed25519_public)
    );
    drop(st);
    let after = String::from_utf8(stored(&s).unwrap()).unwrap();
    assert!(after.contains(token.expose()));
}

#[tokio::test]
async fn refresh_failure_before_enrolment_requires_sign_in() {
    let s = setup(false).await;
    for r in s.relay.lock().refresh.values_mut() {
        r.consumed = true;
    }
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    assert_eq!(
        s.tokens.access_token().await.unwrap_err(),
        RelayError::SignInRequired
    );
    assert!(stored(&s).is_none(), "dead tokens are discarded");
    assert_eq!(s.relay.lock().token_device_calls, 0);
}

#[tokio::test]
async fn revoked_device_gets_a_typed_error_on_recovery() {
    let s = setup(true).await;
    let me = s.identity.public_identity().ed25519_public;
    {
        let mut st = s.relay.lock();
        st.revoked_devices.insert(me);
        for r in st.refresh.values_mut() {
            r.consumed = true;
        }
    }
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    assert_eq!(
        s.tokens.access_token().await.unwrap_err(),
        RelayError::DeviceRevoked
    );
}

#[tokio::test]
async fn a_stale_401_does_not_rotate_twice() {
    let s = setup(true).await;
    let old = s.tokens.access_token().await.unwrap();
    let fresh = s.tokens.after_unauthorized(&old).await.unwrap();
    assert_ne!(old, fresh);
    // A second caller that also saw the old token gets the fresh one.
    assert_eq!(s.tokens.after_unauthorized(&old).await.unwrap(), fresh);
    assert_eq!(s.relay.lock().refresh_calls, 1);
}

#[tokio::test]
async fn revoke_this_device_forgets_tokens_locally_and_remotely() {
    let s = setup(true).await;
    s.tokens.revoke_this_device().await.unwrap();
    assert!(stored(&s).is_none());
    assert!(!s.relay.lock().revoked_families.is_empty());
}

#[tokio::test]
async fn revoke_all_devices_signs_op_2_and_reissues_own_tokens() {
    let s = setup(true).await;
    s.tokens.revoke_all_devices().await.unwrap();
    // Re-issued with the device key; the new token works.
    let t = s.tokens.access_token().await.unwrap();
    assert!(s.relay.lock().access.contains_key(t.expose()));
    assert_eq!(s.relay.lock().token_device_calls, 1);
}

/// A refresh answered with another account's tokens is refused, and the
/// foreign pair is never used or stored.
#[tokio::test]
async fn refreshed_tokens_for_another_account_are_refused() {
    let s = setup(true).await;
    let before = stored(&s);
    let other = uuid::Uuid::parse_str("0190f5a2-0000-7000-8000-00000000beef").unwrap();
    s.relay.lock().tamper_tokens = Some(TokenTamper::Account(other));
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    assert_eq!(
        s.tokens.access_token().await.unwrap_err(),
        RelayError::Protocol("refreshed tokens are for another account".into())
    );
    assert_eq!(stored(&s), before);
}

/// A refresh answered with tokens bound to another device is refused.
#[tokio::test]
async fn refreshed_tokens_bound_to_another_device_are_refused() {
    let s = setup(true).await;
    let before = stored(&s);
    let m = super::device_mallory().public_identity().ed25519_public;
    s.relay.lock().tamper_tokens = Some(TokenTamper::Device(Some(m)));
    s.clock.store(NOW + 2 * 3_600_000, Ordering::SeqCst);
    assert_eq!(
        s.tokens.access_token().await.unwrap_err(),
        RelayError::Protocol("tokens are bound to another device".into())
    );
    assert_eq!(stored(&s), before);
}

/// Tokens re-issued with the device key (§5.4) must be bound to this
/// device and account; unbound or foreign ones are refused.
#[tokio::test]
async fn reissued_tokens_not_bound_to_this_device_are_refused() {
    let s = setup(true).await;
    s.tokens.discard().await.unwrap();
    for tamper in [
        TokenTamper::Device(None),
        TokenTamper::Device(Some(
            super::device_mallory().public_identity().ed25519_public,
        )),
        TokenTamper::Account(
            uuid::Uuid::parse_str("0190f5a2-0000-7000-8000-00000000beef").unwrap(),
        ),
    ] {
        s.relay.lock().tamper_tokens = Some(tamper);
        assert_eq!(
            s.tokens
                .reissue_with_device_key(account())
                .await
                .unwrap_err(),
            RelayError::Protocol("re-issued tokens are not bound to this device".into())
        );
        assert_eq!(stored(&s), None);
    }
}
