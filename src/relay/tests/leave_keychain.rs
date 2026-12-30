//! Leaving a relay when the OS keychain refuses to delete (#1417): "Remove
//! relay from this device" removes everything else and says what may
//! remain, and a Sign out that stopped there has a way out (#1426).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use zeroize::Zeroizing;

use super::control::{Device, device, join, relaunch, root, wait_for};
use super::fake::FakePhoenix;
use crate::db::Database;
use crate::device_identity::{IdentityError, MemoryStore, SecretStore};
use crate::relay::RelayError;
use crate::relay::client::{SETTING_ENABLED, SETTING_URL};
use crate::relay::control::{RelayControl, RelayPhase, RemovalOffer, code};
use crate::relay::identities::origin_account;
use crate::relay::tokens::token_account;

/// A keychain that can refuse to delete, as macOS does for an item another
/// build made (#1417: it still reads), or refuse to open at all.
#[derive(Default)]
pub(super) struct StubbornStore {
    items: MemoryStore,
    keeps_items: AtomicBool,
    closed: AtomicBool,
}

impl StubbornStore {
    pub(super) fn keep_items(&self, on: bool) {
        self.keeps_items.store(on, Ordering::SeqCst);
    }

    fn close(&self, on: bool) {
        self.closed.store(on, Ordering::SeqCst);
    }

    /// What building the client's dependencies does first.
    pub(super) fn open(&self) -> Result<(), RelayError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(IdentityError::KeychainUnavailable("no keychain".into()).into());
        }
        Ok(())
    }
}

impl SecretStore for StubbornStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError> {
        self.items.get(account)
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError> {
        self.items.set(account, secret)
    }

    fn delete(&self, account: &str) -> Result<(), IdentityError> {
        if self.keeps_items.load(Ordering::SeqCst) {
            return Err(IdentityError::Keychain(
                "Invalid attempt to change the owner of this item.".into(),
            ));
        }
        self.items.delete(account)
    }
}

/// The device's key and tokens for the fake relay: whether each is stored.
fn stored(phoenix: &FakePhoenix, d: &Device) -> (bool, bool) {
    let origin = &phoenix.relay.origin;
    let has = |item: String| d.store.get(&item).unwrap().is_some();
    (
        has(origin_account(&d.identity_account, origin)),
        has(token_account(&d.identity_account, origin)),
    )
}

/// Everything the removal deletes outside the keychain is gone.
fn assert_removed(d: &Device, control: &RelayControl) {
    let s = control.status();
    assert_eq!(s.phase, RelayPhase::Off);
    assert!(s.account.is_none());
    assert!(!s.local_account);
    assert_eq!(s.removal_offer, None);
    let db = Database::open(&d.db_path).unwrap();
    assert!(db.relay_own_pins().unwrap().is_empty());
    assert!(db.relay_pin_origins().unwrap().is_empty());
    assert_eq!(db.get_app_setting(SETTING_URL).unwrap(), None);
    assert_eq!(db.get_app_setting(SETTING_ENABLED).unwrap(), None);
}

fn error_code(control: &RelayControl) -> Option<String> {
    control.status().error.map(|e| e.code)
}

async fn turn_on(phoenix: &FakePhoenix, control: &Arc<RelayControl>) {
    control
        .set_url(phoenix.relay.origin.as_str())
        .await
        .unwrap();
    control.set_enabled(true).await.unwrap();
}

