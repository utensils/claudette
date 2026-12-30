//! Taking this device off the relay: Sign out (a self-revoke, §6.5), "Remove
//! relay from this device" (D63), and what a `device_revoked` push does.

use std::sync::Arc;

use uuid::Uuid;

use super::error::{RelayUiError, code};
use super::status::{RemovalOffer, StopView};
use super::{RelayControl, State, db_error, open_db, origin};
use crate::device_identity::{IdentityError, SecretStore};
use crate::relay::channels::ControlLink;
use crate::relay::device_log::{DeviceRecord, Pin, RevokeReason};
use crate::relay::encoding::b64_decode_fixed;
use crate::relay::{
    RelayClient, RelayError, SETTING_ENABLED, SETTING_URL, direct_connections_enabled,
};

/// What is left of a sign-out, or of a device the relay refuses, in this
/// run. It only offers the removal; nothing here deletes anything.
#[derive(Debug, Default)]
pub(super) struct Leaving {
    /// A sign-out is running: what the relay does meanwhile is expected.
    signing_out: bool,
    /// A sign-out was accepted and its wipe here did not finish. It outlives
    /// the client, which the wipe stopped first.
    wipe_failed: bool,
    /// An own pin shows the running client's key revoked.
    revoked_here: bool,
    /// The relay says this device was revoked; the pin does not show it.
    refused: bool,
}

impl Leaving {
    /// The client these were about is stopped.
    pub(super) fn client_gone(&mut self) {
        self.revoked_here = false;
        self.refused = false;
    }
}

/// See [`super::RelayStatus::removal_offer`].
pub(super) fn removal_offer(st: &State) -> Option<RemovalOffer> {
    let leaving = &st.leaving;
    if leaving.signing_out {
        return None;
    }
    if leaving.wipe_failed || leaving.revoked_here {
        return Some(RemovalOffer::SignOutUnfinished);
    }
    let stopped = st.live && st.stop_reason == Some(StopView::DeviceRevoked);
    (leaving.refused || stopped).then_some(RemovalOffer::Refused)
}

/// Keychain items that may still be there after a removal.
struct LeftItems {
    /// Their accounts (names, never contents); empty if the keychain did not
    /// open, so nobody asked.
    accounts: Vec<String>,
    why: String,
}

/// Delete `items` from the keychain. With `keep_going`, every item is tried
/// and the refused ones are returned; without it, the first refusal is the
/// error and later items stay.
fn delete_items(
    store: &dyn SecretStore,
    items: &[String],
    keep_going: bool,
) -> Result<Option<LeftItems>, IdentityError> {
    let mut left: Option<LeftItems> = None;
    for item in items {
        // Deleting an identity item is otherwise never done: the client
        // using it was just stopped, and the next start creates a new key.
        match store.delete(item) {
            Ok(()) => {}
            Err(e) if keep_going => left
                .get_or_insert_with(|| LeftItems {
                    accounts: Vec::new(),
                    why: e.to_string(),
                })
                .accounts
                .push(item.clone()),
            Err(e) => return Err(e),
        }
    }
    Ok(left)
}

/// This device's user starts to take it off the relay here, so the
/// revocation that follows is not reported as news. `None`: no socket.
async fn set_leaving(client: &RelayClient) -> Option<ControlLink> {
    let link = client.channels().await.ok()?.link();
    link.set_leaving();
    Some(link)
}

/// Whether this device's verified own pin shows it revoked. The relay's
/// word (a push, a refused token, a close code) is never enough.
pub(crate) fn revoked_in_pin(client: &RelayClient) -> bool {
    let Ok(me) = b64_decode_fixed::<32>("device_id", &client.device_id()) else {
        return false;
    };
    matches!(client.own_pin(), Ok(Some(pin)) if pin.log().state().active_device(&me).is_none())
}

/// Whether `pin`'s log added `client`'s key and revoked it since.
fn shows_revoked(pin: &Pin, client: &RelayClient) -> bool {
    let Ok(me) = b64_decode_fixed::<32>("device_id", &client.device_id()) else {
        return false;
    };
    pin.log().state().active_device(&me).is_none()
        && pin
            .log()
            .entries()
            .iter()
            .any(|e| DeviceRecord::parse(&e.record).is_ok_and(|r| r.subject == me))
}

