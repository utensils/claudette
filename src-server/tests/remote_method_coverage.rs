//! Every method a remote caller can reach has a row in the role table.
//!
//! The role check is default deny, so a served method with no row is
//! refused for everyone, including Owners: a new feature would silently
//! never work over a pairing. This test reads the dispatch `match` of each
//! remote-reachable surface and fails on any method without a row, so a
//! new method has to be given a role on purpose.
//!
//! The desktop host's sources live in `src-tauri`, whose tests CI does not
//! run; they are read from here so CI still catches a missing row.

use claudette::remote_access::methods::{LOCAL_CLI_ONLY_METHODS, required_role};

/// The string-literal arms of the `match` that starts after `start` and
/// ends at `end`. Only arms at the first arm's indentation count, so nested
/// matches inside an arm are skipped.
fn match_arms(source: &str, start: &str, end: &str) -> Vec<String> {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("{start} not found"));
    let body = &source[from..];
    let to = body.find(end).unwrap_or_else(|| panic!("{end} not found"));
    let mut indent = None;
    let mut arms = Vec::new();
    for line in body[..to].lines() {
        let trimmed = line.trim_start();
        let Some(pattern) = trimmed
            .strip_prefix('"')
            .and_then(|rest| rest.split_once(" =>"))
            .map(|(pattern, _)| pattern)
        else {
            continue;
        };
        let this_indent = line.len() - trimmed.len();
        if *indent.get_or_insert(this_indent) != this_indent {
            continue;
        }
        // `"a" | "b"` patterns: the leading quote is already stripped.
        for name in format!("\"{pattern}").split('|') {
            arms.push(name.trim().trim_matches('"').to_string());
        }
    }
    arms
}

fn assert_all_listed(surface: &str, methods: &[String], canary: &str, at_least: usize) {
    // A scanner that silently matched nothing would pass vacuously.
    assert!(
        methods.iter().any(|m| m == canary),
        "{surface}: scanner missed {canary}; found {methods:?}"
    );
    assert!(
        methods.len() >= at_least,
        "{surface}: scanner found only {} arms",
        methods.len()
    );
    // Local-CLI-only methods (documents, D14) must have no row at all.
    let leaked: Vec<&String> = methods
        .iter()
        .filter(|m| LOCAL_CLI_ONLY_METHODS.contains(&m.as_str()) && required_role(m).is_some())
        .collect();
    assert!(
        leaked.is_empty(),
        "{surface}: local-CLI-only methods have a remote role: {leaked:?}"
    );
    let missing: Vec<&String> = methods
        .iter()
        .filter(|m| !LOCAL_CLI_ONLY_METHODS.contains(&m.as_str()))
        .filter(|m| required_role(m).is_none())
        .collect();
    assert!(
        missing.is_empty(),
        "{surface} serves methods with no role in claudette::remote_access::methods: {missing:?}"
    );
}

#[test]
fn every_standalone_server_method_has_a_role() {
    let arms = match_arms(
        include_str!("../src/handler.rs"),
        "pub async fn dispatch(",
        "_ => Err(format!(\"Unknown method",
    );
    assert_all_listed("src-server handler.rs", &arms, "set_app_setting", 40);
}

#[test]
fn every_standalone_host_method_has_a_role() {
    // What the standalone host serves itself, before `handler::dispatch`.
    let arms = match_arms(
        include_str!("../src/host.rs"),
        "impl RpcHost for StandaloneHost",
        "fn subscribe(",
    );
    assert_all_listed(
        "src-server host.rs StandaloneHost",
        &arms,
        "presence.update",
        2,
    );
}

#[test]
fn every_desktop_host_method_has_a_role() {
    let arms = match_arms(
        include_str!("../../src-tauri/src/remote_host.rs"),
        "impl RpcHost for TauriRpcHost",
        "fn subscribe(",
    );
    assert_all_listed("src-tauri remote_host.rs", &arms, "spawn_pty", 15);
}

