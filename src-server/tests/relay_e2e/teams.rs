//! Relay phase 2 end to end (#1125, #1126, #1129): teams, invites with a
//! role, person grants and what they let another account do on a host.

use super::*;

/// Two workspaces on the host: `alpha` in the seeded repository, and one
/// named `SECRET-B` in another. Returns their ids and alpha's chat.
fn seed_two_workspaces(account: &Account) -> (String, String, String) {
    let db = Database::open(&account.host_device.db_path()).unwrap();
    let repo_a = db
        .list_repositories()
        .unwrap()
        .into_iter()
        .find(|r| r.name == account.repo_name)
        .unwrap();
    let mut repo_b = repo_a.clone();
    repo_b.id = Uuid::new_v4().to_string();
    repo_b.name = "SECRET-B-repo".into();
    repo_b.path_slug = "SECRET-B-repo".into();
    repo_b.path = account
        .host_device
        .dir
        .path()
        .join("SECRET-B-repo")
        .to_string_lossy()
        .into();
    db.insert_repository(&repo_b).unwrap();
    let ws = |id: &str, repo: &str, name: &str| claudette::model::Workspace {
        id: id.into(),
        repository_id: repo.into(),
        name: name.into(),
        branch_name: format!("{name}-branch"),
        worktree_path: Some(
            account
                .host_device
                .dir
                .path()
                .join(name)
                .to_string_lossy()
                .into_owned(),
        ),
        status: claudette::model::WorkspaceStatus::Active,
        agent_status: claudette::model::AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
    };
    let (wa, wb) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    db.insert_workspace(&ws(&wa, &repo_a.id, "alpha")).unwrap();
    db.insert_workspace(&ws(&wb, &repo_b.id, "SECRET-B"))
        .unwrap();
    let chat_a = db.default_session_id_for_workspace(&wa).unwrap().unwrap();
    (wa, wb, chat_a)
}

/// Phase 2 over the real relay: Kim (another account) joins Sean's team
/// through a link invite, Sean's headless host shares itself with the
/// team and pins Kim through it, Sean grants Kim one workspace, and Kim
/// connects to the host as a contact. Kim is a Viewer of that workspace
/// and sees nothing of the other one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_teammate_connects_to_a_scoped_grant() {
    use claudette::relay::grants::{GrantScope, GrantTarget};
    use claudette::relay::session::{ConnectOptions, connect_to_contact};
    use claudette::relay::teams::InviteLink;
    use claudette::remote_access::FORBIDDEN_RPC_CODE;

    let env = env();
    let account = Account::new(&env, "E2E Sean").await;
    let sean = account.desktop.own_account().unwrap();
    let (wa, wb, chat_a) = seed_two_workspaces(&account);
    let kim_device = Device::new("kim", &env.origin);
    let kim = sign_in_root(&env, &kim_device, "E2E Kim").await;
    let kim_account = kim.own_account().unwrap();
    let host = account.relay_host.client();

    // Sean's team; the host shares itself; Kim redeems Sean's link.
    // `RELAY_FEATURE_TEAMS=false make relay-e2e` runs against a relay
    // without teams: there is nothing to test here then.
    let team = match account.desktop.create_team("E2E Platform").await {
        Ok(team) => team,
        Err(claudette::relay::RelayError::FeatureDisabled(_)) => {
            eprintln!("teams are off at this relay: skipped");
            return;
        }
        Err(e) => panic!("create_team: {e}"),
    };
    host.share_device_with_team(team, true).await.unwrap();
    let invite = account
        .desktop
        .create_link_invite(team, Some(Role::Viewer))
        .await
        .unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = kim.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified, "the link's fingerprint matched");
    assert!(kim.pin(sean).unwrap().is_some());

    // The host pins Kim through the team (trust on first use, §6.7).
    let deadline = Instant::now() + WAIT;
    while host.pin(kim_account).unwrap().is_none() {
        assert!(Instant::now() < deadline, "the host never pinned Kim");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let kim_fp = kim.own_pin().unwrap().unwrap().log().account_fingerprint();

    // Before any grant: no access.
    let options = ConnectOptions { direct_wss: false };
    let err = connect_to_contact(
        &kim,
        sean,
        account.host_id(),
        None,
        "kim",
        APP_VERSION,
        timings(),
        options,
    )
    .await
    .expect_err("no grant yet");
    assert!(matches!(err, SessionError::Denied(_)), "{err:?}");

    account
        .relay_host
        .grants()
        .grant(
            kim_account,
            &kim_fp,
            Role::Viewer,
            GrantScope::Targets {
                targets: vec![GrantTarget::Workspace(wa.clone())],
            },
            Some("Kim".into()),
            None,
        )
        .unwrap();
    let t = connect_to_contact(
        &kim,
        sean,
        account.host_id(),
        None,
        "kim",
        APP_VERSION,
        timings(),
        options,
    )
    .await
    .expect("Kim connects to the granted host");
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));
    let listed = account.relay_host.sessions().list();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].own_account);

    let init = rpc(&t, "load_initial_data", json!({})).await;
    assert!(!init.to_string().contains("SECRET-B"), "{init}");
    let workspaces = init["result"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1, "{init}");
    assert_eq!(workspaces[0]["id"], json!(wa));
    // The other workspace is refused before it reaches the host, and a
    // Viewer cannot write to the granted one.
    let v = rpc(&t, "list_chat_sessions", json!({"workspace_id": wb})).await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    let v = rpc(
        &t,
        "send_chat_message",
        json!({"chat_session_id": chat_a, "content": "hi"}),
    )
    .await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    let calls = account.host.calls();
    assert!(
        calls.iter().all(|(m, role)| *role == Role::Viewer
            && m != "send_chat_message"
            && m != "list_chat_sessions"),
        "{calls:?}"
    );

    let _ = t.close().await;
    kim.shutdown().await;
    account.stop().await;
}
