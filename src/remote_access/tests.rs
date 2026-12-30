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
    for (method, _) in methods::all_remote_methods() {
        let call = authorize(&caller(Role::Owner), method, json!({"key": "theme"}))
            .unwrap_or_else(|e| panic!("owner refused {method}: {e}"));
        assert_eq!(call.method(), method);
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
    for (method, _) in methods::all_remote_methods() {
        assert!(seen.insert(method), "{method} is listed twice");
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

/// Factory reads are Viewer; every factory write, setup helper and
/// proposal action is Owner, since a factory runs agents at its own
/// permission level and a remote call acts as the owner (D34).
#[test]
fn factory_methods_sit_at_their_roles() {
    for method in [
        "factory_list",
        "factory_status",
        "factory_usage",
        "factory_portfolio",
    ] {
        assert_eq!(
            methods::required_role(method),
            Some(Role::Viewer),
            "{method}"
        );
        assert!(authorize(&caller(Role::Viewer), method, json!({})).is_ok());
    }
    for method in [
        "factory_create",
        "factory_resume",
        "factory_run_spawn",
        "factory_review_spawn",
        "factory_task_move",
        "factory_update_settings",
        "factory_owner_action_complete",
        "factory_run_stop",
        "factory_proposal_dismiss",
        "factory_validate_setup",
    ] {
        assert_eq!(
            methods::required_role(method),
            Some(Role::Owner),
            "{method}"
        );
        assert!(matches!(
            denied(Role::Operator, method, json!({})),
            AccessDenied::RoleTooLow { .. }
        ));
    }
    assert_eq!(events::required_role("factory-updated"), Role::Viewer);
}

/// The relay's path counters (#1130) are this machine's own: the CLI's
/// `relay.stats` and the panel's `relay_path_stats` reach no remote
/// caller, not even an Owner of the whole machine.
#[test]
fn relay_path_counters_are_never_remote_callable() {
    assert!(methods::LOCAL_CLI_ONLY_METHODS.contains(&"relay.stats"));
    assert!(methods::LOCAL_ONLY_METHODS.contains(&"relay_path_stats"));
    for method in ["relay.stats", "relay_path_stats"] {
        assert!(methods::required_role(method).is_none(), "{method}");
        assert!(
            matches!(
                denied(Role::Owner, method, json!({})),
                AccessDenied::UnknownMethod { .. }
            ),
            "{method} reached an Owner"
        );
    }
}

/// Documents are the local CLI's only (D14): no role reaches them over a
/// pairing or the relay, not even an Owner of the whole machine.
#[test]
fn document_methods_are_never_remote_callable() {
    for method in methods::LOCAL_CLI_ONLY_METHODS {
        assert!(methods::required_role(method).is_none(), "{method}");
        assert!(
            matches!(
                denied(Role::Owner, method, json!({"query": "x"})),
                AccessDenied::UnknownMethod { .. }
            ),
            "{method} reached an Owner"
        );
    }
}

/// Only a whole-machine Owner's own request acts as the factory owner
/// (D34): every lower role, a scoped caller and host cleanup do not.
#[test]
fn only_a_whole_machine_owner_acts_as_the_owner() {
    for role in Role::ALL {
        assert_eq!(
            caller(role).is_owner_acting(),
            role == Role::Owner,
            "{role:?}"
        );
    }
    let scoped = CallerContext::relay_session(
        "s",
        "Kim",
        Role::Owner,
        std::sync::Arc::new(scope::Scope::Nothing),
        "dev",
        "acct",
    );
    assert!(!scoped.is_owner_acting());
    let mut cleanup = caller(Role::Owner);
    cleanup.host_cleanup = true;
    assert!(!cleanup.is_owner_acting());
}

/// Allowing untrusted code runs a fork's scripts with no question at the
/// machine, and a review starts an agent with the caller's own prompt, past
/// the checks a chat's sends get (a factory's chats among them): only the
/// owner of the whole machine may, never a grant to some workspaces.
#[test]
fn reviews_and_untrusted_code_are_the_owners() {
    for method in [
        "allow_workspace_code",
        "workspace_code_head",
        "create_review_workspace",
    ] {
        assert_eq!(methods::required_role(method), Some(Role::Owner));
        assert_eq!(
            scope::method_scope(method),
            Some(scope::MethodScope::MachineOnly)
        );
        assert!(matches!(
            denied(Role::Operator, method, json!({"workspace_id": "w"})),
            AccessDenied::RoleTooLow { .. }
        ));
    }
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

mod scoping {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::super::methods::{LOCAL_ONLY_METHODS, REMOTE_METHODS, all_remote_methods};
    use super::super::scope::{self, MethodScope, Scope, ScopeEnv};
    use super::super::{AccessDenied, CallerContext, Role, authorize, authorize_scoped, events};
    use crate::db::Database;
    use crate::db::test_support::{make_repo, make_workspace};

    /// Workspace `wa` (repo `ra`) holds the guest's work; workspace `wb`
    /// (repo `rb`) is someone else's, its names carrying `SECRET-B`.
    struct Fixture {
        db: Database,
        _dir: tempfile::TempDir,
        wt_a: std::path::PathBuf,
        wt_b: std::path::PathBuf,
        chat_a: String,
        chat_b: String,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let wt_a = dir.path().join("a");
        let wt_b = dir.path().join("b");
        std::fs::create_dir_all(wt_a.join("src")).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("ra", "/tmp/ra", "repo-a"))
            .unwrap();
        db.insert_repository(&make_repo("rb", "/tmp/rb", "SECRET-B-repo"))
            .unwrap();
        let mut a = make_workspace("wa", "ra", "alpha");
        a.worktree_path = Some(wt_a.to_string_lossy().into_owned());
        db.insert_workspace(&a).unwrap();
        let mut b = make_workspace("wb", "rb", "SECRET-B");
        b.worktree_path = Some(wt_b.to_string_lossy().into_owned());
        db.insert_workspace(&b).unwrap();
        let chat_a = db.default_session_id_for_workspace("wa").unwrap().unwrap();
        let chat_b = db.default_session_id_for_workspace("wb").unwrap().unwrap();
        Fixture {
            db,
            _dir: dir,
            wt_a,
            wt_b,
            chat_a,
            chat_b,
        }
    }

    fn workspace_a() -> Scope {
        Scope::Granted {
            workspaces: BTreeSet::from(["wa".to_string()]),
            repositories: BTreeSet::new(),
        }
    }

    fn guest(role: Role, scope: Scope) -> CallerContext {
        CallerContext::relay_session("s1", "Kim's laptop", role, Arc::new(scope), "dev", "acct")
    }

    fn owns_7(id: u64) -> bool {
        id == 7
    }

    fn check(f: &Fixture, scope: Scope, method: &str, params: Value) -> Result<(), AccessDenied> {
        let env = ScopeEnv {
            db: &f.db,
            owns_pty: &owns_7,
        };
        authorize_scoped(&guest(Role::Owner, scope), method, params, &env).map(|_| ())
    }

    /// Params naming B under every spelling any host reads.
    fn b_params(f: &Fixture) -> Value {
        json!({
            "workspace_id": "wb",
            "workspaceId": "wb",
            "chat_session_id": f.chat_b,
            "session_id": f.chat_b,
            "repository_id": "rb",
            "repo_id": "rb",
            "worktree_path": f.wt_b.to_string_lossy(),
            "file_path": "x",
            "merge_base": "main",
            "commit_hash": "abc",
            "attachment_id": "att-b",
            "pty_id": 99,
            "key": "theme",
            "path": "/etc",
            "id": "x",
        })
    }

    /// No factory method or event reaches a scoped guest, whatever its
    /// role: a factory spans workspaces and chats no grant names (D65).
    #[test]
    fn factories_are_whole_machine_only() {
        let f = fixture();
        for (method, _) in REMOTE_METHODS
            .iter()
            .filter(|(m, _)| m.starts_with("factory_"))
        {
            assert_eq!(
                scope::method_scope(method),
                Some(MethodScope::MachineOnly),
                "{method}"
            );
            assert!(
                check(&f, workspace_a(), method, json!({"workspace_id": "wa"})).is_err(),
                "{method} reached a scoped guest"
            );
        }
        let ev = json!({"event": "factory-updated", "payload": {"factory_id": "f1"}});
        let mut lookup = &f.db;
        assert!(!scope::event_in_scope(
            &workspace_a(),
            &mut lookup,
            &owns_7,
            &ev
        ));
    }

    #[test]
    fn every_remote_method_has_a_scope_rule() {
        let missing: Vec<&str> = all_remote_methods()
            .into_iter()
            .map(|(m, _)| m)
            .filter(|m| scope::method_scope(m).is_none())
            .collect();
        assert!(missing.is_empty(), "no scope rule for {missing:?}");
        for (m, _) in scope::METHOD_SCOPES {
            assert!(
                REMOTE_METHODS.iter().any(|(r, _)| r == m),
                "{m} has a scope rule but is not remote-callable"
            );
        }
    }

    #[test]
    fn every_forwarded_event_has_a_scope_rule() {
        let missing: Vec<&str> = events::REMOTE_EVENTS
            .iter()
            .map(|(e, _)| *e)
            .filter(|e| scope::event_scope(e).is_none())
            .collect();
        assert!(missing.is_empty(), "no scope rule for events {missing:?}");
    }

    #[test]
    fn a_method_without_a_scope_rule_is_refused_to_a_scoped_caller() {
        let f = fixture();
        // A method a future row adds to the role table but not the scope
        // table: refused even though the role check passes.
        let env = ScopeEnv {
            db: &f.db,
            owns_pty: &owns_7,
        };
        assert!(matches!(
            scope::check_call(&workspace_a(), &env, "brand_new_method", &mut json!({})),
            Err(AccessDenied::NotGranted { .. })
        ));
        assert!(
            scope::check_call(&Scope::Machine, &env, "brand_new_method", &mut json!({})).is_ok()
        );
    }

    #[test]
    fn plain_authorize_fails_closed_for_a_scoped_caller() {
        let err = authorize(&guest(Role::Owner, workspace_a()), "version", json!({})).unwrap_err();
        assert!(matches!(err, AccessDenied::NotGranted { .. }));
        assert_eq!(err.rpc_error()["data"]["reason"], "not_granted");
        // Paired and own devices see the whole machine.
        assert!(
            authorize(
                &CallerContext::paired_session("p", "phone", Role::Viewer),
                "version",
                json!({})
            )
            .is_ok()
        );
    }

    /// Every remote method, called with B's ids, is refused to a guest
    /// granted only A, except those that name nothing (their results are
    /// filtered instead).
    #[test]
    fn a_guest_granted_one_workspace_cannot_call_anything_in_another() {
        let f = fixture();
        for (method, _) in all_remote_methods() {
            let rule = scope::method_scope(method).unwrap();
            let result = check(&f, workspace_a(), method, b_params(&f));
            match rule {
                MethodScope::NoHostData | MethodScope::Listing => {
                    assert!(result.is_ok(), "{method}: {result:?}")
                }
                _ => assert!(
                    matches!(result, Err(AccessDenied::NotGranted { .. })),
                    "{method} reached workspace B: {result:?}"
                ),
            }
        }
    }

    #[test]
    fn a_guest_with_no_grant_can_call_nothing_that_names_anything() {
        let f = fixture();
        let a = json!({"workspace_id": "wa", "chat_session_id": f.chat_a});
        for (method, _) in all_remote_methods() {
            if !matches!(
                scope::method_scope(method),
                Some(MethodScope::NoHostData | MethodScope::Listing)
            ) {
                assert!(
                    check(&f, Scope::Nothing, method, a.clone()).is_err(),
                    "{method}"
                );
            }
        }
    }

    #[test]
    fn a_granted_workspace_is_reachable_under_its_rules() {
        let f = fixture();
        let s = workspace_a;
        assert!(
            check(
                &f,
                s(),
                "get_chat_snapshot",
                json!({"chat_session_id": f.chat_a})
            )
            .is_ok()
        );
        assert!(check(&f, s(), "list_chat_sessions", json!({"workspace_id": "wa"})).is_ok());
        let wt = f.wt_a.to_string_lossy();
        assert!(
            check(
                &f,
                s(),
                "load_file_diff",
                json!({"worktree_path": wt, "file_path": "src", "merge_base": "main"})
            )
            .is_ok()
        );
        assert!(
            check(
                &f,
                s(),
                "spawn_pty",
                json!({"workspace_id": "wa", "cwd": f.wt_a.join("src")})
            )
            .is_ok()
        );
        assert!(check(&f, s(), "write_pty", json!({"pty_id": 7})).is_ok());
        // A workspace grant does not cover creating workspaces in its repo.
        assert!(check(&f, s(), "create_workspace", json!({"repository_id": "ra"})).is_err());
        // A repository grant covers its workspaces and creating new ones.
        let repo = Scope::Granted {
            workspaces: BTreeSet::new(),
            repositories: BTreeSet::from(["ra".to_string()]),
        };
        assert!(
            check(
                &f,
                repo.clone(),
                "create_workspace",
                json!({"repository_id": "ra"})
            )
            .is_ok()
        );
        assert!(
            check(
                &f,
                repo,
                "get_chat_session",
                json!({"chat_session_id": f.chat_a})
            )
            .is_ok()
        );
        // Machine-wide methods stay refused even inside the scope.
        assert!(check(&f, s(), "read_plan_file", json!({"path": "/x"})).is_err());
        assert!(
            check(
                &f,
                s(),
                "add_session_additional_dir",
                json!({"chat_session_id": f.chat_a, "path": "/"})
            )
            .is_err()
        );
    }

    #[test]
    fn every_spelling_of_an_id_must_be_in_scope() {
        let f = fixture();
        for params in [
            json!({"chat_session_id": f.chat_a, "session_id": f.chat_b}),
            json!({"chat_session_id": f.chat_b, "session_id": f.chat_a}),
            json!({"chat_session_id": f.chat_a, "chatSessionId": f.chat_b}),
            json!({"chat_session_id": f.chat_a, "session_id": 5}),
            json!({}),
        ] {
            assert!(
                check(&f, workspace_a(), "send_chat_message", params.clone()).is_err(),
                "{params}"
            );
        }
        assert!(
            check(
                &f,
                workspace_a(),
                "create_chat_session",
                json!({"workspace_id": "wa", "workspaceId": "wb"})
            )
            .is_err()
        );
    }

    #[test]
    fn a_terminal_cannot_start_outside_its_workspace() {
        let f = fixture();
        for cwd in [f.wt_b.clone(), f.wt_a.join(".."), "/".into()] {
            assert!(
                check(
                    &f,
                    workspace_a(),
                    "spawn_pty",
                    json!({"workspace_id": "wa", "cwd": cwd})
                )
                .is_err(),
                "{cwd:?}"
            );
        }
        // Someone else's terminal, by id.
        for m in ["write_pty", "resize_pty", "close_pty"] {
            assert!(
                check(&f, workspace_a(), m, json!({"pty_id": 8})).is_err(),
                "{m}"
            );
        }
    }

    fn desktop_initial_data(f: &Fixture) -> Value {
        json!({
            "repositories": [{"id": "ra", "name": "repo-a"}, {"id": "rb", "name": "SECRET-B-repo"}],
            "workspaces": [
                {"id": "wa", "repository_id": "ra", "name": "alpha"},
                {"id": "wb", "repository_id": "rb", "name": "SECRET-B"}
            ],
            "worktree_base_dir": "/Users/host/SECRET-B-base",
            "default_branches": {"ra": "main", "rb": "SECRET-B-main"},
            "last_messages": [
                {"workspace_id": "wa", "content": "hi"},
                {"workspace_id": "wb", "chat_session_id": f.chat_b, "content": "SECRET-B"}
            ],
            "scm_cache": [{"workspace_id": "wb", "repo_id": "rb", "pr_json": "SECRET-B"}],
            "workspace_scm_links": [{"workspace_id": "wb", "title": "SECRET-B"}],
            "manual_workspace_order_repo_ids": ["ra", "rb"],
            "some_future_field": "SECRET-B"
        })
    }

    #[test]
    fn listings_show_only_the_granted_workspace() {
        let f = fixture();
        let out = scope::filter_result(
            &workspace_a(),
            &f.db,
            "load_initial_data",
            desktop_initial_data(&f),
        );
        assert!(!out.to_string().contains("SECRET-B"), "{out}");
        assert_eq!(
            out["workspaces"],
            json!([{"id": "wa", "repository_id": "ra", "name": "alpha"}])
        );
        assert_eq!(out["repositories"][0]["id"], "ra");
        assert_eq!(out["default_branches"], json!({"ra": "main"}));
        assert_eq!(out["manual_workspace_order_repo_ids"], json!(["ra"]));
        assert_eq!(out["worktree_base_dir"], "");
        let ws = scope::filter_result(
            &workspace_a(),
            &f.db,
            "list_workspaces",
            json!([{"id": "wa"}, {"id": "wb", "name": "SECRET-B"}]),
        );
        assert_eq!(ws, json!([{"id": "wa"}]));
        // Nothing granted: empty listings.
        let none = scope::filter_result(
            &Scope::Nothing,
            &f.db,
            "load_initial_data",
            desktop_initial_data(&f),
        );
        assert_eq!(none["workspaces"], json!([]));
        assert_eq!(none["repositories"], json!([]));
        assert!(!none.to_string().contains("SECRET-B"));
        // The whole machine sees everything as sent.
        let all = scope::filter_result(
            &Scope::Machine,
            &f.db,
            "load_initial_data",
            desktop_initial_data(&f),
        );
        assert_eq!(all, desktop_initial_data(&f));
    }

    /// The event carries the whole row, and the listing leaves fields out.
    #[test]
    fn a_workspace_in_an_event_has_the_fields_of_the_listing() {
        let row = json!({"id": "wa", "name": "alpha", "input_values": {"TOKEN": "SECRET"}});
        let event = json!({"event": "workspaces-changed", "payload":
            {"kind": "created", "workspace_id": "wa", "workspace": row}});
        let guest = scope::project_event(&workspace_a(), &event);
        let expected = json!({"event": "workspaces-changed", "payload": {"kind": "created",
            "workspace_id": "wa", "workspace": {"id": "wa", "name": "alpha"}}});
        assert_eq!(*guest, expected);
        assert_eq!(*scope::project_event(&Scope::Machine, &event), event);
        // A deleted workspace has no row, and other events none at all.
        for event in [
            json!({"event": "workspaces-changed", "payload": {"workspace_id": "wa", "workspace": null}}),
            json!({"event": "agent-stream", "payload": {"workspace_id": "wa"}}),
        ] {
            assert_eq!(*scope::project_event(&workspace_a(), &event), event);
        }
    }

    #[test]
    fn a_workspace_a_call_answers_with_has_the_fields_of_the_listing() {
        let f = fixture();
        let row = json!({"id": "wa", "name": "alpha", "input_values": {"TOKEN": "SECRET"}});
        let answer = json!({"workspace": row, "worktree_path": "/w/alpha"});
        for method in ["restore_workspace", "create_workspace"] {
            let seen = |scope: &Scope| scope::filter_result(scope, &f.db, method, answer.clone());
            assert_eq!(
                seen(&workspace_a()),
                json!({"workspace": {"id": "wa", "name": "alpha"}, "worktree_path": "/w/alpha"})
            );
            assert_eq!(seen(&Scope::Machine), answer);
        }
    }

    #[test]
    fn events_reach_a_guest_only_from_its_workspace() {
        let f = fixture();
        let mut lookup = &f.db;
        let mut sees = |e: Value| scope::event_in_scope(&workspace_a(), &mut lookup, &owns_7, &e);
        assert!(sees(
            json!({"event": "agent-stream", "payload": {"workspace_id": "wa", "chat_session_id": f.chat_a, "session_id": f.chat_a}})
        ));
        assert!(!sees(
            json!({"event": "agent-stream", "payload": {"workspace_id": "wb", "chat_session_id": f.chat_b}})
        ));
        // A mismatched pair is refused.
        assert!(!sees(
            json!({"event": "agent-stream", "payload": {"workspace_id": "wa", "chat_session_id": f.chat_b}})
        ));
        assert!(!sees(
            json!({"event": "subagent-run-updated", "payload": {"session_id": f.chat_b}})
        ));
        assert!(sees(
            json!({"event": "subagent-run-updated", "payload": {"session_id": f.chat_a}})
        ));
        assert!(!sees(
            json!({"event": "chat-turn-started", "payload": {"workspaceId": "wb", "chatSessionId": f.chat_b}})
        ));
        assert!(sees(
            json!({"event": "chat-session-created", "payload": {"id": f.chat_a, "workspace_id": "wa", "session_id": "cli-uuid"}})
        ));
        assert!(!sees(
            json!({"event": "workspaces-changed", "payload": {"workspace_id": "wb"}})
        ));
        assert!(sees(
            json!({"event": "pty-output", "payload": {"pty_id": 7}})
        ));
        assert!(!sees(
            json!({"event": "pty-output", "payload": {"pty_id": 8}})
        ));
        // No id, an unknown event, a machine-only one: dropped.
        assert!(!sees(json!({"event": "agent-stream", "payload": {}})));
        assert!(!sees(
            json!({"event": "something-new", "payload": {"workspace_id": "wa"}})
        ));
        assert!(!sees(
            json!({"event": "agent-task-output", "payload": {"tab_id": 1}})
        ));
    }

    /// A chat's plan mode and model (`chat-turn-settings`, and
    /// `turn_settings` in `get_chat_snapshot`) reach only a caller who can
    /// read that chat: its workspace's guest, not another's, not one with
    /// no grant.
    #[test]
    fn a_chats_turn_settings_reach_only_who_can_read_the_chat() {
        let f = fixture();
        let event = |ws: &str, chat: &str| {
            json!({"event": "chat-turn-settings", "payload": {
                "workspaceId": ws, "chatSessionId": chat,
                "model": "haiku", "backendId": "anthropic", "planMode": true,
            }})
        };
        let mut lookup = &f.db;
        let a = event("wa", &f.chat_a);
        let b = event("wb", &f.chat_b);
        assert!(events::may_receive(Role::Viewer, &a));
        assert!(scope::event_in_scope(
            &workspace_a(),
            &mut lookup,
            &owns_7,
            &a
        ));
        assert!(!scope::event_in_scope(
            &workspace_a(),
            &mut lookup,
            &owns_7,
            &b
        ));
        assert!(!scope::event_in_scope(
            &Scope::Nothing,
            &mut lookup,
            &owns_7,
            &a
        ));

        let snap = |chat: &str| json!({"chat_session_id": chat});
        assert!(check(&f, workspace_a(), "get_chat_snapshot", snap(&f.chat_a)).is_ok());
        assert!(check(&f, workspace_a(), "get_chat_snapshot", snap(&f.chat_b)).is_err());
        assert!(check(&f, Scope::Nothing, "get_chat_snapshot", snap(&f.chat_a)).is_err());
    }

    #[test]
    fn grant_and_ask_settings_are_not_remotely_writable() {
        use super::super::check_remote_setting_write;
        assert!(check_remote_setting_write(crate::relay::grants::SETTING_ASK_BEFORE_JOIN).is_err());
        for m in [
            "relay_grant_person",
            "relay_set_person_role",
            "relay_remove_person",
            "relay_set_ask_before_join",
            "relay_answer_join_request",
            "relay_confirm_invite_grant",
            "relay_dismiss_invite_proposal",
            "relay_propose_invite_grant",
        ] {
            assert!(LOCAL_ONLY_METHODS.contains(&m), "{m}");
            assert!(
                authorize(
                    &CallerContext::paired_session("p", "x", Role::Owner),
                    m,
                    json!({})
                )
                .is_err()
            );
        }
    }

    fn authorized(
        f: &Fixture,
        role: Role,
        scope: Scope,
        method: &str,
        params: Value,
    ) -> Result<Value, AccessDenied> {
        let env = ScopeEnv {
            db: &f.db,
            owns_pty: &owns_7,
        };
        authorize_scoped(&guest(role, scope), method, params, &env).map(|c| c.params().clone())
    }

    /// C2: a terminal with no cwd starts in the worktree on every host
    /// (one host uses its own directory for an empty cwd), and a cwd must
    /// be a directory.
    #[test]
    fn a_terminal_with_no_cwd_starts_in_the_worktree() {
        let f = fixture();
        let wt = std::fs::canonicalize(&f.wt_a).unwrap();
        for params in [
            json!({"workspace_id": "wa"}),
            json!({"workspace_id": "wa", "cwd": null}),
            json!({"workspace_id": "wa", "cwd": ""}),
        ] {
            let out = authorized(
                &f,
                Role::Operator,
                workspace_a(),
                "spawn_pty",
                params.clone(),
            )
            .unwrap();
            assert_eq!(out["cwd"], wt.to_string_lossy().as_ref(), "{params}");
        }
        // A cwd that is a file inside the worktree is not a directory.
        std::fs::write(f.wt_a.join("notes.txt"), "x").unwrap();
        assert!(
            authorized(
                &f,
                Role::Operator,
                workspace_a(),
                "spawn_pty",
                json!({"workspace_id": "wa", "cwd": f.wt_a.join("notes.txt")})
            )
            .is_err()
        );
        // The whole machine is left as sent.
        let out = authorized(
            &f,
            Role::Operator,
            Scope::Machine,
            "spawn_pty",
            json!({"workspace_id": "wa"}),
        )
        .unwrap();
        assert!(out.get("cwd").is_none());
    }

    /// Finding 1: git pathspec magic and globs match files nobody named.
    #[test]
    fn a_diff_file_path_with_pathspec_magic_or_globs_is_refused() {
        let f = fixture();
        let wt = f.wt_a.to_string_lossy();
        for file in ["*", "src/*.rs", ":(top)x", ":!x", "a?b", "[ab]", "x:y"] {
            for method in ["load_file_diff", "load_commit_file_diff"] {
                assert!(
                    authorized(
                        &f,
                        Role::Viewer,
                        workspace_a(),
                        method,
                        json!({"worktree_path": wt, "file_path": file, "merge_base": "main", "commit_hash": "a"})
                    )
                    .is_err(),
                    "{method} {file}"
                );
            }
        }
    }

    /// Finding 5: a scoped caller sees repository and workspace rows
    /// through an allow-list: no host path, scripts, instructions or
    /// declared inputs.
    #[test]
    fn listed_rows_carry_only_allowed_fields() {
        let f = fixture();
        let repos = json!([{
            "id": "ra", "name": "repo-a", "path": "/Users/host/SECRET-path",
            "setup_script": "SECRET-setup", "archive_script": "SECRET-archive",
            "custom_instructions": "SECRET-instructions", "required_inputs": [{"key": "SECRET"}],
            "branch_rename_preferences": "SECRET-pref", "future_field": "SECRET-future",
            "base_branch": "main", "path_valid": true
        }]);
        let out = scope::filter_result(&workspace_a(), &f.db, "list_repositories", repos.clone());
        assert!(!out.to_string().contains("SECRET"), "{out}");
        assert_eq!(out[0]["path"], "");
        assert_eq!(out[0]["base_branch"], "main");
        let init = scope::filter_result(
            &workspace_a(),
            &f.db,
            "load_initial_data",
            json!({
                "repositories": repos,
                "workspaces": [{"id": "wa", "repository_id": "ra", "name": "alpha",
                    "worktree_path": "/wt/a", "input_values": {"TOKEN": "SECRET-input"}}],
            }),
        );
        assert!(!init.to_string().contains("SECRET"), "{init}");
        assert_eq!(init["workspaces"][0]["worktree_path"], "/wt/a");
        let ws = scope::filter_result(
            &workspace_a(),
            &f.db,
            "list_workspaces",
            json!([{"id": "wa", "input_values": {"TOKEN": "SECRET-input"}}]),
        );
        assert_eq!(ws, json!([{"id": "wa"}]));
    }

    /// Finding 3: a scoped caller's prompt never bypasses approval,
    /// whatever its role, and it may not prompt or steer an agent that
    /// runs without approval.
    #[test]
    fn a_scoped_caller_is_clamped_whatever_its_role() {
        let f = fixture();
        for role in [Role::Approver, Role::Operator, Role::Owner] {
            let out = authorized(
                &f,
                role,
                workspace_a(),
                "send_chat_message",
                json!({"chat_session_id": f.chat_a, "permission_level": "full"}),
            )
            .unwrap();
            assert_eq!(out["permission_level"], "standard", "{role}");
            let scoped = guest(role, workspace_a());
            assert!(
                super::super::check_prompt(&scoped, Some(true)).is_err(),
                "{role}"
            );
            assert!(super::super::check_steer(&scoped, None).is_err(), "{role}");
        }
        // The whole machine keeps what an Approver may do.
        let machine = guest(Role::Approver, Scope::Machine);
        assert!(super::super::check_prompt(&machine, Some(true)).is_ok());
        let out = authorized(
            &f,
            Role::Approver,
            Scope::Machine,
            "send_chat_message",
            json!({"chat_session_id": f.chat_a, "permission_level": "full"}),
        )
        .unwrap();
        assert_eq!(out["permission_level"], "full");
    }

    /// P3: unknown ids are remembered for a moment, then looked up again;
    /// an event about a workspace granted by id still arrives once its row
    /// is gone.
    #[test]
    fn the_event_lookup_remembers_misses_briefly_and_keeps_deleted_grants() {
        use super::super::scope::{CachedLookup, ScopeLookup};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.db");
        let db = Database::open(&path).unwrap();
        db.insert_repository(&make_repo("ra", "/tmp/ra", "repo-a"))
            .unwrap();

        let mut cached = CachedLookup::new(Some(path.clone()));
        assert_eq!(cached.workspace_repository("wa"), None);
        db.insert_workspace(&make_workspace("wa", "ra", "alpha"))
            .unwrap();
        // Remembered as missing.
        assert_eq!(cached.workspace_repository("wa"), None);
        // Without the memory, found at once.
        let mut fresh =
            CachedLookup::new(Some(path.clone())).with_miss_ttl(std::time::Duration::ZERO);
        assert_eq!(fresh.workspace_repository("zz"), None);
        db.insert_workspace(&make_workspace("zz", "ra", "zed"))
            .unwrap();
        assert_eq!(fresh.workspace_repository("zz").as_deref(), Some("ra"));

        // Deleted, but granted by id: its events still arrive.
        let mut empty = CachedLookup::new(None);
        let deleted = json!({"event": "workspaces-changed", "payload": {"workspace_id": "gone"}});
        let granted_gone = Scope::Granted {
            workspaces: BTreeSet::from(["gone".to_string()]),
            repositories: BTreeSet::new(),
        };
        assert!(scope::event_in_scope(
            &granted_gone,
            &mut empty,
            &owns_7,
            &deleted
        ));
        assert!(!scope::event_in_scope(
            &workspace_a(),
            &mut empty,
            &owns_7,
            &deleted
        ));
    }
}

/// D104: every remote method whose handler reads `attachments` has them
/// checked first. Found in the handlers' text: the functions that name the
/// key, those that call them, and the methods whose match arm calls one.
#[test]
fn every_method_that_reads_attachments_is_checked() {
    use super::ATTACHMENT_METHODS;
    use std::collections::BTreeSet;

    let mut functions: Vec<(String, String)> = Vec::new();
    let mut structs: BTreeSet<String> = BTreeSet::new();
    let mut hosts = String::new();
    for dir in ["src-tauri/src", "src-server/src"] {
        for (_, text) in crate::attribution::tests::sources(dir) {
            let text = text.split("mod tests {").next().unwrap();
            for part in text.split("struct ").skip(1) {
                if part.split("\n}").next().unwrap().contains(" attachments:") {
                    structs.insert(word(part).to_string());
                }
            }
            for part in text.split("fn ").skip(1) {
                functions.push((word(part).to_string(), part.to_string()));
            }
            hosts.push_str(text);
        }
    }
    fn word(text: &str) -> &str {
        let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
        &text[..end.unwrap_or(text.len())]
    }
    let calls = |body: &str, names: &BTreeSet<String>| {
        names.iter().any(|name| {
            body.match_indices(&format!("{name}("))
                .any(|(at, _)| !body[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
    };
    let methods = super::methods::all_remote_methods();
    let routes = |body: &str| {
        let arm = |method: &str| body.contains(&format!("\"{method}\" =>"));
        methods.iter().any(|(method, _)| arm(method))
    };
    let mut readers: BTreeSet<String> = functions
        .iter()
        .filter(|(_, body)| body.contains("\"attachments\""))
        .map(|(name, _)| name.clone())
        .collect();
    // A new one is found here whatever it is called from: say below which
    // methods it serves, and check those.
    let direct: Vec<&str> = readers.iter().map(String::as_str).collect();
    let known = [
        "handle_steer_queued_chat_message",
        "parse_photo_send",
        "parse_send_chat_params",
    ];
    assert_eq!(direct, known);
    // Nor may a method's parameters be read as a whole with the files among
    // them. These are one parser's result and the replies.
    let structs: Vec<&str> = structs.iter().map(String::as_str).collect();
    assert_eq!(
        structs,
        ["ChatHistoryPage", "ChatSnapshot", "SendChatParams"]
    );
    // Their callers, and those of these: enough for every method there is.
    for _ in 0..2 {
        let more: Vec<_> = functions
            .iter()
            .filter(|(_, body)| !routes(body) && calls(body, &readers))
            .map(|(name, _)| name.clone())
            .collect();
        readers.extend(more);
    }
    let found: BTreeSet<&str> = methods
        .iter()
        .map(|(method, _)| *method)
        .filter(|method| {
            hosts.split(&format!("\"{method}\" =>")).skip(1).any(|arm| {
                let arm = arm.split("\" =>").next().unwrap();
                calls(arm.split("fn ").next().unwrap(), &readers)
            })
        })
        .collect();
    let mut checked: BTreeSet<&str> = ATTACHMENT_METHODS.iter().copied().collect();
    checked.insert("send_chat_photos");
    assert_eq!(found, checked, "{readers:?}");
}

/// A role that may not prompt is refused before its files are looked at, and
/// files on any other method are not looked at.
#[test]
fn only_methods_that_take_files_have_them_checked() {
    let bad = json!({ "chat_session_id": "c", "attachments": ["not a file"] });
    let viewer = caller(Role::Viewer);
    for method in super::ATTACHMENT_METHODS {
        assert!(authorize(&viewer, method, bad.clone()).is_err(), "{method}");
        let owner = caller(Role::Owner);
        let call = authorize(&owner, method, bad.clone()).unwrap();
        assert!(super::check_attachments(call).is_err(), "{method}");
    }
    let call = authorize(&viewer, "load_chat_history", bad.clone()).unwrap();
    let call = super::check_attachments(call).unwrap();
    assert_eq!(call.params(), &bad);
}

/// An answer that may cover later requests is an approval: below Approver it
/// is refused, chosen by id or by name. Any other answer stays open to a
/// Collaborator, and this machine's own user may give every one.
#[test]
fn only_an_approver_answers_with_an_option_that_may_last() {
    let input = json!({
        "acpMethod": "session/request_permission",
        "acpOptions": [
            { "optionId": "once", "name": "Allow", "kind": "allow_once" },
            { "optionId": "always", "name": "Always", "kind": "allow_always" },
            { "optionId": "odd", "name": "Go on", "kind": "something_new" },
            { "optionId": "no", "name": "Deny", "kind": "reject_always" },
        ],
    });
    let answers = |a: &str| std::collections::HashMap::from([("q".to_string(), a.to_string())]);
    let ok = |role, name: &str, id| check_answer(role, &input, &answers(name), id).is_ok();
    for (name, lasts) in [
        ("Allow", false),
        ("Deny", false),
        ("something else", false),
        ("Always", true),
        ("odd", true),
    ] {
        assert_eq!(ok(Some(Role::Collaborator), name, None), !lasts, "{name}");
        assert!(ok(Some(Role::Approver), name, None), "{name}");
        assert!(ok(None, name, None), "{name}");
    }
    // The id decides, not the name sent beside it.
    assert!(!ok(Some(Role::Collaborator), "Allow", Some("always")));
    let refused = check_answer(Some(Role::Collaborator), &input, &answers("Always"), None);
    let refused = refused.unwrap_err();
    assert!(refused.starts_with("Forbidden: ") && refused.contains("Approver role"));
    assert!(
        refused.ends_with("this device is a Collaborator"),
        "{refused}"
    );
    // A question without permission options is anyone's to answer.
    let plain = json!({ "questions": [{ "question": "q" }] });
    assert!(check_answer(Some(Role::Collaborator), &plain, &answers("Always"), None).is_ok());
}
