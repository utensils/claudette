//! Who answered a factory in its owner's place (an approval, a change request,
//! a review loop's ask, an added task), when it was a remote caller.
//!
//! An Owner of the whole machine may answer from another relay account, and
//! the answer counts. It is still that person's: the lead is never told that
//! the machine's owner said it (D101). The author is stored in the answer's
//! own event, in the transaction that writes it, as `data.decided_by`. An
//! event without one is the local user's, which is also how everything from
//! before this reads.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attribution;
use crate::model::{Author, FactoryEvent};
use crate::remote_access::CallerContext;

const KEY: &str = "decided_by";

/// The remote caller who answered, never read from a request's params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecidedBy {
    pub author: Author,
    /// Whether this is the machine's owner: one of their own devices.
    #[serde(default)]
    pub is_owner: bool,
}

impl DecidedBy {
    pub fn from_caller(caller: &CallerContext) -> Self {
        Self {
            author: Author::from_caller(caller),
            is_owner: attribution::acts_as_the_owner(caller),
        }
    }
}

/// `data` with who answered. `None` is the local user, who leaves no record.
pub(crate) fn with_author(mut data: Value, by: Option<&DecidedBy>) -> Value {
    if let (Some(by), Some(map)) = (by, data.as_object_mut()) {
        map.insert(KEY.into(), serde_json::json!(by));
    }
    data
}

/// `data` with the author `answer` stores, for the events that one answer
/// closes with it.
pub(crate) fn with_author_of(mut data: Value, answer: &Value) -> Value {
    if let (Some(by), Some(map)) = (answer.get(KEY), data.as_object_mut()) {
        map.insert(KEY.into(), by.clone());
    }
    data
}

/// How the factory's log and the lead's wake line name whoever answered.
pub(crate) fn who(by: Option<&DecidedBy>) -> &'static str {
    named(by.is_none_or(|by| by.is_owner))
}

pub(crate) fn named(is_owner: bool) -> &'static str {
    match is_owner {
        true => "Owner",
        false => "Someone with the Owner role, not the owner,",
    }
}

/// Whether the machine's owner gave this answer. A record this release can't
/// read is someone else's.
pub(crate) fn is_the_owners(event: &FactoryEvent) -> bool {
    event.data.as_ref().is_none_or(owner_gave)
}

/// Whether two answers' data come from the same person: the machine's owner,
/// from any of their devices, or the same other caller.
pub(crate) fn same_person(a: &Value, b: &Value) -> bool {
    match (owner_gave(a), owner_gave(b)) {
        (false, false) => a.get(KEY) == b.get(KEY),
        (a, b) => a == b,
    }
}

fn owner_gave(data: &Value) -> bool {
    match data.get(KEY) {
        None => true,
        Some(by) => DecidedBy::deserialize(by).is_ok_and(|by| by.is_owner),
    }
}

#[cfg(test)]
mod tests;
