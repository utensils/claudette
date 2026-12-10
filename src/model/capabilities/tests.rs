use super::*;
use serde_json::json;

fn baseline() -> Vec<String> {
    BASELINE_FEATURES.iter().map(|f| f.to_string()).collect()
}

/// A legacy headless server's reply is the bare unknown-method error.
#[test]
fn a_legacy_server_means_baseline_features() {
    assert_eq!(
        features_from_reply(Err("Unknown method: capabilities")),
        Ok(baseline())
    );
}

/// A legacy desktop answers with the CLI's record and no `features`.
#[test]
fn a_legacy_desktop_reply_means_baseline_features() {
    let legacy = json!({
        "protocol": "claudette-ipc",
        "version": 1,
        "app_version": "0.30.0",
        "methods": ["capabilities", "version"],
    });
    assert_eq!(features_from_reply(Ok(&legacy)), Ok(baseline()));
    // The extended type still reads it (a newer client, older host).
    let parsed: Capabilities = serde_json::from_value(legacy).unwrap();
    assert_eq!(parsed.remote_protocol, 0);
    assert_eq!(parsed.host_kind, None);
    assert_eq!(parsed.features, None);
}

/// A refusal or transport failure is not a legacy answer.
#[test]
fn other_errors_are_not_read_as_baseline() {
    assert_eq!(
        features_from_reply(Err("Must authenticate first")),
        Err("Must authenticate first".to_string())
    );
}

/// A newer host's unknown features and fields don't break the parse.
#[test]
fn unknown_features_and_fields_from_a_newer_host_are_kept_and_ignored() {
    let newer = json!({
        "protocol": "claudette-ws",
        "version": 1,
        "app_version": "9.9.9",
        "methods": [],
        "remote_protocol": 7,
        "host_kind": "toaster",
        "features": ["chat", "teleport"],
        "something_new": {"x": 1},
    });
    assert_eq!(
        features_from_reply(Ok(&newer)),
        Ok(vec!["chat".to_string(), "teleport".to_string()])
    );
    let parsed: Capabilities = serde_json::from_value(newer).unwrap();
    assert_eq!(parsed.host_kind.as_deref(), Some("toaster"));
    assert_eq!(parsed.remote_protocol, 7);
}

#[test]
fn the_reply_carries_the_documented_shape() {
    let value = serde_json::to_value(reply(
        HostKind::Server,
        "claudette-ws",
        1,
        "1.2.3",
        &["b", "a"],
    ))
    .unwrap();
    assert_eq!(
        value,
        json!({
            "protocol": "claudette-ws",
            "version": 1,
            "app_version": "1.2.3",
            "methods": ["a", "b"],
            "remote_protocol": REMOTE_PROTOCOL,
            "host_kind": "server",
            "features": host_features(HostKind::Server),
        })
    );
}

/// Every host advertises at least the baseline: a host that drops a
/// baseline feature would look, to an older phone, like it has it.
#[test]
fn every_host_advertises_the_baseline() {
    for kind in [HostKind::Desktop, HostKind::Server] {
        let features = host_features(kind);
        for f in BASELINE_FEATURES {
            assert!(features.contains(f), "{kind:?} lacks baseline {f}");
        }
    }
}

/// Factories are advertised where their methods reach remote callers:
/// the desktop (#1187), never the headless server, which serves none.
#[test]
fn only_the_desktop_advertises_factories() {
    assert!(host_features(HostKind::Desktop).contains(&factories::FACTORIES));
    assert!(!host_features(HostKind::Server).contains(&factories::FACTORIES));
}

/// The role check is default deny: a mobile method without a row is
/// refused for everyone. `capabilities` must stay reachable by every
/// role, or a Viewer phone could not gate anything.
#[test]
fn every_mobile_method_has_a_role_and_a_scope() {
    use crate::remote_access::{Role, methods::required_role, scope::method_scope};
    let all = mobile_methods(HostKind::Desktop)
        .into_iter()
        .chain(mobile_methods(HostKind::Server));
    for m in all {
        assert!(required_role(m).is_some(), "{m} has no remote role");
        assert!(method_scope(m).is_some(), "{m} has no scope rule");
    }
    assert_eq!(required_role("capabilities"), Some(Role::Viewer));
}

