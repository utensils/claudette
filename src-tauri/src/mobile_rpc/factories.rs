//! Factories (A4) on the desktop host: arms for the methods this area declares
//! (`claudette::model::capabilities::factories`) with the desktop among their
//! hosts. Only this area's work edits this file.
//!
//! The area declares no methods: the phone's Factories tab calls the
//! existing `factory_*` methods, which `remote_host.rs` serves from its
//! factory branch before this module is asked. Its tests drive those
//! methods the way that branch does, against a seeded factory.

#![cfg_attr(not(feature = "server"), allow(dead_code))]

use serde_json::Value;
use tauri::AppHandle;

/// Serve `method` if this area owns it on this host; `None` otherwise.
/// Add arms as `match method { "name" => Some(..), _ => None }`.
pub(super) async fn dispatch(
    _app: &AppHandle,
    _method: &str,
    _params: &Value,
) -> Option<Result<Value, String>> {
    None
}

#[cfg(test)]
mod tests;
