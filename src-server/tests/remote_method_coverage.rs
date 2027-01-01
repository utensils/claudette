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

use claudette::model::capabilities::{AREAS, CAPABILITIES, HostKind, mobile_methods};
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

/// The headless server advertises exactly the methods its handler serves:
/// `mobile::HANDLER_METHODS` is kept equal to the handler's arms.
#[test]
fn the_servers_advertised_methods_match_its_handler() {
    let mut arms = match_arms(
        include_str!("../src/handler.rs"),
        "pub async fn dispatch(",
        "_ => Err(format!(\"Unknown method",
    );
    let mut advertised: Vec<String> = claudette_server::mobile::HANDLER_METHODS
        .iter()
        .map(|m| m.to_string())
        .collect();
    arms.sort();
    advertised.sort();
    assert_eq!(advertised, arms);
}

/// Both hosts reach their mobile module through one guard arm, so mobile
/// methods are added there without editing the dispatchers again; and the
/// desktop's CLI `capabilities` arm answers from the same record.
#[test]
fn both_hosts_route_mobile_methods_to_their_mobile_module() {
    let standalone = include_str!("../src/handler.rs");
    let standalone = &standalone[standalone.find("pub async fn dispatch(").unwrap()..];
    assert!(
        standalone.contains("m if crate::mobile::handles(m) =>")
            && standalone.contains("crate::mobile::dispatch(state, m, params)"),
        "handler.rs no longer routes mobile methods to mobile.rs"
    );
    let desktop = include_str!("../../src-tauri/src/remote_host.rs");
    let desktop = &desktop[desktop.find("impl RpcHost for TauriRpcHost").unwrap()..];
    assert!(
        desktop.contains("m if crate::mobile_rpc::handles(m) =>")
            && desktop.contains("crate::mobile_rpc::dispatch(app, m, &params)"),
        "remote_host.rs no longer routes mobile methods to mobile_rpc.rs"
    );
    let ipc = include_str!("../../src-tauri/src/ipc.rs");
    assert!(
        arm_body(ipc, "capabilities").contains("crate::mobile_rpc::capabilities_reply()"),
        "ipc.rs's capabilities arm doesn't answer from mobile_rpc::capabilities_reply"
    );
}

/// The string-literal arms of every top-level `match` from `start` to the
/// file's test module (or its end): a mobile module's dispatch arms.
fn dispatch_arms(source: &str, start: &str) -> Vec<String> {
    let from = source
        .find(start)
        .unwrap_or_else(|| panic!("{start} not found"));
    let body = &source[from..];
    let body = &body[..body.find("#[cfg(test)]").unwrap_or(body.len())];
    let mut indent = None;
    let mut arms = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim_start();
        let Some((pattern, _)) = trimmed
            .strip_prefix('"')
            .and_then(|rest| rest.split_once(" =>"))
        else {
            continue;
        };
        let this_indent = line.len() - trimmed.len();
        if *indent.get_or_insert(this_indent) != this_indent {
            continue;
        }
        for name in format!("\"{pattern}").split('|') {
            arms.push(name.trim().trim_matches('"').to_string());
        }
    }
    arms
}

/// Each host's mobile module files: the handshake's, then one per area.
fn mobile_files(kind: HostKind) -> (&'static str, Vec<(&'static str, &'static str)>) {
    match kind {
        HostKind::Server => (
            include_str!("../src/mobile/mod.rs"),
            vec![
                ("inbox", include_str!("../src/mobile/inbox.rs")),
                ("changes", include_str!("../src/mobile/changes.rs")),
                ("usage", include_str!("../src/mobile/usage.rs")),
                ("factories", include_str!("../src/mobile/factories.rs")),
            ],
        ),
        HostKind::Desktop => (
            include_str!("../../src-tauri/src/mobile_rpc/mod.rs"),
            vec![
                (
                    "inbox",
                    include_str!("../../src-tauri/src/mobile_rpc/inbox.rs"),
                ),
                (
                    "changes",
                    include_str!("../../src-tauri/src/mobile_rpc/changes.rs"),
                ),
                (
                    "usage",
                    include_str!("../../src-tauri/src/mobile_rpc/usage.rs"),
                ),
                (
                    "factories",
                    include_str!("../../src-tauri/src/mobile_rpc/factories.rs"),
                ),
            ],
        ),
    }
}