/// The baseline is what a client assumes of a v0.29/v0.30 host, so it is
/// frozen: adding a string would make a newer phone offer that feature to
/// a legacy host that answers `Unknown method`. A feature both hosts serve
/// goes in its area with `Hosts::Both`.
#[test]
fn the_baseline_is_frozen_at_seven_features() {
    assert_eq!(
        BASELINE_FEATURES,
        [
            "chat",
            "plan_approval",
            "agent_questions",
            "permission_prompts",
            "diff",
            "chat_snapshot",
            "restore_workspace",
        ]
    );
}

/// Area declarations stay unambiguous: no area re-declares a baseline
/// feature or another area's feature or method, an area method never
/// shadows a row in the shared role and scope tables, and the handshake
/// is not re-declared in an area.
#[test]
fn area_declarations_are_unique_and_separate_from_the_shared_tables() {
    use crate::remote_access::{methods::REMOTE_METHODS, scope::METHOD_SCOPES};
    let mut features: Vec<&str> = BASELINE_FEATURES.to_vec();
    let mut methods = vec![CAPABILITIES];
    for area in AREAS {
        for f in area.features {
            assert!(
                !features.contains(&f.name),
                "feature {} declared twice",
                f.name
            );
            features.push(f.name);
        }
        for m in area.methods {
            assert!(
                !methods.contains(&m.name),
                "method {} declared twice",
                m.name
            );
            methods.push(m.name);
            assert!(
                !REMOTE_METHODS.iter().any(|(n, _)| *n == m.name),
                "{} is both an area method and a REMOTE_METHODS row",
                m.name
            );
            assert!(
                !METHOD_SCOPES.iter().any(|(n, _)| *n == m.name),
                "{} is both an area method and a METHOD_SCOPES row",
                m.name
            );
        }
    }
}

/// An area method's declared role and scope are what the role check uses.
#[test]
fn area_rows_are_collected_by_the_shared_lookups() {
    use crate::remote_access::{methods::required_role, scope::method_scope};
    for m in AREAS.iter().flat_map(|a| a.methods) {
        assert_eq!(required_role(m.name), Some(m.role), "{}", m.name);
        assert_eq!(method_scope(m.name), Some(m.scope), "{}", m.name);
    }
}

#[test]
fn hosts_serve_what_they_name() {
    assert!(Hosts::Both.serves(HostKind::Desktop) && Hosts::Both.serves(HostKind::Server));
    assert!(Hosts::DesktopOnly.serves(HostKind::Desktop));
    assert!(!Hosts::DesktopOnly.serves(HostKind::Server));
    assert!(Hosts::ServerOnly.serves(HostKind::Server));
    assert!(!Hosts::ServerOnly.serves(HostKind::Desktop));
}

/// An older client reads a reply that carries the caller's `role` (#1203)
/// exactly as before: same features, and the typed record still parses,
/// whatever the role string.
#[test]
fn a_reply_with_a_role_reads_as_before_for_an_older_client() {
    for role in ["viewer", "owner", "a_role_from_the_future"] {
        let with_role = json!({
            "protocol": "claudette-ws",
            "version": 1,
            "app_version": "1.0.0",
            "methods": [],
            "remote_protocol": REMOTE_PROTOCOL,
            "host_kind": "server",
            "features": ["chat", "diff"],
            "role": role,
        });
        assert_eq!(
            features_from_reply(Ok(&with_role)),
            Ok(vec!["chat".to_string(), "diff".to_string()])
        );
        let parsed: Capabilities = serde_json::from_value(with_role).unwrap();
        assert_eq!(parsed.role.as_deref(), Some(role));
        assert_eq!(parsed.features.unwrap(), ["chat", "diff"]);
    }
}
