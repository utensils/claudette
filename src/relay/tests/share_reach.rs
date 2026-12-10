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

/// Every `.rs` file of every crate, as (path relative to the workspace
/// root with `/` separators, text), skipping `node_modules`, `target` and
/// the frontend.
fn workspace_sources() -> Vec<(String, String)> {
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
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
            let text = std::fs::read_to_string(&path).unwrap();
            out.push((rel, text));
        }
    }
    assert!(out.len() > 100, "the source scan found too few files");
    out
}

/// Whether a braced import of `module` names `item`, however it is
/// spread over lines: `relay_ui::{control}`, `relay_ui::{self, control as c}`.
fn braced_import_names(text: &str, module: &str, item: &str) -> bool {
    let open = format!("{module}::{{");
    let mut rest = text;
    while let Some(at) = rest.find(&open) {
        let inner = &rest[at + open.len()..];
        let end = inner.find('}').unwrap_or(inner.len());
        if inner[..end]
            .split(',')
            .any(|part| part.split_whitespace().next() == Some(item))
        {
            return true;
        }
        rest = inner;
    }
    false
}

/// What reaches the sharing operations: the commands, the core calls, the
/// received store, the share modules, and the `RelayControl` share
/// methods, which a dispatch arm would call.
fn reaches_sharing(text: &str) -> Option<&'static str> {
    if braced_import_names(text, "share", "sending") {
        return Some("share::{sending}");
    }
    if braced_import_names(text, "share", "incoming") {
        return Some("share::{incoming}");
    }
    [
        "relay_doc_",
        "relay_received_doc",
        "share_document(",
        "withdraw_share(",
        "ReceivedStore",
        "share::sending",
        "share::incoming",
        ".doc_share(",
        ".doc_withdraw(",
        ".doc_shares(",
        ".received_docs(",
        ".received_doc(",
        ".received_doc_delete(",
    ]
    .into_iter()
    .find(|needle| text.contains(needle))
}

/// What reaches `RelayControl`, through which every relay operation the
/// app offers runs: the type, or the desktop's accessor for it.
fn reaches_control(text: &str) -> Option<&'static str> {
    if braced_import_names(text, "relay_ui", "control") {
        return Some("relay_ui::{control}");
    }
    ["RelayControl", "relay_ui::control"]
        .into_iter()
        .find(|needle| text.contains(needle))
}

/// The scans catch a dispatch arm, whatever it calls.
#[test]
fn the_scans_catch_a_dispatch_arm() {
    let arm = r#""doc.inbox" => relay_ui::control(&app)?.received_docs(),"#;
    assert_eq!(reaches_sharing(arm), Some(".received_docs("));
    assert_eq!(reaches_control(arm), Some("relay_ui::control"));
    let arm = "use crate::relay_ui::{\n    self,\n    control as relay,\n};\n\
               \"doc.get\" => relay(&app)?.received_doc(&id),";
    assert_eq!(reaches_control(arm), Some("relay_ui::{control}"));
    assert_eq!(reaches_sharing(arm), Some(".received_doc("));
    assert_eq!(
        reaches_sharing("x.doc_withdraw(&id).await"),
        Some(".doc_withdraw(")
    );
    assert_eq!(
        reaches_sharing("use crate::relay::share::{sending as s};"),
        Some("share::{sending}")
    );
    assert_eq!(reaches_control("use crate::relay_ui::{emit};"), None);
    assert_eq!(reaches_sharing("let docs = store.docs();"), None);
}

/// Only the share module, the control's share wrappers, the received
/// store and its readers, and the desktop's share commands name the
/// sharing operations, however they are spelt; the CLI's IPC, the remote
/// host, the paired server and the agent MCP server have no share arm.
#[test]
fn only_the_share_commands_reach_sharing() {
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
    let sources = workspace_sources();
    let hits: Vec<String> = sources
        .iter()
        .filter(|(rel, _)| !allowed.iter().any(|a| rel.starts_with(a)))
        .filter_map(|(rel, text)| reaches_sharing(text).map(|n| format!("{rel} references {n}")))
        .collect();
    assert!(hits.is_empty(), "{hits:#?}");

    // The local-only list names the commands, but the remote table must not.
    let text = |rel: &str| {
        &sources
            .iter()
            .find(|(r, _)| r == rel)
            .unwrap_or_else(|| panic!("{rel} is missing"))
            .1
    };
    let methods = text("src/remote_access/methods.rs");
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
        assert!(
            reaches_sharing(text(rel)).is_none(),
            "{rel} reaches sharing"
        );
    }
}

/// `RelayControl`, which holds every relay operation the app offers
/// (sharing and pages included), is reached only from the relay control
/// module and the desktop's relay commands: never from the CLI's IPC, the
/// remote host, the paired server or the agent MCP server (D79).
#[test]
fn only_the_relay_commands_reach_the_control() {
    let allowed = [
        "src/relay/control/",
        "src/relay/mod.rs",
        "src/relay/tests/",
        "src-tauri/src/relay_ui.rs",
        "src-tauri/src/commands/relay.rs",
        "src-tauri/src/commands/relay_",
        "src-tauri/src/main.rs",
    ];
    let hits: Vec<String> = workspace_sources()
        .iter()
        .filter(|(rel, _)| !allowed.iter().any(|a| rel.starts_with(a)))
        .filter_map(|(rel, text)| reaches_control(text).map(|n| format!("{rel} references {n}")))
        .collect();
    assert!(hits.is_empty(), "{hits:#?}");
}