/// The removal finishes and says the items may remain. Adding the relay
/// back then finds the old key: the relay refuses it both ways in, nothing
/// is enrolled, and the removal is offered again. Once the keychain lets
/// go, that removal ends it with a new key.
#[tokio::test]
async fn a_removal_the_keychain_refuses_still_removes_the_rest() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c1c1c1c1c1c1c1c1").await;
    let b = join(&phoenix, &a, "c2c2c2c2c2c2c2c2", "Laptop").await;
    let old_id = b.control.status().device_id;
    let old_key = b.stored_key(&phoenix);
    b.store.keep_items(true);

    b.control.remove_here().await.unwrap();

    assert_removed(&b, &b.control);
    assert_eq!(
        error_code(&b.control).as_deref(),
        Some(code::KEYCHAIN_ITEM_LEFT)
    );
    assert_eq!(stored(&phoenix, &b), (true, true), "both items remain");

    // As at the next app start.
    let again = relaunch(&phoenix, &b, "Laptop");
    turn_on(&phoenix, &again).await;
    let s = again.status();
    assert_eq!(
        s.phase,
        RelayPhase::SignedOut,
        "the old tokens sign in nobody"
    );
    assert_eq!(s.device_id, old_id, "the key left behind is found again");
    assert!(!s.local_account);

    // By code.
    let ticket = a.control.create_ticket(false).await.unwrap();
    let err = again.redeem(&ticket.ticket.code).await.unwrap_err();
    assert_eq!(err.code, "device_known", "{err:?}");
    assert!(again.status().local_account, "the removal is offered");

    // Still refused: the same honest answer.
    again.remove_here().await.unwrap();
    assert_removed(&b, &again);
    assert_eq!(
        error_code(&again).as_deref(),
        Some(code::KEYCHAIN_ITEM_LEFT)
    );

    // With an invite, as the first device of a new account.
    turn_on(&phoenix, &again).await;
    phoenix.relay.lock().invites.insert("KQMX2399".into());
    let err = again
        .sign_in_with_invite("KQMX2399", "Sean")
        .await
        .unwrap_err();
    assert_eq!(err.code, "device_known", "{err:?}");
    assert!(again.status().local_account, "the removal is offered");
    assert_eq!(b.stored_key(&phoenix), old_key, "the key is never replaced");

    b.store.keep_items(false);
    again.remove_here().await.unwrap();
    assert_removed(&b, &again);
    assert_eq!(error_code(&again), None, "deleted, so no notice");
    assert_eq!(stored(&phoenix, &b), (false, false));
    turn_on(&phoenix, &again).await;
    assert_ne!(again.status().device_id, old_id, "a new key");
    let ticket = a.control.create_ticket(false).await.unwrap();
    again.redeem(&ticket.ticket.code).await.unwrap();
    again.shutdown().await;
    a.control.shutdown().await;
}

/// The keychain does not open at all (no Secret Service, say).
#[tokio::test]
async fn a_removal_without_a_keychain_still_removes_the_rest() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c3c3c3c3c3c3c3c3").await;
    a.store.close(true);

    a.control.remove_here().await.unwrap();

    assert_removed(&a, &a.control);
    assert_eq!(
        error_code(&a.control).as_deref(),
        Some(code::KEYCHAIN_ITEM_LEFT)
    );
    assert_eq!(stored(&phoenix, &a), (true, true));

    // The relay stays on record, so a removal with no relay URL saved
    // finds the items again.
    a.store.close(false);
    a.control.remove_here().await.unwrap();
    assert_eq!(error_code(&a.control), None);
    assert_eq!(stored(&phoenix, &a), (false, false));
}