impl RelayControl {
    /// Sign out: revoke this device in the account's log, then forget the
    /// account here and replace this device's key, so it can enrol again
    /// (§6.3 rule 7 never re-adds a revoked key). If the relay refuses this
    /// device (`not_connected`, `closed` or `device_revoked`), nothing is
    /// forgotten and the error is returned: the UI then offers
    /// [`Self::remove_here`].
    ///
    /// Two states finish here without the relay: a running client whose pin
    /// already shows this device revoked (the entry was acknowledged but the
    /// wipe never began), and a wipe that failed earlier in this run
    /// ([`Leaving::wipe_failed`]). After a restart the client takes no
    /// account from such a pin, and [`Self::remove_here`] clears what is
    /// left; [`super::RelayStatus::removal_offer`] says so.
    pub async fn sign_out(self: &Arc<Self>) -> Result<(), RelayUiError> {
        // The relay took this device's revocation earlier in this run, and
        // the wipe that followed stopped the client: only the wipe is left.
        let unfinished = {
            let st = self.lock();
            st.leaving.wipe_failed.then(|| st.url.clone())
        };
        if let Some(url) = unfinished {
            return self.wipe_here(&url, false).await;
        }
        let client = self.client()?;
        self.leave_account(client, RevokeReason::Retired).await
    }

    /// Whether `client` still runs the state. Once the relay was turned off,
    /// removed or switched, the state belongs to what replaced it.
    fn is_current(&self, client: &Arc<RelayClient>) -> bool {
        matches!(&self.lock().client, Some(c) if Arc::ptr_eq(c, client))
    }

    /// [`Self::fail`] for an action of `client`: the error goes to its caller
    /// only if `client` was replaced meanwhile.
    fn fail_of(&self, client: &Arc<RelayClient>, e: impl Into<RelayUiError>) -> RelayUiError {
        if self.is_current(client) {
            self.fail(e)
        } else {
            e.into()
        }
    }

    /// "Remove relay from this device" (D63): user-initiated and local,
    /// with no relay round trip, so it works offline or after the relay
    /// refused this device. Stops the host and client, deletes this
    /// device's key and its tokens for the relay, drops the own pin and
    /// resets the relay settings. The next enrolment makes a new key under
    /// the same keychain account. The device stays listed in the account
    /// until another device removes it. Nothing relay-triggered calls this.
    ///
    /// A keychain that refuses does not stop it (#1417): the rest is
    /// removed, and [`super::RelayStatus::error`] then says that the items
    /// may remain ([`code::KEYCHAIN_ITEM_LEFT`]). A key left behind is found
    /// again by the next start on that relay, which refuses to enrol it
    /// ([`super::refused_key`]); that offers this removal once more.
    pub async fn remove_here(self: &Arc<Self>) -> Result<(), RelayUiError> {
        let (client, url) = {
            let st = self.lock();
            (st.client.clone(), st.url.clone())
        };
        if let Some(client) = client {
            set_leaving(&client).await;
        }
        self.wipe_here(&url, true).await
    }

