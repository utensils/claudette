//! Inbox (A1): the attention feed across workspaces and its change event.
//!
//! This area's mobile methods and feature strings. Only this area's work
//! edits this file; see the parent module for the checklist.

use super::Area;

/// This area's declarations, collected through [`super::AREAS`].
pub const AREA: Area = Area {
    name: "inbox",
    methods: &[],
    features: &[],
};