/// Every mobile method is served, on each host its declaration names, by
/// that area's file there (the handshake by the module itself); and every
/// arm in those files is declared, for that host and area, with a role.
#[test]
fn every_mobile_method_is_served_by_each_host_that_claims_it() {
    for kind in [HostKind::Server, HostKind::Desktop] {
        let (module, areas) = mobile_files(kind);
        let module_arms = dispatch_arms(module, "async fn dispatch(");
        assert_eq!(module_arms, [CAPABILITIES], "{kind:?} mobile module");
        assert_eq!(
            areas.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            AREAS.iter().map(|a| a.name).collect::<Vec<_>>(),
            "{kind:?}: an area has no file in this test"
        );
        for (area, (name, source)) in AREAS.iter().zip(&areas) {
            let arms = dispatch_arms(source, "async fn dispatch(");
            for m in area.methods.iter().filter(|m| m.hosts.serves(kind)) {
                assert!(
                    arms.iter().any(|a| a == m.name),
                    "{kind:?} {name}.rs doesn't serve {}, which it claims",
                    m.name
                );
            }
            for arm in &arms {
                assert!(
                    area.methods
                        .iter()
                        .any(|m| m.name == arm && m.hosts.serves(kind)),
                    "{kind:?} {name}.rs serves {arm}, not declared for it in its area"
                );
                assert!(required_role(arm).is_some(), "{arm} has no role");
            }
        }
    }
}

/// A mobile method never reuses a name the headless handler already
/// serves: the guard arm would never be reached (or would shadow it).
#[test]
fn no_mobile_method_collides_with_a_handler_method() {
    let handler = match_arms(
        include_str!("../src/handler.rs"),
        "pub async fn dispatch(",
        "_ => Err(format!(\"Unknown method",
    );
    let mut all: Vec<&str> = mobile_methods(HostKind::Server);
    all.extend(mobile_methods(HostKind::Desktop));
    let clashes: Vec<&&str> = all
        .iter()
        .filter(|m| **m != CAPABILITIES && handler.iter().any(|h| h == *m))
        .collect();
    assert!(
        clashes.is_empty(),
        "mobile methods clash with handler.rs: {clashes:?}"
    );
}

/// The `"doc.…"` string constants of `ipc_documents.rs`: the desktop's
/// document methods.
fn document_methods(source: &str) -> Vec<String> {
    source
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub(crate) const "))
        .filter_map(|l| l.split_once(": &str = \""))
        .filter_map(|(_, rest)| rest.split_once('"'))
        .map(|(name, _)| name.to_string())
        .filter(|name| name.starts_with("doc."))
        .collect()
}

/// A mobile method never reuses a name the desktop already serves. Its
/// factory branch (`factory/ipc.rs`, `start.rs`, `proposals.rs`) runs in
/// `dispatch_rpc` before the mobile arm, and the host's own arms come
/// before it in the same `match`, so a clash would be shadowed without a
/// word; a clash with the IPC router or the document methods would split
/// one name between two handlers.
#[test]
fn no_mobile_method_collides_with_a_desktop_method() {
    let factory_ipc = include_str!("../../src-tauri/src/commands/factory/ipc.rs");
    let ipc = include_str!("../../src-tauri/src/ipc.rs");
    let documents = document_methods(include_str!("../../src-tauri/src/ipc_documents.rs"));
    assert_eq!(
        documents,
        ["doc.publish", "doc.search", "doc.meta", "doc.decisions"],
        "scanner missed one"
    );
    let desktop: Vec<(&str, Vec<String>)> = vec![
        ("factory/ipc.rs", const_str_list(factory_ipc, "METHODS")),
        (
            "factory/start.rs",
            const_str_list(
                include_str!("../../src-tauri/src/commands/factory/start.rs"),
                "IPC_METHODS",
            ),
        ),
        (
            "factory/proposals.rs",
            const_str_list(
                include_str!("../../src-tauri/src/commands/factory/proposals.rs"),
                "IPC_METHODS",
            ),
        ),
        ("ipc_documents.rs", documents),
        (
            "remote_host.rs",
            match_arms(
                include_str!("../../src-tauri/src/remote_host.rs"),
                "impl RpcHost for TauriRpcHost",
                "fn subscribe(",
            ),
        ),
        (
            "ipc.rs dispatch_method",
            match_arms(
                ipc,
                "async fn dispatch_method(",
                "other => Err(format!(\"Unknown method",
            ),
        ),
        ("ipc.rs METHODS", const_str_list(ipc, "METHODS")),
    ];
    for (surface, methods) in &desktop {
        assert!(!methods.is_empty(), "{surface}: scanner found nothing");
    }
    let mut mobile: Vec<&str> = mobile_methods(HostKind::Server);
    mobile.extend(mobile_methods(HostKind::Desktop));
    for m in mobile.iter().filter(|m| **m != CAPABILITIES) {
        for (surface, methods) in &desktop {
            assert!(
                !methods.iter().any(|d| d == m),
                "mobile method {m} clashes with {surface}"
            );
        }
    }
}

