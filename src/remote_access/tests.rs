use serde_json::json;

use super::*;

fn caller(role: Role) -> CallerContext {
    CallerContext::paired_session("sess-1", "phone", role)
}

fn denied(role: Role, method: &str, params: Value) -> AccessDenied {
    authorize(&caller(role), method, params).expect_err("expected a refusal")
}

#[test]
fn roles_are_ordered_and_spelled_snake_case() {
    for pair in Role::ALL.windows(2) {
        assert!(
            pair[0] < pair[1],
            "{:?} should rank below {:?}",
            pair[0],
            pair[1]
        );
    }
    for role in Role::ALL {
        let wire = serde_json::to_value(role).unwrap();
        assert_eq!(wire, json!(role.as_str()));
        assert_eq!(serde_json::from_value::<Role>(wire).unwrap(), role);
    }
    // A role this build doesn't know must not silently become something.
    assert!(serde_json::from_value::<Role>(json!("admin")).is_err());
    assert_eq!(Role::legacy_default(), Role::Owner);
}

#[test]
fn a_method_missing_from_the_table_is_refused_even_for_owner() {
    let err = denied(Role::Owner, "no_such_method", json!({}));
    assert_eq!(
        err,
        AccessDenied::UnknownMethod {
            method: "no_such_method".into()
        }
    );
    // Wire text is unchanged from a host's own unknown-method error.
    assert_eq!(err.to_string(), "Unknown method: no_such_method");
}

#[test]
fn viewer_is_refused_sending_a_prompt() {
    let err = denied(
        Role::Viewer,
        "send_chat_message",
        json!({"permission_level": "readonly"}),
    );
    assert!(matches!(
        err,
        AccessDenied::RoleTooLow {
            required: Role::Collaborator,
            ..
        }
    ));
    assert!(authorize(&caller(Role::Viewer), "load_chat_history", json!({})).is_ok());
}

#[test]
fn collaborator_is_refused_tool_approval() {
    let err = denied(Role::Collaborator, "submit_agent_approval", json!({}));
    assert!(matches!(
        err,
        AccessDenied::RoleTooLow {
            required: Role::Approver,
            ..
        }
    ));
    assert!(
        authorize(
            &caller(Role::Collaborator),
            "submit_agent_answer",
            json!({})
        )
        .is_ok()
    );
}

#[test]
fn approver_is_refused_a_terminal() {
    let err = denied(Role::Approver, "spawn_pty", json!({}));
    assert!(matches!(
        err,
        AccessDenied::RoleTooLow {
            required: Role::Operator,
            ..
        }
    ));
    assert!(authorize(&caller(Role::Approver), "submit_agent_approval", json!({})).is_ok());
}

#[test]
fn operator_is_refused_settings() {
    let err = denied(Role::Operator, "set_app_setting", json!({"key": "theme"}));
    assert!(matches!(
        err,
        AccessDenied::RoleTooLow {
            required: Role::Owner,
            ..
        }
    ));
    assert!(authorize(&caller(Role::Operator), "spawn_pty", json!({})).is_ok());
}

#[test]
fn owner_may_call_every_listed_method() {
    for (method, _) in methods::REMOTE_METHODS {
        let call = authorize(&caller(Role::Owner), method, json!({"key": "theme"}))
            .unwrap_or_else(|e| panic!("owner refused {method}: {e}"));
        assert_eq!(call.method(), *method);
    }
}

#[test]
fn no_role_may_write_relay_or_role_grant_settings() {
    for key in [
        "relay_url",
        "RELAY_url",
        "relay_direct_connections",
        "remote_access_grants",
    ] {
        let err = denied(
            Role::Owner,
            "set_app_setting",
            json!({"key": key, "value": "x"}),
        );
        assert_eq!(err, AccessDenied::ProtectedSetting { key: key.into() });
    }
    assert!(
        authorize(
            &caller(Role::Owner),
            "set_app_setting",
            json!({"key": "theme"})
        )
        .is_ok()
    );
    assert!(check_remote_setting_write("relay_token").is_err());
    assert!(check_remote_setting_write("worktree_base_dir").is_ok());
}

fn level_after(role: Role, params: Value) -> Value {
    let call = authorize(&caller(role), "send_chat_message", params).unwrap();
    call.params()["permission_level"].clone()
}

