use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::*;
use crate::backend::{Emitter, Worker, agent_runtime};
use crate::os::ipc::{LiveSnapshot, UiRequest, UiSink};

// ------------------------------------------------------------ connection strings

#[test]
fn parses_a_connection_string_with_a_port() {
    let c = parse_connection_string("claudette://studio.local:7700/tok123").unwrap();
    assert_eq!(
        c,
        ConnectionString {
            host: "studio.local".into(),
            port: 7700,
            token: "tok123".into()
        }
    );
}

#[test]
fn connection_string_port_defaults_to_7683_and_whitespace_is_ignored() {
    let c = parse_connection_string("  claudette://studio/tok \n").unwrap();
    assert_eq!(
        (c.host.as_str(), c.port, c.token.as_str()),
        ("studio", 7683, "tok")
    );
}

#[test]
fn connection_string_accepts_a_bracketed_ipv6_host() {
    let c = parse_connection_string("claudette://[fe80::1]:7683/t").unwrap();
    assert_eq!((c.host.as_str(), c.port), ("fe80::1", 7683));
    let c = parse_connection_string("claudette://[::1]/t").unwrap();
    assert_eq!((c.host.as_str(), c.port), ("::1", DEFAULT_PORT));
}

#[test]
fn bad_connection_strings_are_refused() {
    for bad in [
        "https://host:7683/t",
        "claudette://host:7683",
        "claudette://host:7683/",
        "claudette://host:notaport/t",
        "claudette://:7683/t",
        "claudette://[::1/t",
    ] {
        assert!(
            parse_connection_string(bad).is_err(),
            "{bad} should be refused"
        );
    }
}

// ------------------------------------------------------------ helpers

#[test]
fn advertised_prefixes_match_saved_pins() {
    let saved = vec!["abcdef0123".to_string()];
    assert!(fingerprint_matches_any("abcdef", &saved));
    assert!(!fingerprint_matches_any("ffff", &saved));
    // An empty advertisement never matches (it would match everything).
    assert!(!fingerprint_matches_any("", &saved));
}

#[test]
fn rpc_result_unwraps_results_and_errors() {
    assert_eq!(
        rpc_result(json!({"id": 1, "result": {"a": 1}})).unwrap(),
        json!({"a": 1})
    );
    assert_eq!(rpc_result(json!({"id": 1})).unwrap(), Value::Null);
    assert_eq!(
        rpc_result(json!({"id": 1, "error": {"code": -1, "message": "nope"}})).unwrap_err(),
        "nope"
    );
}

#[test]
fn a_closed_link_is_not_a_refusal() {
    use super::client::{CallError, outcome};
    let error = |id: Option<u8>, code: i64| {
        let mut v = json!({"error": {"code": code, "message": "x"}});
        if let Some(id) = id {
            v["id"] = json!(id);
        }
        outcome(v)
    };
    let closed = claudette::transport::CONNECTION_CLOSED_CODE;
    assert_eq!(error(None, closed), Err(CallError::Lost("x".into())));
    assert_eq!(error(Some(1), closed), Err(CallError::Rejected("x".into())));
    assert_eq!(error(Some(1), -1), Err(CallError::Rejected("x".into())));
}

#[test]
fn fingerprints_are_grouped_for_reading() {
    assert_eq!(format_fingerprint("abcdef012345", 3), "AB:CD:EF");
    assert_eq!(format_fingerprint("ab", 8), "AB");
}

// ------------------------------------------------------------ outbound bus

#[test]
fn outbound_envelope_aliases_session_id_on_agent_stream() {
    let env = bus::outbound_envelope(
        "agent-stream",
        json!({"workspace_id": "w", "chat_session_id": "c", "event": {}}),
    )
    .unwrap();
    assert_eq!(env["event"], "agent-stream");
    assert_eq!(env["payload"]["chat_session_id"], "c");
    assert_eq!(env["payload"]["session_id"], "c");
}

