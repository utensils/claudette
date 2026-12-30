use serde::{Deserialize, Serialize};

/// Who, other than the local user, did something in a chat (#1127). The
/// local user has no `Author`: a message or action without one is theirs,
/// which is also how everything written before attribution existed reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Author {
    /// A device paired with "Share this machine". `device_name` is the
    /// name the device gave when it paired.
    PairedDevice { device_name: String },
    /// A device that connected through a relay.
    Relay {
        account_id: String,
        /// The verified identity: the fingerprint of the account's pinned
        /// device log. This is what identifies the author.
        account_fingerprint: String,
        device_id: String,
        /// From the account's verified device log.
        device_name: String,
        /// What the relay says the account is called. Unverified: show it
        /// next to the fingerprint, never on its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        /// A device of the host's own account.
        #[serde(default)]
        own_account: bool,
    },
    /// An author of a kind this release does not know (a later release's
    /// factory or agent attribution, say). Shown as "another device".
    #[serde(other)]
    Other,
}
