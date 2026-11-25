//! Factory core: the only stateful piece of a factory. A lead session drives
//! worker and reviewer sessions through a backlog of tasks; this module
//! records what each run is for and what it returned.
//!
//! Models live in `crate::model::factory` and raw table access in
//! `crate::db::factory`. Policy lives in the submodules below, which the
//! Tauri commands, the CLI IPC handler and the agent MCP tools all call, so
//! the three entry points stay in step.

pub mod briefs;
pub mod leases;
pub mod recipe;
pub mod routing;
pub mod state;
