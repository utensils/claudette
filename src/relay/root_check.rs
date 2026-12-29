//! Telling a rewritten account root apart from a rollback (§6.6, §6.7,
//! #1149).
//!
//! The client fetches a pinned account's log from its pinned head, so it
//! never sees entry 0 of a log with more than one entry. When the relay
//! serves a log under another root (an operator recovery, §5.2, or a
//! substitution), the entries at the head do not match and the pin check
//! reports a fork or a rollback. Both refuse the log, but only an identity
//! change has a way forward for the user, so before reporting one of them
//! the client reads the whole log and compares its root.

use uuid::Uuid;

use super::channels::ChannelsClient;
use super::client::{Inner, fetch_log_with};
use super::device_log::TrustError;
use super::error::RelayError;

/// Why the log just served for `account` was refused, given the pin
/// check's own answer `refused`.
///
/// This only ever explains a refusal; it never turns one into a success,
/// and the pin is not touched. The result is
/// [`TrustError::IdentityChanged`] only if the relay now serves a complete
/// log that passes every rule of §6.3 under a root other than the pinned
/// one. In every other case (the same root, a log that does not verify, a
/// fetch that failed) `refused` stands.
pub(super) async fn explain_refusal(
    inner: &Inner,
    ch: &ChannelsClient,
    account: Uuid,
    refused: RelayError,
) -> RelayError {
    if !matches!(
        refused,
        RelayError::Trust(TrustError::Fork { .. } | TrustError::Rollback { .. })
    ) {
        return refused;
    }
    let change = fetch_log_with(inner, ch, account, 0)
        .await
        .and_then(|full| inner.pins.identity_change(account, &full));
    match change {
        Ok(Some(change)) => RelayError::Trust(TrustError::IdentityChanged {
            account_id: account,
            pinned_fingerprint: change.pinned_fingerprint,
            served_fingerprint: change.new_fingerprint,
        }),
        _ => refused,
    }
}
