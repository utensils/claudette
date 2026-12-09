//! Factories (A4): software factories over the desktop's `factory_*` methods.
//!
//! This area's mobile methods and feature strings. Only this area's work
//! edits this file; see the parent module for the checklist.

use super::Area;

/// Reserved for this area. Not in [`AREA`]'s features yet: no host
/// advertises it until the factory methods are reachable remotely.
pub const FACTORIES: &str = "factories";

/// This area's declarations, collected through [`super::AREAS`].
pub const AREA: Area = Area {
    name: "factories",
    methods: &[],
    features: &[],
};
