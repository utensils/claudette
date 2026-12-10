//! Inbox (A1): the attention feed across workspaces and its change event.
//!
//! This area's mobile methods and feature strings. Only this area's work
//! edits this file; see the parent module for the checklist. The feed and
//! the event are documented in [`crate::ops::inbox`].

use super::{Area, AreaFeature, Hosts, MobileMethod};
use crate::remote_access::Role;
use crate::remote_access::scope::MethodScope;

/// The feed: needs-you items, running agents and a summary, across every
/// workspace the caller may see. Params `{"summary_only"?: bool}`.
pub const GET_INBOX: &str = "get_inbox";

/// The feature a client gates the Inbox on: `get_inbox` and the
/// [`crate::ops::inbox::INBOX_CHANGED_EVENT`] event.
pub const INBOX: &str = "inbox";

/// This area's declarations, collected through [`super::AREAS`].
pub const AREA: Area = Area {
    name: "inbox",
    methods: &[MobileMethod {
        name: GET_INBOX,
        // Read-only, like `get_chat_snapshot` and `agent-permission-prompt`,
        // which already show a Viewer every pending prompt.
        role: Role::Viewer,
        // Filtered per workspace by `scope::filter_result`.
        scope: MethodScope::Listing,
        hosts: Hosts::Both,
    }],
    features: &[AreaFeature {
        name: INBOX,
        hosts: Hosts::Both,
    }],
};
