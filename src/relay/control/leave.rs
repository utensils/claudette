//! Taking this device off the relay: Sign out (a self-revoke, §6.5), "Remove
//! relay from this device" (D63), and what a `device_revoked` push does.

use std::sync::Arc;

use uuid::Uuid;

use super::error::{RelayUiError, code};
use super::{RelayControl, db_error, open_db, origin};
use crate::relay::channels::ControlLink;
use crate::relay::device_log::RevokeReason;
use crate::relay::encoding::b64_decode_fixed;
use crate::relay::{
    RelayClient, RelayError, SETTING_ENABLED, SETTING_URL, direct_connections_enabled,
};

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

impl RelayControl {
    /// Sign out: revoke this device in the account's log, then forget the
    /// account here and replace this device's key, so it can enrol again
    /// (§6.3 rule 7 never re-adds a revoked key). If the relay refuses this
    /// device (`not_connected`, `closed` or `device_revoked`), nothing is forgotten
    /// and the error is returned: the UI then offers [`Self::remove_here`].
    /// The exception is a running client whose pin already shows this
    /// device revoked (the entry was acknowledged but the wipe never
    /// began): that finishes here without the relay. A wipe that began and
    /// failed has already stopped the client, and after a restart the
    /// client takes no account from such a pin; in both cases
    /// [`Self::remove_here`] clears what is left.
    pub async fn sign_out(self: &Arc<Self>) -> Result<(), RelayUiError> {
        self.leave_account(RevokeReason::Retired).await
    }

    /// "Remove relay from this device" (D63): user-initiated and local,
    /// with no relay round trip, so it works offline or after the relay
    /// refused this device. Stops the host and client, deletes this
    /// device's key and its tokens for the relay, drops the own pin and
    /// resets the relay settings. The next enrolment makes a new key under
    /// the same keychain account. The device stays listed in the account
    /// until another device removes it. Nothing relay-triggered calls this.
    pub async fn remove_here(self: &Arc<Self>) -> Result<(), RelayUiError> {
        let client = self.lock().client.clone();
        if let Some(client) = client {
            set_leaving(&client).await;
        }
        self.wipe_here(true).await
    }

    /// Stop everything, then delete the configured relay's device key and
    /// tokens and every pin on it (each relay has its own key, #1176; with
    /// no relay URL saved, every relay's); with `reset_settings`, also the
    /// relay settings. The keychain goes first: if it fails, nothing else is
    /// deleted, so a retry finds the same state (keeping the old key would
    /// leave a device that can never enrol again).
    async fn wipe_here(self: &Arc<Self>, reset_settings: bool) -> Result<(), RelayUiError> {
        let restart = {
            let _guard = self.lifecycle.lock().await;
            self.teardown().await;
            let db = open_db(&self.db_path)?;
            let deps = (self.deps)().map_err(|e| self.fail(e))?;
            let url = self.lock().url.clone();
            let departure = origin::departure(&db, &deps.identity_account, &url)?;
            let store = Arc::clone(&deps.store);
            let items = departure.keychain_items.clone();
            tokio::task::spawn_blocking(move || {
                // Deleting an identity item is otherwise never done: the
                // client using it was just stopped, and the next start
                // creates a new key.
                items.iter().try_for_each(|item| store.delete(item))
            })
            .await
            .map_err(|e| self.fail(RelayUiError::new(code::KEYCHAIN, e.to_string())))?
            .map_err(|e| self.fail(RelayError::from(e)))?;
            // Every pin on those relays goes, teammates' too, with what this
            // device learned about them (expected fingerprints, refusals,
            // quarantined teams): a teammate pinned as another account
            // would otherwise block enrolling into that account later.
            // `relay_pages` rows are kept on purpose: a published page
            // stays live on the relay until it expires, and its row is how
            // this device names it for an unpublish once it enrols in that
            // account again, under its new identity (any device of the
            // account can unpublish it too).
            origin::forget(&db, &departure, reset_settings)?;
            if reset_settings {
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
            st.error = None;
            st.key_known = false;
            !reset_settings && st.enabled && !st.url.is_empty()
        };
        self.publish();
        if restart {
            self.start().await?;
        }
        Ok(())
    }

    pub(super) async fn leave_account(
        self: &Arc<Self>,
        reason: RevokeReason,
    ) -> Result<(), RelayUiError> {
        let client = self.client()?;
        let account = client.own_account();
        if account.is_some() {
            let me = b64_decode_fixed::<32>("device_id", &client.device_id())
                .map_err(|e| self.fail(RelayError::from(e)))?;
            // Only the pin decides. It shows this device revoked once the
            // relay acknowledged the entry this device signed (the client
            // then extends the pin with it; the acknowledgement is the
            // relay's claim, §6.5), or once a fetched log did. A pin that
            // already shows it is a sign-out that stopped before the wipe
            // began: no round trip, the relay refuses this device by now. A `device_revoked` the pin does not show
            // (the relay refusing this device's tokens), a closed socket
            // or any other error is an error, not success.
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
                    return Err(self.fail(e));
                }
            }
            return self.wipe_here(false).await;
        }
        self.forget_here(&client, account).await;
        Ok(())
    }

    /// Drop the own account on this device (after it was revoked, or the
    /// user left).
    async fn forget_here(&self, client: &RelayClient, account: Option<Uuid>) {
        let _guard = self.lifecycle.lock().await;
        self.forget_locked(client, account).await;
    }

    /// [`Self::forget_here`] for a caller that holds the lifecycle lock.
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
        if !matches!(&self.lock().client, Some(c) if Arc::ptr_eq(c, client)) {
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
        self.publish();
    }
}
