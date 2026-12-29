//! Who created or last resumed a factory, and pausing it when that person
//! is removed (issue #1210, D102).
//!
//! The starter is the authenticated caller, never a request param. It is
//! stored with the factory in the transaction that makes it active, so it
//! holds across a restart and with no session open. Another account's
//! person is identified by what their grant is keyed by (relay origin and
//! account id) and the account fingerprint it was given to.
//!
//! The pause itself is part of the grant's own write
//! ([`Database::relay_grant_put`], [`Database::relay_grant_delete`]), and
//! a create or resume checks the starter's grant in its own transaction.
//! SQLite serializes the two, so a resume racing a removal is either
//! paused by it or refused after it.

use super::{FactoryError, Result};
use crate::db::Database;
use crate::model::factory_status::PauseReason;
use crate::remote_access::CallerContext;

/// `data.reason` of the `factory_status_changed` note a removal writes.
pub const STARTER_REMOVED: &str = "starter_removed";

/// That note's text, as the factory's history shows it.
pub const STARTER_REMOVED_BODY: &str =
    "Factory paused: the person who started it no longer has access";

/// Another account's person, as their grant names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonKey {
    pub relay_origin: String,
    pub account_id: String,
    pub account_fingerprint: String,
}

/// Who created or last resumed a factory. Everyone but [`Starter::Person`]
/// is the machine's owner (D101) and never pauses it by losing access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Starter {
    /// The app's window, or the CLI on this machine.
    Local,
    /// A directly paired device, by its stable session id.
    PairedDevice { session_id: String },
    /// A relay device of this host's own account.
    OwnDevice { device_id: String },
    /// A person of another relay account.
    Person(PersonKey),
}

impl Starter {
    /// The starter a remote caller is. A person who cannot be identified
    /// the way grants are is refused: a factory they started could not be
    /// paused when they are removed.
    pub fn from_caller(caller: &CallerContext) -> Result<Self> {
        let Some(account_id) = &caller.account_id else {
            return Ok(Self::PairedDevice {
                session_id: caller.session_id.clone(),
            });
        };
        if caller.own_account {
            return Ok(Self::OwnDevice {
                device_id: caller.device_id.clone().unwrap_or_default(),
            });
        }
        match (&caller.relay_origin, &caller.account_fingerprint) {
            (Some(relay_origin), Some(account_fingerprint)) => Ok(Self::Person(PersonKey {
                relay_origin: relay_origin.clone(),
                account_id: account_id.clone(),
                account_fingerprint: account_fingerprint.clone(),
            })),
            _ => Err(FactoryError::Invalid(
                "this session's account could not be identified; nothing was started".into(),
            )),
        }
    }
}

/// On whose behalf a factory is resumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumedBy {
    /// Someone's own request: they become the starter.
    Starter(Starter),
    /// An agent on this machine. The stored starter stays, and must still
    /// have access, so an agent cannot undo the pause of a removal.
    Agent,
}

/// Why `factory_id` was last paused, if there is more to say than that.
/// Only meaningful while it is paused.
pub fn pause_reason(db: &Database, factory_id: &str) -> Result<Option<PauseReason>> {
    Ok(db
        .latest_factory_status_reason(factory_id)?
        .filter(|r| r == STARTER_REMOVED)
        .map(|_| PauseReason::StarterRemoved))
}

#[cfg(test)]
mod tests;