#[test]
fn outbound_envelope_drops_events_relayed_from_another_machine() {
    assert!(
        bus::outbound_envelope(
            "agent-stream",
            json!({"chat_session_id": "c", "remote_connection_id": "peer"})
        )
        .is_none()
    );
}

#[test]
fn outbound_envelope_strips_child_process_argv() {
    let env = bus::outbound_envelope(
        claudette::process_watch::EVENT_NAME,
        json!({"chat_session_id": "c", "sampled_at": 1, "processes": [{"pid": 2, "ppid": 1,
            "name": "claude", "argv_summary": "claude -p --key=secret", "agent_cli": "claude",
            "started_at_ms": null}]}),
    )
    .unwrap();
    assert!(!env.to_string().contains("secret"));
    assert!(env["payload"]["processes"][0].get("argv_summary").is_none());
}

#[test]
fn outbound_envelope_reduces_child_runs_to_their_program() {
    let env = bus::outbound_envelope(
        bus::CHILD_RUN_UPDATED_EVENT,
        json!({"id": "r1", "session_id": "c", "name": "review",
            "command": "/usr/local/bin/claude -p --api-key=s3cret", "harness": "claude",
            "pid": 42, "status": "running", "exit_code": null, "summary": null,
            "log_path": "/Users/me/Library/claudette/child-runs/r1.log", "started_at": "t",
            "updated_at": "t", "finished_at": null, "stop_requested": false}),
    )
    .unwrap();
    assert!(!env.to_string().contains("s3cret"));
    assert_eq!(env["payload"]["command"], "claude");
    assert!(env["payload"].get("log_path").is_none());
}

#[test]
fn outbound_envelope_leaves_other_events_untouched() {
    let env = bus::outbound_envelope("pty-exit", json!({"pty_id": 3})).unwrap();
    assert_eq!(env, json!({"event": "pty-exit", "payload": {"pty_id": 3}}));
}

// ------------------------------------------------------------ mDNS list

fn server(host: &str, port: u16) -> Discovered {
    Discovered {
        name: "studio".into(),
        host: host.into(),
        port,
        cert_fingerprint_prefix: "abcd".into(),
        is_paired: false,
    }
}

#[test]
fn nearby_list_adds_replaces_and_removes() {
    let mut seen = Vec::new();
    assert!(mdns::apply(
        &mut seen,
        "a._claudette._tcp.local.",
        Some(server("h", 1))
    ));
    // The same resolution again changes nothing.
    assert!(!mdns::apply(
        &mut seen,
        "a._claudette._tcp.local.",
        Some(server("h", 1))
    ));
    // A new name for the same host:port replaces the old entry.
    assert!(mdns::apply(
        &mut seen,
        "b._claudette._tcp.local.",
        Some(server("h", 1))
    ));
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "b._claudette._tcp.local.");
    assert!(mdns::apply(
        &mut seen,
        "c._claudette._tcp.local.",
        Some(server("h2", 1))
    ));
    assert!(mdns::apply(&mut seen, "b._claudette._tcp.local.", None));
    assert_eq!(seen.len(), 1);
    assert!(!mdns::apply(&mut seen, "zzz", None));
}

#[test]
fn advertisement_matches_the_server_crates() {
    // `claudette_server::mdns::advertise`: "<name> (<hostname>)" and the
    // version / name / fingerprint TXT keys.
    assert_eq!(mdns::instance_name("Studio", "mac"), "Studio (mac)");
    let keys: Vec<&str> = mdns::txt_entries("Studio", "abcd")
        .iter()
        .map(|(k, _)| *k)
        .collect();
    assert_eq!(keys, ["version", "name", "fingerprint"]);
    assert_eq!(mdns::SERVICE, "_claudette._tcp");
}

