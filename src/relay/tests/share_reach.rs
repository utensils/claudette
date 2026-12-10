//! Who can reach document sharing (#1282, D79): only the person at the
//! machine. The desktop crate checks its own dispatch tables too, but CI
//! does not run its tests, so the core crate scans every crate's source.

use std::path::{Path, PathBuf};

use crate::remote_access::methods::{LOCAL_ONLY_METHODS, required_role};

const SHARE_COMMANDS: [&str; 6] = [
    "relay_doc_share",
    "relay_doc_withdraw",
    "relay_doc_shares",
    "relay_received_docs",
    "relay_received_doc_get",
    "relay_received_doc_delete",
];

/// Every sharing command is local-only and has no remote role.
#[test]
fn the_share_commands_are_local_only() {
    for name in SHARE_COMMANDS {
        assert!(
            LOCAL_ONLY_METHODS.contains(&name),
            "{name} is not local-only"
        );
        assert!(required_role(name).is_none(), "{name} is remote-callable");
    }
}

/// Only the share module, the control's share wrappers, the received
/// store and its readers, and the desktop's share commands name the
/// sharing operations, however they are spelt; the CLI's IPC, the remote
/// host, the paired server and the agent MCP server have no share arm.
#[test]
fn only_the_share_commands_reach_sharing() {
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

    fn reaches_sharing(text: &str) -> Option<&'static str> {
        [
            "relay_doc_",
            "relay_received_doc",
            "share_document(",
            "withdraw_share(",
            "ReceivedStore",
            "share::sending",
            "share::incoming",
            "share::{",
        ]
        .into_iter()
        .find(|needle| text.contains(needle))
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let allowed = [
        "src/relay/share/",
        "src/relay/tests/",
        "src/relay/control/share.rs",
        "src/relay/control/mod.rs",
        "src/relay/mod.rs",
        "src/documents/received.rs",
        "src/documents/serve_source.rs",
        // Its tests read a received document back through the store.
        "src/agent_mcp/tools/documents/tests.rs",
        // The local-only list itself.
        "src/remote_access/methods.rs",
        "src-tauri/src/commands/relay_shares.rs",
        "src-tauri/src/relay_ui.rs",
        "src-tauri/src/main.rs",
    ];
    let mut scanned = 0;
    let mut hits = Vec::new();
    for top in [
        "src",
        "src-tauri/src",
        "src-server/src",
        "src-cli/src",
        "src-mobile/src",
    ] {
        let dir = root.join(top);
        assert!(dir.is_dir(), "{top} is missing");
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
            if let Some(needle) = reaches_sharing(&text) {
                hits.push(format!("{rel} references {needle}"));
            }
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
    assert!(scanned > 100, "the source scan found too few files");

    // The local-only list names the commands, but the remote table must not.
    let methods = std::fs::read_to_string(root.join("src/remote_access/methods.rs")).unwrap();
    let start = methods.find("pub const REMOTE_METHODS").unwrap();
    let table = &methods[start..];
    let table = &table[..table.find("];").unwrap()];
    for name in SHARE_COMMANDS {
        assert!(!table.contains(name), "REMOTE_METHODS names {name}");
    }
    for rel in [
        "src-tauri/src/ipc.rs",
        "src-tauri/src/remote_host.rs",
        "src-server/src/handler.rs",
        "src/agent_mcp/server.rs",
    ] {
        let text = std::fs::read_to_string(root.join(rel)).unwrap();
        assert!(reaches_sharing(&text).is_none(), "{rel} reaches sharing");
    }
}