#[test]
fn below_approver_a_prompt_is_clamped_to_an_approval_asking_level() {
    // Absent means "full" in both hosts; older clients send nothing.
    for params in [
        json!({"content": "hi"}),
        json!({"content": "hi", "permission_level": "full"}),
        json!({"content": "hi", "permission_level": 3}),
    ] {
        assert_eq!(
            level_after(Role::Collaborator, params.clone()),
            COLLABORATOR_MAX_PERMISSION_LEVEL,
            "{params}"
        );
    }
    // At or below the clamp: kept as asked.
    for level in ["readonly", "standard"] {
        assert_eq!(
            level_after(Role::Collaborator, json!({"permission_level": level})),
            level
        );
    }
    // Unknown levels already mean readonly to every backend; pin it.
    assert_eq!(
        level_after(Role::Collaborator, json!({"permission_level": "yolo"})),
        "readonly"
    );
    // The rest of the prompt is untouched.
    let call = authorize(
        &caller(Role::Collaborator),
        "send_chat_message",
        json!({"content": "hi", "model": "opus", "permission_level": "full"}),
    )
    .unwrap();
    assert_eq!(call.params()["content"], "hi");
    assert_eq!(call.params()["model"], "opus");
    // Non-object params can't smuggle an implicit "full".
    assert_eq!(level_after(Role::Collaborator, Value::Null), "standard");
}

#[test]
fn approvers_prompt_at_any_level() {
    assert_eq!(
        level_after(Role::Approver, json!({"permission_level": "full"})),
        "full"
    );
    let call = authorize(&caller(Role::Owner), "send_chat_message", json!({})).unwrap();
    assert!(call.params().get("permission_level").is_none());
}

#[test]
fn below_approver_steering_needs_a_session_that_asks_for_approval() {
    assert!(check_steer(&caller(Role::Collaborator), Some(false)).is_ok());
    for unsafe_or_unknown in [Some(true), None] {
        let err = check_steer(&caller(Role::Collaborator), unsafe_or_unknown).unwrap_err();
        assert_eq!(
            err,
            AccessDenied::RunningWithoutApproval {
                actual: Role::Collaborator
            }
        );
        assert_eq!(err.rpc_error()["data"]["required_role"], "approver");
    }
    for role in [Role::Approver, Role::Operator, Role::Owner] {
        assert!(check_steer(&caller(role), Some(true)).is_ok());
        assert!(check_steer(&caller(role), None).is_ok());
    }
}

#[test]
fn the_method_table_has_no_duplicate_rows() {
    let mut seen = std::collections::HashSet::new();
    for (method, _) in methods::REMOTE_METHODS {
        assert!(seen.insert(*method), "{method} is listed twice");
    }
}

#[test]
fn an_authorized_call_carries_the_params_that_were_checked() {
    let params = json!({"key": "theme", "value": "dark"});
    let call = authorize(&caller(Role::Owner), "set_app_setting", params.clone()).unwrap();
    assert_eq!(call.caller().session_id, "sess-1");
    let (who, method, checked) = call.into_parts();
    assert_eq!(who.role, Role::Owner);
    assert_eq!(method, "set_app_setting");
    assert_eq!(checked, params);
}

#[test]
fn a_refusal_is_a_structured_rpc_error() {
    let err = denied(Role::Viewer, "spawn_pty", json!({}));
    let rpc = err.rpc_error();
    assert_eq!(rpc["code"], FORBIDDEN_RPC_CODE);
    assert_eq!(rpc["data"]["code"], FORBIDDEN_CODE);
    assert_eq!(rpc["data"]["required_role"], "operator");
    assert_eq!(rpc["data"]["role"], "viewer");
    assert_eq!(
        rpc["message"],
        "Forbidden: spawn_pty needs the Operator role; this device is a Viewer"
    );
}

#[test]
fn below_approver_a_prompt_is_refused_while_the_agent_runs_without_approval() {
    let err = check_prompt(&caller(Role::Collaborator), Some(true)).unwrap_err();
    assert_eq!(
        err,
        AccessDenied::RunningWithoutApproval {
            actual: Role::Collaborator
        }
    );
    // Nothing running, or an agent that asks: the clamped prompt is fine.
    assert!(check_prompt(&caller(Role::Collaborator), None).is_ok());
    assert!(check_prompt(&caller(Role::Collaborator), Some(false)).is_ok());
    assert!(check_prompt(&caller(Role::Approver), Some(true)).is_ok());
}

#[test]
fn the_refusal_code_is_not_the_transports_connection_closed_code() {
    // The client transport reports a closed connection as -3.
    assert_ne!(FORBIDDEN_RPC_CODE, -3);
    assert!((-32099..=-32000).contains(&FORBIDDEN_RPC_CODE));
}