#[cfg(target_os = "macos")]
#[test]
fn bonjour_txt_records_round_trip() {
    use mdns::bonjour::{encode_txt, txt_value};
    let rec = encode_txt(&[
        ("version", "0.30.0"),
        ("name", "Studio"),
        ("fingerprint", "abcd"),
    ]);
    assert_eq!(rec[0] as usize, "version=0.30.0".len());
    assert_eq!(txt_value(&rec, "name").as_deref(), Some("Studio"));
    assert_eq!(txt_value(&rec, "fingerprint").as_deref(), Some("abcd"));
    assert_eq!(txt_value(&rec, "missing"), None);
    // A truncated record is read up to where it ends.
    assert_eq!(
        txt_value(&rec[..rec.len() - 2], "fingerprint").as_deref(),
        Some("ab")
    );
    // Entries too long for one length byte are skipped.
    let long = "x".repeat(300);
    assert!(encode_txt(&[("k", &long)]).is_empty());
}

// ------------------------------------------------------------ host contract

/// Every method in the frozen share-host list is answered here, by the host
/// or by the IPC router it falls through to.
#[test]
fn host_methods_cover_the_remote_contract() {
    use crate::contract_tests::{REMOTE_HOST_METHODS, names};
    let contract: Vec<&str> = names(REMOTE_HOST_METHODS).collect();
    assert!(contract.len() >= 15, "read {contract:?}");
    let routed: Vec<&str> = crate::os::ipc::all_methods().collect();
    let missing: Vec<&&str> = contract
        .iter()
        .filter(|m| !host::HOST_METHODS.contains(m) && !routed.contains(m))
        .collect();
    assert!(
        missing.is_empty(),
        "not served by the egui host: {missing:?}"
    );
}

#[test]
fn create_workspace_takes_the_servers_repository_id() {
    let mut p = json!({"repository_id": "r1", "name": "x"});
    host::alias_create_workspace("create_workspace", &mut p);
    assert_eq!(p["repo_id"], "r1");
    let mut p = json!({"repository_id": "r1", "number": 7});
    host::alias_create_workspace("create_review_workspace", &mut p);
    assert_eq!(p["repo_id"], "r1");
    let mut p = json!({"repo_id": "keep", "repository_id": "r1"});
    host::alias_create_workspace("create_workspace", &mut p);
    assert_eq!(p["repo_id"], "keep");
    let mut p = json!({"repository_id": "r1"});
    host::alias_create_workspace("list_workspaces", &mut p);
    assert!(p.get("repo_id").is_none());
}

#[test]
fn documents_are_local_cli_only() {
    assert!(crate::os::ipc::is_document_method("doc.search"));
    assert!(!crate::os::ipc::is_document_method("docs_list"));
}

// ------------------------------------------------------------ end to end

fn worker(db_path: std::path::PathBuf) -> Worker {
    let (emitter, events) = Emitter::test_pair();
    std::mem::forget(events);
    Worker {
        db_path,
        emitter,
        running: Arc::default(),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    }
}