/// An install from before #1176 keeps its one old key under another item.
/// Left behind, it is not used again: the relay's next key is its own.
#[tokio::test]
async fn a_pre_1176_key_left_behind_is_not_used_again() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c4c4c4c4c4c4c4c4").await;
    let b = device(&phoenix, "c5c5c5c5c5c5c5c5", "Laptop");
    Database::open(&b.db_path)
        .unwrap()
        .relay_identity_seed_legacy_for_test(phoenix.relay.origin.as_str())
        .unwrap();
    b.control.start().await.unwrap();
    let old_id = b.control.status().device_id;
    assert!(b.store.get(&b.identity_account).unwrap().is_some());
    b.store.keep_items(true);

    b.control.remove_here().await.unwrap();

    assert_eq!(
        error_code(&b.control).as_deref(),
        Some(code::KEYCHAIN_ITEM_LEFT)
    );
    assert!(b.store.get(&b.identity_account).unwrap().is_some());
    turn_on(&phoenix, &b.control).await;
    assert_ne!(b.control.status().device_id, old_id, "a key of its own");
    let ticket = a.control.create_ticket(false).await.unwrap();
    b.control.redeem(&ticket.ticket.code).await.unwrap();
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// The relay took the sign-out, then the keychain refused the wipe. The
/// client is stopped by then. The removal is offered at once, a second Sign
/// out does the wipe instead of failing for want of a client, and neither
/// asks the relay to revoke again.
#[tokio::test]
async fn a_sign_out_stopped_by_the_keychain_has_a_way_out() {
    for retry_works in [true, false] {
        let phoenix = FakePhoenix::start().await;
        let a = root(&phoenix, "c6c6c6c6c6c6c6c6").await;
        let b = join(&phoenix, &a, "c7c7c7c7c7c7c7c7", "Laptop").await;
        let before = b.control.status();
        let old_id = before.device_id.clone();
        let id = super::control::device_bytes(&before);
        b.store.keep_items(true);

        for attempt in 0..2 {
            let err = b.control.sign_out().await.unwrap_err();
            assert_eq!(err.code, code::KEYCHAIN, "attempt {attempt}: {err:?}");
            let s = b.control.status();
            assert!(s.local_account, "attempt {attempt}");
            assert_eq!(
                s.removal_offer,
                Some(RemovalOffer::SignOutUnfinished),
                "attempt {attempt}"
            );
            assert_eq!(stored(&phoenix, &b), (true, true), "attempt {attempt}");
        }

        if retry_works {
            b.store.keep_items(false);
            b.control.sign_out().await.unwrap();
            let s = wait_for(&b.control, "restarted", |s| s.device_id.is_some()).await;
            assert_eq!(s.phase, RelayPhase::SignedOut);
            assert_ne!(s.device_id, old_id, "the key is replaced");
            assert!(s.error.is_none(), "{:?}", s.error);
            assert!(!s.local_account);
            assert_eq!(s.removal_offer, None);
        } else {
            b.control.remove_here().await.unwrap();
            assert_removed(&b, &b.control);
            assert_eq!(
                error_code(&b.control).as_deref(),
                Some(code::KEYCHAIN_ITEM_LEFT)
            );
        }
        let topic = format!("device:{}", crate::relay::encoding::b64(&id));
        let revokes = (phoenix.relay.lock().pushes.iter())
            .filter(|(t, event, _)| *t == topic && event == "device_log_append")
            .count();
        assert_eq!(revokes, 1, "the relay is not asked to revoke again");
        b.control.shutdown().await;
        a.control.shutdown().await;
    }
}

/// A sign-out that finished leaves nothing that a later Sign out, from a new
/// enrolment, could mistake for an unfinished one: that one revokes.
#[tokio::test]
async fn a_new_enrolment_signs_out_through_the_relay_again() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c8c8c8c8c8c8c8c8").await;
    let b = join(&phoenix, &a, "c9c9c9c9c9c9c9c9", "Laptop").await;
    b.store.keep_items(true);
    b.control.sign_out().await.unwrap_err();
    // The user deletes the items by hand and adds the device again.
    b.store.keep_items(false);
    for item in [
        origin_account(&b.identity_account, &phoenix.relay.origin),
        token_account(&b.identity_account, &phoenix.relay.origin),
    ] {
        b.store.delete(&item).unwrap();
    }
    b.control.start().await.unwrap();
    super::control::enrol_with_code(&a, &b.control).await;
    assert_eq!(b.control.status().removal_offer, None);
    let id = super::control::device_bytes(&b.control.status());

    b.control.sign_out().await.unwrap();

    assert!(
        phoenix.relay.lock().revoked_devices.contains(&id),
        "the relay was asked"
    );
    b.control.shutdown().await;
    a.control.shutdown().await;
}