    /// Stop everything, then delete the device key and tokens for the relay
    /// at `url` and every pin on it (each relay has its own key, #1176; with
    /// an empty `url`, every relay's); with `reset_settings`, also the relay
    /// settings.
    ///
    /// `url` is the relay the user chose to leave. Another one may have been
    /// saved while this waited for its turn: that one keeps its client, its
    /// data and its settings.
    ///
    /// The keychain goes first. If it refuses a sign-out,
    /// nothing else is deleted: a retry finds the same state, and the user
    /// can choose the removal. The removal (`reset_settings`) is that way
    /// out, so it goes on and reports what may remain.
    async fn wipe_here(
        self: &Arc<Self>,
        url: &str,
        reset_settings: bool,
    ) -> Result<(), RelayUiError> {
        let restart = {
            let _guard = self.lifecycle.lock().await;
            // The URL changes only under the lifecycle lock.
            let configured = origin::same_relay(&self.lock().url, url);
            if configured {
                self.teardown().await;
                if !reset_settings {
                    self.lock().leaving.wipe_failed = true;
                }
            } else if url.is_empty() {
                // "Every relay" was chosen with none saved; one is now.
                return Err(RelayUiError::new(
                    code::NOT_CONNECTED,
                    "a relay was set up meanwhile; nothing was removed",
                ));
            }
            let fail = |e: RelayUiError| if configured { self.fail(e) } else { e };
            let db = open_db(&self.db_path)?;
            let unasked = |why| LeftItems {
                accounts: Vec::new(),
                why,
            };
            let (deps, mut left) = match (self.deps)() {
                Ok(deps) => (Some(deps), None),
                // No keychain to ask, so nothing in it was deleted.
                Err(e) if reset_settings => (None, Some(unasked(e.to_string()))),
                Err(e) => return Err(fail(e.into())),
            };
            let instance = deps.as_ref().map(|d| d.identity_account.as_str());
            let departure = origin::departure(&db, instance, url)?;
            if let Some(deps) = deps {
                let items = departure.keychain_items.clone();
                let deleted = tokio::task::spawn_blocking(move || {
                    delete_items(deps.store.as_ref(), &items, reset_settings)
                })
                .await;
                match deleted {
                    Ok(Ok(items)) => left = items,
                    Ok(Err(e)) => return Err(fail(RelayError::from(e).into())),
                    Err(e) if reset_settings => left = Some(unasked(e.to_string())),
                    Err(e) => {
                        return Err(fail(RelayUiError::new(code::KEYCHAIN, e.to_string())));
                    }
                }
            }
            if let Some(LeftItems { accounts, why }) = &left {
                tracing::warn!(target: "claudette::relay", ?accounts, %why, "removing the relay left its keychain items behind");
            }
            // Every pin on those relays goes, teammates' too, with what this
            // device learned about them (expected fingerprints, refusals,
            // quarantined teams): a teammate pinned as another account
            // would otherwise block enrolling into that account later.
            // `relay_pages` rows are kept on purpose: a published page
            // stays live on the relay until it expires, and its row is how
            // this device names it for an unpublish once it enrols in that
            // account again, under its new identity (any device of the
            // account can unpublish it too).
            origin::forget(&db, &departure, reset_settings, left.is_some())?;
            if reset_settings && configured {
                let keys = [SETTING_URL, SETTING_ENABLED]
                    .into_iter()
                    .chain(origin::PER_RELAY_SETTINGS.iter().copied());
                for key in keys {
                    db.delete_app_setting(key).map_err(db_error)?;
                }
                let mut st = self.lock();
                st.enabled = false;
                st.url.clear();
                st.direct = direct_connections_enabled(&db);
            }
            let mut st = self.lock();
            let notice = left.map(|LeftItems { why, .. }| {
                RelayUiError::new(
                    code::KEYCHAIN_ITEM_LEFT,
                    format!(
                        "the relay was removed from this device, but its key or tokens may \
                         still be in the OS keychain: {why}"
                    ),
                )
            });
            if configured || notice.is_some() {
                st.error = notice;
            }
            if configured {
                st.key_known = false;
                st.leaving.wipe_failed = false;
            }
            configured && !reset_settings && st.enabled && !st.url.is_empty()
        };
        self.publish();
        if restart {
            self.start().await?;
        }
        Ok(())
    }

    pub(super) async fn leave_account(
        self: &Arc<Self>,
        client: Arc<RelayClient>,
        reason: RevokeReason,
    ) -> Result<(), RelayUiError> {
        self.lock().leaving.signing_out = true;
        let left = self.revoke_and_wipe(client, reason).await;
        self.lock().leaving.signing_out = false;
        if left.is_err() {
            // Now the status may offer the removal.
            self.publish();
        }
        left
    }

