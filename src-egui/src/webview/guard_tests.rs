//! The document isolation checks of `claudette::documents::protocol` and
//! `settings` against this app's web view. They
//! read source text, so they also run where the web view is not built.

use std::path::Path;

fn source(path: &str) -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(path);
    std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
}

/// Every production `.rs` file under `src/` as `(path, code)`: test modules and
/// comment lines are left out.
fn production() -> Vec<(String, String)> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
                continue;
            }
            let name = path.strip_prefix(root).unwrap().to_string_lossy();
            let name = name.replace('\\', "/");
            if !name.ends_with(".rs") || name.ends_with("tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text
                .split("#[cfg(test)]\nmod tests {")
                .next()
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            out.push((name, code));
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    walk(&root, &root, &mut out);
    out
}

/// The protections exist only if the view is built with them.
#[test]
fn the_web_view_is_built_with_the_protections() {
    let host: String = source("webview/macos.rs").split_whitespace().collect();
    for needle in [
        "protocol::availability(",
        "webrtc_disabled:no_webrtc(",
        "_setPeerConnectionEnabled:false",
        "Some(&NSString::from_str(BLOCK_PING_RULES))",
        "controller.addContentRuleList(rules);",
        "&NSString::from_str(FRAME_GUARD_JS),WKUserScriptInjectionTime::AtDocumentStart,false,",
        "WKWebsiteDataStore::nonPersistentDataStore(",
        "web.setNavigationDelegate(Some(",
        "protocol::navigation_allowed(url,&[HOST_ORIGIN])",
        "may_load(u,top)",
        "no_capture(&config.preferences())",
        "web.setAllowsLinkPreview(false);",
        "protocol::serve_request(",
        "sandbox=\"allow-scriptsallow-popups\"",
    ] {
        assert!(host.contains(needle), "the web view lost: {needle}");
    }
}

/// Only our host page puts a document URL anywhere, as its frame's `src`.
#[test]
fn only_the_host_page_builds_document_urls() {
    let builders: Vec<String> = production()
        .into_iter()
        .filter(|(_, code)| {
            ["claudette-doc:", "claudette-doc.", "{SCHEME}://"]
                .iter()
                .any(|needle| code.contains(needle))
        })
        .map(|(name, _)| name)
        .collect();
    assert_eq!(builders, ["webview/macos.rs"]);
}

/// `allow-popups` stays harmless only while no view opens new windows.
#[test]
fn no_new_window_handler_is_registered() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut files = production();
    files.push((
        "Cargo.toml".into(),
        std::fs::read_to_string(manifest).unwrap(),
    ));
    for (name, code) in files {
        for needle in [
            "on_new_window",
            "new_window_req_handler",
            "NewWindowResponse",
            "WKUIDelegate",
            "setUIDelegate",
            "createWebViewWithConfiguration",
        ] {
            assert!(!code.contains(needle), "{name}: {needle}");
        }
    }
}

/// Every place that starts an agent reads the stored artifact mode. Paired
/// clients start turns through the same one.
#[test]
fn spawn_sites_derive_claude_artifact_opt_in_from_settings() {
    let mut sites = Vec::new();
    for (name, code) in production() {
        assert!(
            !code.contains("claude_artifact_opt_in: true"),
            "{name} hard-codes claude_artifact_opt_in"
        );
        if code.contains("Ok(AgentSettings {") || code.contains("= AgentSettings {") {
            sites.push((name, code));
        }
    }
    let names: Vec<&str> = sites.iter().map(|s| s.0.as_str()).collect();
    assert_eq!(
        names,
        ["backend/turn.rs"],
        "a new spawn site needs this check"
    );
    assert!(
        sites[0]
            .1
            .contains("documents::settings::claude_artifact_opt_in(db)")
    );
}
