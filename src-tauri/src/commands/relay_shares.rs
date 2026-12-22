//! Sharing documents with people and this account's other desktops
//! through the relay mailbox, and documents received that way (#1282,
//! D76 to D82): thin wrappers over
//! [`claudette::relay::control::RelayControl`].
//!
//! Like every relay command these are Tauri commands only. They are listed
//! in `claudette::remote_access::methods::LOCAL_ONLY_METHODS`, absent from
//! the CLI's `ipc::METHODS` and the IPC dispatch, and have no MCP tool, so
//! only the person at this machine shares a document or reads one shared
//! with them (D79). Nothing here logs an argument or a reply.
//!
//! The replies carry local handles only (`send_id`, `share`, received
//! ids), never a mailbox item id or share id.

use tauri::AppHandle;

use claudette::documents::received::{ReceivedDocument, ReceivedDocumentDetail};
use claudette::relay::control::{RelayUiError, parse_target};
use claudette::relay::share::{Shared, SharesList, Withdrawn};

use crate::relay_ui::control;

type R<T> = Result<T, RelayUiError>;

/// Share a document version (`version`: `None` for the current one) with
/// `target_kind` `own_devices`, `person` (`target_id`: the account) or
/// `team` (`target_id`: the team). `expires_in_seconds` defaults to 7
/// days, at most 30. Recipients are this account's other desktops and the
/// desktops of people whose fingerprint was confirmed by a link or a
/// comparison; `missed` names everyone left out and why.
#[tauri::command]
pub async fn relay_doc_share(
    app: AppHandle,
    document_id: String,
    version: Option<u32>,
    target_kind: String,
    target_id: Option<String>,
    expires_in_seconds: Option<u64>,
) -> R<Shared> {
    let target = parse_target(&target_kind, target_id.as_deref())?;
    control(&app)?
        .doc_share(&document_id, version, target, expires_in_seconds)
        .await
}

/// Withdraw a send by its `send_id`. Copies a recipient already fetched
/// cannot be recalled.
#[tauri::command]
pub async fn relay_doc_withdraw(app: AppHandle, send_id: String) -> R<Withdrawn> {
    control(&app)?.doc_withdraw(&send_id).await
}

/// This device's sends on the configured relay. `available` is false when
/// the relay is off or does not offer sharing.
#[tauri::command]
pub async fn relay_doc_shares(app: AppHandle) -> R<SharesList> {
    control(&app)?.doc_shares().await
}

/// Documents received through the relay, newest first. Readable with the
/// relay off.
#[tauri::command]
pub async fn relay_received_docs(app: AppHandle) -> R<Vec<ReceivedDocument>> {
    control(&app)?.received_docs()
}

/// One received document with its versions; each version's `url` is what
/// the document frame loads.
#[tauri::command]
pub async fn relay_received_doc_get(app: AppHandle, id: String) -> R<ReceivedDocumentDetail> {
    control(&app)?.received_doc(&id)
}

/// Delete a received document. Returns whether it existed.
#[tauri::command]
pub async fn relay_received_doc_delete(app: AppHandle, id: String) -> R<bool> {
    control(&app)?.received_doc_delete(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARE_COMMANDS: [&str; 6] = [
        "relay_doc_share",
        "relay_doc_withdraw",
        "relay_doc_shares",
        "relay_received_docs",
        "relay_received_doc_get",
        "relay_received_doc_delete",
    ];

    /// None of the sharing commands is reachable from a remote caller or
    /// the CLI's IPC, whatever its role (D79).
    #[test]
    fn relay_share_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        let _ = (
            relay_doc_share,
            relay_doc_withdraw,
            relay_doc_shares,
            relay_received_docs,
            relay_received_doc_get,
            relay_received_doc_delete,
        );
        for name in SHARE_COMMANDS {
            assert!(
                LOCAL_ONLY_METHODS.contains(&name),
                "{name} is not listed local-only"
            );
            assert!(required_role(name).is_none(), "{name} is remote-callable");
            assert!(
                !crate::ipc::METHODS.contains(&name),
                "{name} is reachable over the CLI's IPC"
            );
        }
        // Nor under another spelling: no IPC method shares or reads a
        // received document.
        for m in crate::ipc::METHODS {
            assert!(
                !m.contains("received") && !m.contains("share_doc") && !m.contains("doc_share"),
                "{m} looks like a sharing method on the CLI's IPC"
            );
        }
    }

    /// The command names appear in no dispatch that serves another
    /// process: the CLI's IPC handlers, the remote host, the paired
    /// server, or the agent MCP server (D79). A source scan, so a new
    /// dispatch arm under any spelling of these names fails here.
    #[test]
    fn no_remote_dispatch_names_a_share_command() {
        let sources = [
            ("src-tauri/src/ipc.rs", include_str!("../ipc.rs")),
            (
                "src-tauri/src/ipc_documents.rs",
                include_str!("../ipc_documents.rs"),
            ),
            (
                "src-tauri/src/ipc_local_cli.rs",
                include_str!("../ipc_local_cli.rs"),
            ),
            (
                "src-tauri/src/remote_host.rs",
                include_str!("../remote_host.rs"),
            ),
            (
                "src-tauri/src/agent_mcp_documents.rs",
                include_str!("../agent_mcp_documents.rs"),
            ),
            (
                "src-server/src/handler.rs",
                include_str!("../../../src-server/src/handler.rs"),
            ),
            (
                "src/agent_mcp/server.rs",
                include_str!("../../../src/agent_mcp/server.rs"),
            ),
            (
                "src/remote_access/methods.rs (REMOTE_METHODS)",
                remote_methods_table(include_str!("../../../src/remote_access/methods.rs")),
            ),
        ];
        for (file, src) in sources {
            for name in SHARE_COMMANDS {
                assert!(!src.contains(name), "{file} names {name}");
            }
            for needle in [
                "relay_doc_",
                "relay_received_doc",
                "ReceivedStore",
                "share_document",
            ] {
                assert!(!src.contains(needle), "{file} mentions {needle}");
            }
        }
    }

    /// The `REMOTE_METHODS` table, up to the next item.
    fn remote_methods_table(src: &str) -> &str {
        let start = src
            .find("pub const REMOTE_METHODS")
            .expect("REMOTE_METHODS is in methods.rs");
        let rest = &src[start..];
        let end = rest.find("];").expect("REMOTE_METHODS ends");
        &rest[..end]
    }
}