/// `RpcHost::started_runs` defaults to none, so a desktop host without its
/// own would compile and leave a removed person's factory runs going (#1210).
#[test]
fn the_desktop_host_says_which_runs_a_call_started() {
    let source = include_str!("../../src-tauri/src/remote_host.rs");
    let start = source.find("impl RpcHost for TauriRpcHost").unwrap();
    let body = &source[start..];
    let body = &body[..body.find("\n}\n").expect("end of the impl")];
    let own = body
        .split_once("fn started_runs(")
        .expect("TauriRpcHost uses the empty default of started_runs")
        .1;
    let own = &own[..own.find("\n    }\n").expect("end of started_runs")];
    assert!(
        own.contains("desktop_started_runs(method, result)"),
        "{own}"
    );
}

#[test]
fn every_desktop_ipc_method_has_a_role() {
    let source = include_str!("../../src-tauri/src/ipc.rs");
    // The router's arms: what the desktop host falls through to.
    let arms = match_arms(
        source,
        "async fn dispatch_method(",
        "other => Err(format!(\"Unknown method",
    );
    assert_all_listed(
        "src-tauri ipc.rs dispatch_method",
        &arms,
        "plugin.invoke",
        40,
    );
    // The advertised list (what `capabilities` returns).
    let start = source.find("const METHODS: &[&str] = &[").unwrap();
    let list = &source[start..];
    let list = &list[..list.find("];").unwrap()];
    let advertised: Vec<String> = list
        .lines()
        .skip(1)
        .filter_map(|l| l.trim().strip_prefix('"'))
        .filter_map(|l| l.split_once('"').map(|(name, _)| name.to_string()))
        .collect();
    assert_all_listed(
        "src-tauri ipc.rs METHODS",
        &advertised,
        "child_run.poll",
        40,
    );
}