/// Share → pair over real WSS (pinned certificate) → serve calls from this
/// shell's data → refuse documents → count the client → revoke → stop.
#[test]
fn a_paired_client_drives_the_in_process_host() {
    use claudette::transport::Transport;
    use claudette::transport::ws::WebSocketTransport;

    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = claudette::db::Database::open(&db_path).unwrap();
    let mut repo = crate::state::tests_support::repository("r");
    repo.path = dir.path().to_string_lossy().to_string();
    db.insert_repository(&repo).unwrap();
    db.insert_workspace(&crate::state::tests_support::workspace("w1"))
        .unwrap();
    drop(db);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let ui: UiSink = Arc::new(|r: UiRequest| {
            let _ = r.reply.send(Ok(json!({"ok": true})));
        });
        let bridge = (Arc::new(Mutex::new(LiveSnapshot::default())), ui);
        let host = host::EguiRpcHost::attach_with(worker(db_path), Some(bridge));
        let cfg = dir.path().join("server");
        super::cert::ensure(&cfg).unwrap();
        let mut handle = claudette_server::start(
            claudette_server::ServerOptions {
                port: 0,
                bind: "127.0.0.1".into(),
                name: Some("Test host".into()),
                no_mdns: true,
                config_path: Some(cfg.join("server.toml")),
                tls_dir: Some(cfg.clone()),
            },
            host.clone(),
        )
        .await
        .unwrap();
        let token = parse_connection_string(&handle.connection_string)
            .unwrap()
            .token;

        // A wrong pin is refused before anything is sent.
        let wrong = WebSocketTransport::connect("127.0.0.1", handle.port, Some("00")).await;
        assert!(wrong.is_err());

        let conn =
            WebSocketTransport::connect("127.0.0.1", handle.port, Some(&handle.cert_fingerprint))
                .await
                .unwrap();
        assert_eq!(conn.cert_fingerprint, handle.cert_fingerprint);
        let t = conn.transport;
        let auth = t.authenticate_pairing(&token, "test-device").await.unwrap();
        assert_eq!(auth.server_name, "Test host");
        assert!(auth.session_token.is_some());

        let call = |method: &'static str, params: Value| {
            let t = &t;
            async move {
                rpc_result(
                    t.send(json!({"method": method, "params": params}))
                        .await
                        .unwrap(),
                )
            }
        };
        let data = call("load_initial_data", json!({})).await.unwrap();
        assert_eq!(data["repositories"][0]["id"], "r");
        assert_eq!(data["workspaces"][0]["id"], "w1");
        assert!(data.get("manual_workspace_order_repo_ids").is_some());

        // Falls through to the IPC router as a paired-remote caller.
        let listed = call("list_workspaces", json!({})).await.unwrap();
        assert!(listed.to_string().contains("w1"));
        let caps = call("capabilities", json!({})).await.unwrap();
        let methods = caps["methods"].as_array().unwrap();
        assert!(
            methods
                .iter()
                .all(|m| !m.as_str().unwrap().starts_with("doc."))
        );
        let doc = call("doc.search", json!({"query": "x"})).await.unwrap_err();
        assert!(doc.contains("only available to the local CLI"), "{doc}");

        assert_eq!(host.connected_clients(), 1);
        let revoked = call("revoke_session", json!({})).await.unwrap();
        assert_eq!(revoked["revoked"], true);
        let _ = t.close().await;
        handle.stop_and_wait().await;
        host.detach();
    });
}

/// Live Bonjour: advertise, then find the advertisement by browsing.
/// Opt-in (`--ignored`): it talks to the real mDNSResponder.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "talks to the system mDNSResponder"]
fn bonjour_finds_its_own_advertisement() {
    let fp = "feedfacecafe0000";
    let _advert = mdns::bonjour::advertise(
        "claudette-egui-test",
        45_123,
        &mdns::txt_entries("Bonjour test", fp),
    )
    .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = mdns::bonjour::browse(mdns::SERVICE, |_, server| {
            if let Some(s) = server
                && s.port == 45_123
            {
                let _ = tx.send(s);
            }
        });
    });
    let found = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert_eq!(found.name, "Bonjour test");
    assert_eq!(found.cert_fingerprint_prefix, fp);
}

#[test]
fn the_self_signed_certificate_loads_and_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    cert::ensure(dir.path()).unwrap();
    // rustls accepts the pair (the same loader the server uses).
    claudette_server::tls::load_or_generate_tls(dir.path()).unwrap();
    let fp = claudette_server::tls::cert_fingerprint(dir.path()).unwrap();
    assert_eq!(fp.len(), 64);
    // An existing certificate is never replaced (paired pins stay valid).
    cert::ensure(dir.path()).unwrap();
    assert_eq!(
        claudette_server::tls::cert_fingerprint(dir.path()).unwrap(),
        fp
    );
    let pem = std::fs::read_to_string(dir.path().join("cert.pem")).unwrap();
    assert!(pem.starts_with("-----BEGIN CERTIFICATE-----\n"));
    assert!(pem.lines().all(|l| l.len() <= 64));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("key.pem"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "key.pem must not be readable by others");
    }
}
