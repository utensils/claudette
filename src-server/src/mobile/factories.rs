//! Factories (A4) on the headless server: arms for the methods this area declares
//! (`claudette::model::capabilities::factories`) with the server among their
//! hosts. Only this area's work edits this file.

use std::sync::Arc;

use serde_json::Value;

use crate::ws::ServerState;

/// Serve `method` if this area owns it on this host; `None` otherwise.
/// Add arms as `match method { "name" => Some(..), _ => None }`.
pub(super) async fn dispatch(
    _state: &Arc<ServerState>,
    _method: &str,
    _params: &Value,
) -> Option<Result<Value, String>> {
    None
}