/// The string entries of `const {name}: &[&str] = &[ ... ];` in `source`,
/// whether the list spans lines or sits on one.
fn const_str_list(source: &str, name: &str) -> Vec<String> {
    let decl = format!("const {name}: &[&str] = &[");
    let from = source
        .find(&decl)
        .unwrap_or_else(|| panic!("{decl} not found"))
        + decl.len();
    let body = &source[from..];
    let body = &body[..body.find("];").expect("list end")];
    body.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The desktop host answers factory methods before its own `match` and
/// before `ipc::dispatch_method`'s (`factory::ipc::dispatch`), from lists
/// the scans above never read. Each needs a row, and a scope rule, or it
/// is refused for everyone.
#[test]
fn every_desktop_factory_method_has_a_role_and_a_scope() {
    let factory = const_str_list(
        include_str!("../../src-tauri/src/commands/factory/ipc.rs"),
        "METHODS",
    );
    assert_all_listed(
        "src-tauri factory/ipc.rs METHODS",
        &factory,
        "factory_create",
        40,
    );
    let start = const_str_list(
        include_str!("../../src-tauri/src/commands/factory/start.rs"),
        "IPC_METHODS",
    );
    assert_all_listed(
        "src-tauri factory/start.rs",
        &start,
        "factory_validate_setup",
        2,
    );
    let proposals = const_str_list(
        include_str!("../../src-tauri/src/commands/factory/proposals.rs"),
        "IPC_METHODS",
    );
    assert_all_listed(
        "src-tauri factory/proposals.rs",
        &proposals,
        "factory_proposal_dismiss",
        4,
    );
    // Every factory method's role, pinned: these pure reads are Viewer,
    // and every other factory method (writes, setup helpers, proposal
    // actions, anything that can start or steer a factory agent) is Owner.
    // Moving any one of them fails here.
    const VIEWER_READS: &[&str] = &[
        "factory_list",
        "factory_get",
        "factory_status",
        "factory_runs",
        "factory_roles",
        "factory_events",
        "factory_usage",
        "factory_insights",
        "factory_overview",
        "factory_task_review_rounds",
        "factory_get_overview",
        "factory_task_story",
        "factory_portfolio",
        "factory_proposal_get",
        "factory_proposal_list",
    ];
    let all: Vec<&String> = factory.iter().chain(&start).chain(&proposals).collect();
    assert_eq!(
        all.len(),
        47,
        "a factory method was added or removed: give it a role here"
    );
    for v in VIEWER_READS {
        assert!(
            all.iter().any(|m| m == v),
            "{v} is no longer a factory method"
        );
    }
    for m in &all {
        let expected = if VIEWER_READS.contains(&m.as_str()) {
            claudette::remote_access::Role::Viewer
        } else {
            claudette::remote_access::Role::Owner
        };
        assert_eq!(required_role(m), Some(expected), "{m}");
    }
    for m in factory.iter().chain(&start).chain(&proposals) {
        assert_eq!(
            claudette::remote_access::scope::method_scope(m),
            Some(claudette::remote_access::scope::MethodScope::MachineOnly),
            "{m}: factory data cannot be confined to a person grant"
        );
    }
}

#[test]
fn the_list_scanner_reads_one_line_and_many() {
    let src =
        "pub(crate) const A: &[&str] = &[\"x\", \"y\"];\nconst B: &[&str] = &[\n    \"z\",\n];\n";
    assert_eq!(const_str_list(src, "A"), ["x", "y"]);
    assert_eq!(const_str_list(src, "B"), ["z"]);
}

/// The local-CLI-only list is exactly the desktop's `doc.*` IPC methods
/// and the relay's path counters (`relay.stats`, #1130), so a new
/// local-only method cannot slip past the coverage check above without
/// either a row or a place on that list.
#[test]
fn local_cli_only_methods_are_the_desktop_document_and_relay_stats_methods() {
    let ipc = const_str_list(include_str!("../../src-tauri/src/ipc.rs"), "METHODS");
    let mut local: Vec<&str> = ipc
        .iter()
        .map(String::as_str)
        .filter(|m| m.starts_with("doc.") || *m == "relay.stats")
        .collect();
    local.sort_unstable();
    assert!(
        local.contains(&"relay.stats"),
        "relay.stats is an IPC method"
    );
    let mut listed = LOCAL_CLI_ONLY_METHODS.to_vec();
    listed.sort_unstable();
    assert_eq!(local, listed);
    // And the desktop refuses them for paired callers on its own too.
    let gate = include_str!("../../src-tauri/src/ipc_documents.rs");
    assert!(gate.contains("caller == Caller::PairedRemote && is_document_method(method)"));
    let gate = include_str!("../../src-tauri/src/ipc_local_cli.rs");
    assert!(gate.contains("caller == Caller::PairedRemote && is_local_cli_only(method)"));
    let ipc_source = include_str!("../../src-tauri/src/ipc.rs");
    assert!(ipc_source.contains("crate::ipc_local_cli::check_caller(caller, method)?;"));
    assert!(ipc_source.contains("crate::ipc_local_cli::hide_from_remote(&mut value);"));
}

#[test]
fn the_scanner_skips_nested_matches() {
    let source = r#"
fn dispatch() {
    match method {
        "outer" => match level {
            "nested" => 1,
        },
        "a" | "b" => 2,
        _ => Err(format!("Unknown method")),
    }
}
"#;
    let arms = match_arms(source, "fn dispatch(", "_ => Err(format!(\"Unknown method");
    assert_eq!(arms, ["outer", "a", "b"]);
}

/// The text of the `match` arm for `method`: from its pattern to the next
/// arm at the same indentation.
fn arm_body<'a>(source: &'a str, method: &str) -> &'a str {
    let pattern = format!("\"{method}\" =>");
    let start = source
        .find(&pattern)
        .unwrap_or_else(|| panic!("no arm for {method}"));
    let indent = source[..start].len() - source[..start].trim_end_matches(' ').len();
    let rest = &source[start + pattern.len()..];
    let next_arm = format!("\n{}\"", " ".repeat(indent));
    let end = rest.find(&next_arm).unwrap_or(rest.len());
    &rest[..end]
}

/// Methods that take a caller-supplied worktree path, file path and
/// revision must confine them to shared workspaces in every host
/// (`claudette::remote_access::confine`). The desktop host can't be driven
/// in a test without a running app, so its arms are checked here.
#[test]
fn caller_supplied_diff_paths_are_confined_in_both_hosts() {
    let desktop = include_str!("../../src-tauri/src/remote_host.rs");
    let standalone = include_str!("../src/handler.rs");
    for method in ["load_file_diff", "load_commit_file_diff"] {
        assert!(
            arm_body(desktop, method).contains("self.confine_diff("),
            "desktop host's {method} doesn't confine its paths"
        );
        assert!(
            arm_body(standalone, method).contains("remote_access::confine::diff_request("),
            "standalone {method} doesn't confine its paths"
        );
    }
}