    async fn revoke_and_wipe(
        self: &Arc<Self>,
        client: Arc<RelayClient>,
        reason: RevokeReason,
    ) -> Result<(), RelayUiError> {
        let account = client.own_account();
        if account.is_some() {
            let me = b64_decode_fixed::<32>("device_id", &client.device_id())
                .map_err(|e| self.fail_of(&client, RelayError::from(e)))?;
            // Only the pin decides. It shows this device revoked once the
            // relay acknowledged the entry this device signed (the client
            // then extends the pin with it; the acknowledgement is the
            // relay's claim, §6.5), or once a fetched log did. A pin that
            // already shows it is a sign-out that stopped before the wipe
            // began: no round trip, the relay refuses this device by now.
            // A `device_revoked` the pin does not show (the relay refusing
            // this device's tokens), a closed socket or any other error is
            // an error, not success.
            if !revoked_in_pin(&client) {
                self.wait_joined(&client).await?;
                let link = set_leaving(&client).await;
                let sent = client.revoke_device(me, reason).await;
                if !revoked_in_pin(&client) {
                    if let Some(l) = link {
                        l.leaving_failed();
                    }
                    let e = sent.err().unwrap_or_else(|| {
                        RelayError::Protocol("the revocation is not in the device log".into())
                    });
                    return Err(self.fail_of(&client, e));
                }
            }
            return self.wipe_here(client.origin().as_str(), false).await;
        }
        // Pre-enrolment tokens of a sign-in that never finished.
        let _guard = self.lifecycle.lock().await;
        if self.is_current(&client) {
            self.forget_locked(&client, None).await;
        } else {
            let _ = client.revoke_tokens().await;
        }
        Ok(())
    }

    /// Drop the own account on this device (after it was revoked, or the
    /// user left). The caller holds the lifecycle lock, and `client` is the
    /// current one.
    async fn forget_locked(&self, client: &RelayClient, account: Option<Uuid>) {
        self.go_offline().await;
        match account {
            Some(a) => {
                if let Err(e) = client.forget_account(a).await {
                    self.lock().error = Some(e.into());
                }
            }
            // Pre-enrolment tokens of a sign-in that never finished.
            None => {
                let _ = client.revoke_tokens().await;
            }
        }
        self.publish();
    }

    /// The relay pushed `device_revoked` for this device. The push alone
    /// is not trusted: the pin is forgotten only if the verified own log
    /// shows this device revoked. Otherwise the device goes offline with
    /// the error shown and keeps its pin.
    pub(super) async fn on_revoked_push(&self, client: &Arc<RelayClient>) {
        let account = client.own_account();
        let link = client.channels().await.ok().map(|c| c.link());
        // `DeviceRevoked` also comes from the relay refusing tokens, so
        // only the verified pin counts.
        let confirmed = matches!(
            client.refresh_own_log().await,
            Err(RelayError::DeviceRevoked)
        ) && revoked_in_pin(client);
        let _guard = self.lifecycle.lock().await;
        // The relay sends this push for a sign-out too. If the sign-out
        // finished first, `client` is gone and the state belongs to its
        // successor: nothing here may take that offline or mark it.
        if !self.is_current(client) {
            return;
        }
        // The user's own sign-out is no news; it reports its own failure.
        if !link.is_some_and(|l| l.is_leaving()) {
            self.lock().error = Some(RelayError::DeviceRevoked.into());
        }
        if confirmed {
            self.forget_locked(client, account).await;
            return;
        }
        // A pin that shows it without a fetched log to match is this
        // device's own sign-out, still to finish ([`Self::leave_account`]).
        if !revoked_in_pin(client) {
            tracing::warn!(
                target: "claudette::relay",
                "the relay says this device was revoked but the verified device log does not; keeping the account"
            );
        }
        self.go_offline().await;
        {
            let mut st = self.lock();
            st.leaving.revoked_here = revoked_in_pin(client);
            st.leaving.refused = !st.leaving.revoked_here;
        }
        self.publish();
    }

    /// After a start that found no own account: whether that is because an
    /// own pin on this relay shows the client's key revoked, as after a
    /// sign-out that stopped before its wipe. Such a key can never enrol
    /// again (§6.3 rule 7). The pin is this device's verified copy, not the
    /// relay's word. A failed read offers nothing.
    pub(super) fn note_revoked_here(&self, client: &RelayClient) {
        let revoked = open_db(&self.db_path)
            .and_then(|db| db.relay_own_pins().map_err(db_error))
            .unwrap_or_default()
            .iter()
            .filter(|(origin, _)| origin == client.origin().as_str())
            .filter_map(|(_, account)| Uuid::parse_str(account).ok())
            .any(|account| {
                matches!(client.pin(account), Ok(Some(pin)) if shows_revoked(&pin, client))
            });
        self.lock().leaving.revoked_here = revoked;
    }
}