#[test]
fn terminal_output_reaches_operators_and_unlisted_events_only_owners() {
    let pty = json!({"event": "pty-output", "payload": {"pty_id": 1}});
    assert!(!events::may_receive(Role::Approver, &pty));
    assert!(events::may_receive(Role::Operator, &pty));
    let exit = json!({"event": "pty-exit", "payload": {"pty_id": 1}});
    assert!(!events::may_receive(Role::Approver, &exit));
    let chat = json!({"event": "agent-stream", "payload": {}});
    assert!(events::may_receive(Role::Viewer, &chat));
    let unknown = json!({"event": "something-new", "payload": {}});
    assert!(!events::may_receive(Role::Operator, &unknown));
    assert!(events::may_receive(Role::Owner, &unknown));
    assert!(!events::may_receive(
        Role::Operator,
        &json!({"payload": {}})
    ));
}

#[test]
fn moved_methods_sit_at_their_new_roles() {
    assert_eq!(
        methods::required_role("prepare_cross_harness_migration"),
        Some(Role::Approver)
    );
    assert_eq!(methods::required_role("read_plan_file"), Some(Role::Owner));
}

#[test]
fn role_management_is_never_remote_callable() {
    for method in methods::LOCAL_ONLY_METHODS {
        assert!(
            methods::required_role(method).is_none(),
            "{method} is local-only but sits in the remote table"
        );
        assert!(
            matches!(
                denied(
                    Role::Owner,
                    method,
                    json!({"id": "sess-2", "role": "owner"})
                ),
                AccessDenied::UnknownMethod { .. }
            ),
            "{method} reached an Owner"
        );
    }
}

#[test]
fn roles_parse_from_their_spelling_in_any_case() {
    for role in Role::ALL {
        assert_eq!(role.as_str().parse::<Role>().unwrap(), role);
        assert_eq!(role.to_string().parse::<Role>().unwrap(), role);
    }
    assert!("admin".parse::<Role>().is_err());
    assert!("".parse::<Role>().is_err());
}

mod confinement {
    use super::super::confine;
    use crate::db::Database;
    use crate::db::test_support::{make_repo, make_workspace};

    /// A DB with one workspace whose worktree is a real directory holding
    /// `src/main.rs`, plus a directory outside it holding `secret`.
    fn fixture() -> (
        Database,
        tempfile::TempDir,
        std::path::PathBuf,
        std::path::PathBuf,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let worktree = dir.path().join("worktree");
        let outside = dir.path().join("home");
        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(worktree.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(outside.join("secret"), "key").unwrap();
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        let mut ws = make_workspace("w1", "r1", "fix-bug");
        ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
        db.insert_workspace(&ws).unwrap();
        (db, dir, worktree, outside)
    }

    #[test]
    fn a_diff_must_name_a_shared_worktree() {
        let (db, _dir, worktree, outside) = fixture();
        let wt = worktree.to_string_lossy();
        assert!(confine::diff_request(&db, &wt, "src/main.rs", "abc123").is_ok());
        // Any other directory is refused, even with a harmless file path.
        let err =
            confine::diff_request(&db, &outside.to_string_lossy(), "secret", "abc123").unwrap_err();
        assert!(err.to_string().contains("not a workspace"), "{err}");
        assert!(confine::diff_request(&db, "/no/such/dir", "x", "abc123").is_err());
    }

    #[test]
    fn a_diff_file_must_stay_inside_the_worktree() {
        let (db, _dir, worktree, outside) = fixture();
        let wt = worktree.to_string_lossy();
        for path in ["../home/secret", "/etc/passwd", "src/../../home/secret", ""] {
            assert!(
                confine::diff_request(&db, &wt, path, "abc123").is_err(),
                "{path:?} was allowed"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret"), worktree.join("link")).unwrap();
            assert!(confine::diff_request(&db, &wt, "link", "abc123").is_err());
        }
    }

    #[test]
    fn a_diff_revision_cannot_be_a_git_option() {
        let (db, _dir, worktree, _outside) = fixture();
        let wt = worktree.to_string_lossy();
        for rev in ["--output=/tmp/x", "-p", "a\0b"] {
            assert!(
                confine::diff_request(&db, &wt, "src/main.rs", rev).is_err(),
                "{rev}"
            );
        }
        assert!(confine::diff_request(&db, &wt, "src/main.rs", "origin/main").is_ok());
    }
}
