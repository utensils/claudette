//! Public pages and private links (#1283, D79 to D85): thin wrappers over
//! [`claudette::relay::control::RelayControl`]'s page operations.
//!
//! Like every relay command these are Tauri commands only. They are listed
//! in `claudette::remote_access::methods::LOCAL_ONLY_METHODS`, absent from
//! the CLI's `ipc::METHODS`, and have no MCP tool, so only the person at
//! this machine can start a public page (D79).
//!
//! The replies are the only place a page's address appears: a private
//! link's key is in `link` once and is kept nowhere (D83). Nothing here
//! logs an argument or a reply; `pasted_link` holds a key.

use tauri::AppHandle;

use claudette::relay::control::RelayUiError;
use claudette::relay::http::Secret;
use claudette::relay::pages::outgoing::{PagesList, Published, Republished};

use crate::relay_ui::control;

type R<T> = Result<T, RelayUiError>;

/// Publish a document version (`version`: `None` for the current one) as
/// a `public` page or a `private_link`. A public page needs
/// `relay_readable_confirmed`, the person's confirmation that the relay
/// operator can read it. `expires_in_seconds` defaults to 7 days.
#[tauri::command]
pub async fn relay_page_publish(
    app: AppHandle,
    document_id: String,
    version: Option<u32>,
    mode: String,
    relay_readable_confirmed: bool,
    expires_in_seconds: Option<u64>,
) -> R<Published> {
    control(&app)?
        .page_publish(
            &document_id,
            version,
            &mode,
            relay_readable_confirmed,
            expires_in_seconds,
        )
        .await
}

/// Republish page `id` with a newer version, only when the person asks
/// (D80). A public page needs `relay_readable_confirmed` again. For a
/// private link, `pasted_link` (the old link, pasted back; zeroed on drop)
/// updates it in place; without it a new link is made and `replaces`
/// names the old page, which stays live until unpublished (D85).
#[tauri::command]
pub async fn relay_page_republish(
    app: AppHandle,
    id: String,
    version: Option<u32>,
    pasted_link: Option<Secret>,
    relay_readable_confirmed: bool,
    expires_in_seconds: Option<u64>,
) -> R<Republished> {
    control(&app)?
        .page_republish(
            &id,
            version,
            pasted_link.as_ref().map(Secret::expose),
            relay_readable_confirmed,
            expires_in_seconds,
        )
        .await
}

#[tauri::command]
pub async fn relay_page_unpublish(app: AppHandle, id: String) -> R<()> {
    control(&app)?.page_unpublish(&id).await
}

/// This account's pages on the relay. `available` is false when the relay
/// is off or does not offer pages.
#[tauri::command]
pub async fn relay_pages(app: AppHandle) -> R<PagesList> {
    control(&app)?.pages().await
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const PAGE_COMMANDS: [&str; 4] = [
        "relay_page_publish",
        "relay_page_republish",
        "relay_page_unpublish",
        "relay_pages",
    ];

    /// None of the page commands is reachable from a remote caller or the
    /// CLI's IPC, whatever its role (D79).
    #[test]
    fn relay_page_commands_are_local_only() {
        use claudette::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};
        let _ = (
            relay_page_publish,
            relay_page_republish,
            relay_page_unpublish,
            relay_pages,
        );
        for name in PAGE_COMMANDS {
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
        // Nor under another spelling: no IPC method publishes a page.
        for m in crate::ipc::METHODS {
            assert!(
                !m.contains("page") || !m.contains("relay"),
                "{m} looks like a page method on the CLI's IPC"
            );
        }
    }

    /// Only the page commands and the control's page wrappers reach the
    /// outgoing page operations; the CLI's IPC and the remote host have
    /// no page arm at all (D79).
    #[test]
    fn only_the_page_commands_reach_outgoing_pages() {
        use std::path::{Path, PathBuf};

        fn files(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let skip = path
                    .file_name()
                    .is_some_and(|n| n == "node_modules" || n == "target" || n == "ui");
                if path.is_dir() && !skip {
                    files(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let allowed = [
            "src/relay/pages/",
            "src/relay/tests/",
            "src/relay/control/pages.rs",
            "src-tauri/src/commands/relay_pages.rs",
        ];
        let needles = ["pages::outgoing", "page_publish(", "page_republish("];
        let mut scanned = 0;
        for top in [
            "src",
            "src-tauri/src",
            "src-server/src",
            "src-cli/src",
            "src-mobile/src",
        ] {
            let dir = root.join(top);
            if !dir.is_dir() {
                continue;
            }
            let mut found = Vec::new();
            files(&dir, &mut found);
            for path in found {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                scanned += 1;
                if allowed.iter().any(|a| rel.starts_with(a)) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for needle in needles {
                    assert!(!text.contains(needle), "{rel} references {needle}");
                }
            }
        }
        assert!(scanned > 100, "the source scan found too few files");
        for rel in ["src-tauri/src/ipc.rs", "src-tauri/src/remote_host.rs"] {
            let text = std::fs::read_to_string(root.join(rel)).unwrap();
            assert!(!text.contains("relay_page"), "{rel} has a relay_page arm");
        }
    }
}
