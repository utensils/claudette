//! A relay that refuses to enrol this device because an account already
//! has its key (`device_known`, §6.4), while nothing is pinned here
//! (#1160): this device was approved, but its user never confirmed the
//! account. Only a new key can enrol, so "Remove relay from this device"
//! is offered. The refusal is the relay's word: it offers the removal and
//! never changes the key itself.

use std::sync::Arc;

use super::error::RelayUiError;
use super::{RelayControl, State};
use crate::relay::error::ErrorCode;
use crate::relay::{RelayClient, RelayError};

impl RelayControl {
    /// Record a refused enrolment of `client`'s device. If the relay was
    /// turned off, removed or switched meanwhile, the refusal goes to the
    /// caller only: the state belongs to what replaced `client`.
    pub(super) fn enrol_refused(&self, client: &Arc<RelayClient>, e: RelayError) -> RelayUiError {
        {
            let mut st = self.lock();
            if !matches!(&st.client, Some(c) if Arc::ptr_eq(c, client)) {
                return e.into();
            }
            if e.remote_code() == Some(&ErrorCode::DeviceKnown) {
                st.key_known = true;
            }
        }
        self.fail(e)
    }
}

/// See [`super::RelayStatus::local_account`].
pub(super) fn offers_removal(st: &State) -> bool {
    st.local_account || st.key_known
}