/// The desktop host hands an answer over with its caller's role, which decides
/// whether it may grant a permission that lasts (#1535). The local path, which
/// has no role, must not serve it.
#[test]
fn the_desktop_host_answers_with_the_callers_role() {
    let host = include_str!("../../src-tauri/src/remote_host.rs");
    let arm = host.split_once("\"submit_agent_answer\" => {").unwrap().1;
    let arm = &arm[..arm.find('}').unwrap()];
    assert!(
        arm.contains("crate::ipc::submit_remote_answer(app, &params, caller.role)"),
        "{arm}"
    );
    let ipc = include_str!("../../src-tauri/src/ipc.rs");
    let served = ipc.split_once("async fn submit_remote_answer(").unwrap().1;
    let served = &served[..served.find("\n}\n").unwrap()];
    assert!(
        served.contains("submit_answer(app, params, Some(role))"),
        "{served}"
    );
    // The option the user pressed goes along, on both of the desktop's paths.
    let answer = ipc.split_once("async fn submit_answer(").unwrap().1;
    let answer = &answer[..answer.find("\n}\n").unwrap()];
    assert!(answer.contains(".get(\"option_id\")"), "{answer}");
    let sent = "annotations,\n        option_id,\n        remote,";
    assert!(answer.contains(sent), "{answer}");
    let gui = include_str!("../../src-tauri/src/commands/chat/interaction.rs");
    let gui = gui
        .split_once("pub async fn submit_agent_answer(")
        .unwrap()
        .1;
    let gui = &gui[..gui.find("\n}\n").unwrap()];
    assert!(
        gui.contains("annotations,\n        option_id,\n        None,"),
        "{gui}"
    );
}

/// Every Rust source of the desktop app, without its test modules.
fn desktop_sources(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            desktop_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            && !path.to_string_lossy().ends_with("tests.rs")
        {
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
            out.push((path.to_string_lossy().replace('\\', "/"), code.into()));
        }
    }
}

/// Prompts typed on claude.ai are saved without an author, so they count as
/// the owner's (D101). That holds while only this machine can turn Claude
/// Remote Control on: no paired or relayed device, and nothing that serves
/// one, may reach the command.
#[test]
fn no_remote_caller_can_turn_claude_remote_control_on() {
    let mut sources = Vec::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src-tauri/src");
    desktop_sources(&root, &mut sources);
    let using = |name: &str| -> Vec<&str> {
        let mut files: Vec<&str> = sources
            .iter()
            .filter(|(_, code)| code.contains(name))
            .map(|(path, _)| path.split("src-tauri/src/").last().unwrap())
            .collect();
        files.sort_unstable();
        files
    };
    let module = "commands/chat/remote_control.rs";
    // The window's command, registered in `main.rs`.
    assert_eq!(using("set_claude_remote_control"), [module, "main.rs"]);
    // What switches it on in the agent, and what saves what is typed there.
    assert_eq!(using(".set_remote_control("), [module]);
    assert_eq!(using("ensure_remote_control_monitor("), [module]);
    // Turned on again after a restart only for a chat that had it on.
    let send = "commands/chat/send.rs";
    let again = "reenable_remote_control_after_respawn(";
    assert_eq!(using(again), [module, send]);
    for method in [
        "set_claude_remote_control",
        "get_claude_remote_control_status",
    ] {
        assert_eq!(required_role(method), None, "{method}");
    }
}

/// The CLI echoes a steer. One it runs as a turn of its own must not pass
/// for a prompt typed on claude.ai: it would be saved a second time, without
/// the author who sent it.
#[test]
fn a_steer_is_known_to_the_remote_control_monitor_before_it_is_written() {
    let send = include_str!("../../src-tauri/src/commands/chat/send.rs");
    let steer = &send[send
        .find("pub async fn steer_queued_chat_message(")
        .unwrap()..];
    let known = steer.find("remember_steer_uuid(").unwrap();
    assert!(known < steer.find(".steer_user_message(").unwrap());
    let monitor = include_str!("../../src-tauri/src/commands/chat/remote_control.rs");
    let monitor = &monitor[monitor
        .find("async fn ensure_remote_control_monitor(")
        .unwrap()..];
    let saved = monitor.find("db.insert_chat_message(&msg)").unwrap();
    let guard = monitor.find("if typed_on_claude_ai && let Ok(db)").unwrap();
    assert!(guard < saved && saved - guard < 120);
}
