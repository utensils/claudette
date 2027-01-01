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
        code_trust: claudette::model::CodeTrust::Trusted,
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
    confirm_team(host, team).await;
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

// ---- Phase 2 scenarios (#1129) ----

use claudette::relay::grants::{GrantError, GrantScope, GrantTarget};
use claudette::relay::pins::PinStore;
use claudette::relay::session::{ConnectOptions, connect_to_contact, end_reason};
use claudette::relay::teams::InviteLink;
use claudette::remote_access::FORBIDDEN_RPC_CODE;
use claudette::transport::ServerEvent;

/// Confirm `team`, created on another device of the account, once the relay
/// lists it to `client` (D105). Before that, `client` shows it nothing.
async fn confirm_team(client: &RelayClient, team: Uuid) {
    let shared = client.share_device_with_team(team, true).await;
    assert!(matches!(shared, Err(RelayError::TeamUnconfirmed)));
    // The relay tells the account's other devices nothing when a team is made.
    client.refresh_teams();
    let mut teams = client.teams();
    tokio::time::timeout(
        WAIT,
        teams.wait_for(|t| t.unconfirmed.iter().any(|u| u.team_id == team)),
    )
    .await
    .expect("the relay lists the team to the other device")
    .unwrap();
    client.confirm_teams(&[team]).unwrap();
}

/// Sean's account (a desktop, and a headless host with two workspaces)
/// and Kim, another account, signed in. Sean owns a team the host is
/// shared with; Kim is not in it yet.
struct Teammates {
    account: Account,
    sean: Uuid,
    team: Uuid,
    kim_device: Device,
    kim: RelayClient,
    kim_account: Uuid,
    /// Kim's account fingerprint, as the host user compares it.
    kim_fp: String,
    wa: String,
    wb: String,
    chat_a: String,
}

impl Teammates {
    /// `None` when the relay does not offer teams
    /// (`RELAY_FEATURE_TEAMS=false make relay-e2e`): nothing to test then.
    async fn new(env: &Env, label: &str) -> Option<Self> {
        let account = Account::new(env, &format!("E2E Sean {label}")).await;
        let sean = account.desktop.own_account().unwrap();
        let (wa, wb, chat_a) = seed_two_workspaces(&account);
        let kim_device = Device::new("kim", &env.origin);
        let kim = sign_in_root(env, &kim_device, &format!("E2E Kim {label}")).await;
        let kim_account = kim.own_account().unwrap();
        let kim_fp = kim.own_pin().unwrap().unwrap().log().account_fingerprint();
        let team = match account.desktop.create_team("E2E Platform").await {
            Ok(team) => team,
            Err(RelayError::FeatureDisabled(_)) => {
                eprintln!("teams are off at this relay: skipped");
                kim.shutdown().await;
                account.stop().await;
                return None;
            }
            Err(e) => panic!("create_team: {e}"),
        };
        confirm_team(account.relay_host.client(), team).await;
        account
            .relay_host
            .client()
            .share_device_with_team(team, true)
            .await
            .unwrap();
        Some(Self {
            account,
            sean,
            team,
            kim_device,
            kim,
            kim_account,
            kim_fp,
            wa,
            wb,
            chat_a,
        })
    }

    /// The host's own relay client (Sean's account).
    fn host(&self) -> &RelayClient {
        self.account.relay_host.client()
    }

    /// A link invite to Sean's team, made on the host.
    async fn link_invite(&self) -> (Uuid, InviteLink) {
        let invite = self
            .host()
            .create_link_invite(self.team, None)
            .await
            .unwrap();
        // The URL holds the invite secret: parsed, never printed.
        let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
        (invite.invite_id, link)
    }

    /// Kim joins Sean's team through a link, and the host pins Kim.
    async fn kim_joins(&self) {
        let (_, link) = self.link_invite().await;
        let joined = self.kim.redeem_invite_link(&link).await.unwrap();
        assert!(joined.inviter_verified, "the link's fingerprint matched");
        self.wait_host_pins_kim().await;
    }

    /// The host pins Kim through the team (trust on first use, §6.7).
    async fn wait_host_pins_kim(&self) {
        let deadline = Instant::now() + WAIT;
        while self.host().pin(self.kim_account).unwrap().is_none() {
            assert!(Instant::now() < deadline, "the host never pinned Kim");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Who is in the team before a link invite exists, read as
    /// `RelayControl::team_invite` reads it (#1268): the relay's list now,
    /// the cached list, and the host's own account.
    async fn prior_members(&self) -> Vec<Uuid> {
        let host = self.host();
        let mut members: std::collections::HashSet<Uuid> = host
            .team_member_ids(self.team)
            .await
            .unwrap()
            .unwrap_or_default()
            .into_iter()
            .collect();
        if let Some(t) = host
            .teams_snapshot()
            .teams
            .iter()
            .find(|t| t.team_id == self.team)
        {
            members.extend(t.members.iter().map(|m| m.account_id));
        }
        members.extend(host.own_account());
        members.into_iter().collect()
    }

    /// The team's members as the relay lists them now, which is what
    /// `RelayControl::confirm_invite_grant` passes to
    /// `PersonGrants::confirm_invite` (#1268).
    async fn team_members_now(&self) -> Option<Vec<Uuid>> {
        self.host().team_member_ids(self.team).await.unwrap()
    }

    fn grant(&self, role: Role, scope: GrantScope) {
        self.account
            .relay_host
            .grants()
            .grant(
                self.kim_account,
                &self.kim_fp,
                role,
                scope,
                Some("Kim".into()),
                Some(self.account.relay_host.sessions()),
            )
            .unwrap();
    }

    fn only_alpha(&self) -> GrantScope {
        GrantScope::Targets {
            targets: vec![GrantTarget::Workspace(self.wa.clone())],
        }
    }

    /// Kim asks the host for a session, as a contact (on the pipe).
    async fn kim_connects(&self) -> Result<RelayTransport, SessionError> {
        self.kim_connects_to(self.account.host_id()).await
    }

    async fn kim_connects_to(&self, device: [u8; 32]) -> Result<RelayTransport, SessionError> {
        connect_to_contact(
            &self.kim,
            self.sean,
            device,
            None,
            "kim",
            APP_VERSION,
            timings(),
            ConnectOptions { direct_wss: false },
        )
        .await
    }

    /// The desktop's own session to the host (Owner).
    async fn desktop_session(&self) -> RelayTransport {
        connect(
            &self.account.desktop,
            self.account.host_id(),
            None,
            "e2e-desktop",
            APP_VERSION,
            timings(),
        )
        .await
        .expect("the desktop's own session")
    }

    /// Kim's live sessions on the host.
    fn kim_sessions(&self) -> Vec<claudette::relay::session::SessionSummary> {
        let kim = self.kim_account.to_string();
        self.account
            .relay_host
            .sessions()
            .list()
            .into_iter()
            .filter(|s| s.guest_account_id == kim)
            .collect()
    }

    /// Kim's trust row (binding, refusal, how verified) on her device.
    fn kim_trust(&self, account: Uuid) -> claudette::db::RelayTrustRow {
        self.kim_pins().trust(account).unwrap()
    }

    fn kim_pins(&self) -> PinStore {
        PinStore::new(self.kim_device.db_path(), self.kim.origin().clone())
    }

    async fn stop(self) {
        self.kim.shutdown().await;
        self.account.stop().await;
    }
}

/// The workspace ids `load_initial_data` returned.
fn workspace_ids(init: &Value) -> Vec<String> {
    let mut ids: Vec<String> = init["result"]["workspaces"]
        .as_array()
        .unwrap_or_else(|| panic!("no workspaces in {init}"))
        .iter()
        .map(|w| w["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

fn fp_digits(fp: &str) -> String {
    fp.chars().filter(char::is_ascii_digit).collect()
}

/// The next `workspace-presence` event matching `pick`, bounded by
/// [`WAIT`]. Every presence event seen on the way is passed to `seen`.
async fn next_presence(
    rx: &mut broadcast::Receiver<ServerEvent>,
    what: &str,
    mut seen: impl FnMut(&Value),
    mut pick: impl FnMut(&Value) -> bool,
) -> Value {
    tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await {
                Ok(e) if e.event == "workspace-presence" => {
                    seen(&e.payload);
                    if pick(&e.payload) {
                        return e.payload;
                    }
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => panic!("{what}: event stream closed"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

fn participant<'a>(presence: &'a Value, key: &str) -> Option<&'a Value> {
    presence["participants"]
        .as_array()?
        .iter()
        .find(|p| p["key"] == key)
}

/// Wait until the host serves no session of Kim's.
async fn wait_no_kim_sessions(s: &Teammates, what: &str) {
    let deadline = Instant::now() + WAIT;
    while !s.kim_sessions().is_empty() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Invite with a scoped role, end to end: the host user invites Kim with
/// a proposed Viewer grant on one workspace, Kim redeems the link, the
/// host user confirms it, and Kim's session sees only that workspace. Her
/// presence there carries her verified identity and her role's limits;
/// presence from the other workspace never reaches her. Removing the
/// grant ends her session at once and she cannot come back. Both ends
/// count the session's path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn an_invite_with_a_scoped_role_shows_one_workspace_until_removed() {
    let env = env();
    let Some(s) = Teammates::new(&env, "Scoped").await else {
        return;
    };
    let grants = s.account.relay_host.grants();
    let sessions = s.account.relay_host.sessions();

    // The invite and its proposal, recorded as `RelayControl::team_invite`
    // records a link's: with its team and the members the team had before
    // the link existed (#1268). D67: a scoped proposal above Viewer is
    // refused.
    let prior = s.prior_members().await;
    assert!(prior.contains(&s.sean), "{prior:?}");
    assert!(!prior.contains(&s.kim_account), "{prior:?}");
    let invite = s
        .host()
        .create_link_invite(s.team, Some(Role::Viewer))
        .await
        .unwrap();
    let refused = grants.propose_for_team_invite(
        invite.invite_id,
        s.team,
        None,
        &prior,
        Role::Collaborator,
        s.only_alpha(),
        invite.expires_at,
    );
    assert!(
        matches!(
            refused,
            Err(GrantError::ScopedRoleTooHigh(Role::Collaborator))
        ),
        "a scoped Collaborator proposal is refused (D67): {refused:?}"
    );
    grants
        .propose_for_team_invite(
            invite.invite_id,
            s.team,
            None,
            &prior,
            Role::Viewer,
            s.only_alpha(),
            invite.expires_at,
        )
        .unwrap();
    let proposal = grants.invite_proposal(invite.invite_id).unwrap().unwrap();
    let team_text = s.team.to_string();
    assert_eq!(proposal.team_id.as_deref(), Some(team_text.as_str()));
    assert_eq!(proposal.target_account_id, None);
    let recorded = proposal.prior_member_ids.clone().unwrap();
    assert!(recorded.contains(&s.sean.to_string()), "{recorded:?}");
    assert!(
        !recorded.contains(&s.kim_account.to_string()),
        "{recorded:?}"
    );
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = s.kim.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified, "the link's fingerprint matched");
    assert_eq!(joined.team_id, s.team);
    assert_eq!(joined.inviter_account_id, s.sean);
    s.wait_host_pins_kim().await;
    // The host shows Kim as a teammate with the role its invite proposed.
    // Which invite she redeemed is not visible to the host here: the host
    // user confirms the proposal for her below.
    let mut host_teams = s.host().teams();
    wait_watch(
        &mut host_teams,
        "Kim with the proposed role, on the host",
        |t| {
            t.contacts
                .iter()
                .any(|c| c.account_id == s.kim_account && c.proposed_role == Some(Role::Viewer))
        },
    )
    .await;

    // Accepted but not confirmed by the host user: no access yet.
    let err = s.kim_connects().await.expect_err("not confirmed yet");
    assert!(matches!(err, SessionError::Denied(_)), "{err:?}");
    // Confirmed against the team as the relay lists it now, as
    // `RelayControl::confirm_invite_grant` does (#1268). The link is for
    // nobody who was already a member (the host user), and for nobody
    // when the team is not listed; neither refusal uses the proposal up.
    let members = s.team_members_now().await;
    let listed = members.clone().unwrap_or_default();
    assert!(listed.contains(&s.kim_account), "{listed:?}");
    let sean_fp = s
        .host()
        .own_pin()
        .unwrap()
        .unwrap()
        .log()
        .account_fingerprint();
    let err = grants
        .confirm_invite(
            invite.invite_id,
            s.sean,
            &sean_fp,
            None,
            Some(sessions),
            members.as_deref(),
        )
        .expect_err("the link is not for someone already in the team");
    assert!(matches!(err, GrantError::ExistingMember), "{err:?}");
    let err = grants
        .confirm_invite(
            invite.invite_id,
            s.kim_account,
            &s.kim_fp,
            Some("Kim".into()),
            Some(sessions),
            None,
        )
        .expect_err("a team that is not listed confirms nobody");
    assert!(matches!(err, GrantError::NotInTeam), "{err:?}");
    let grant = grants
        .confirm_invite(
            invite.invite_id,
            s.kim_account,
            &s.kim_fp,
            Some("Kim".into()),
            Some(sessions),
            members.as_deref(),
        )
        .unwrap();
    assert_eq!(grant.role, Role::Viewer);
    assert_eq!(grant.scope, s.only_alpha());
    assert!(
        grants.invite_proposal(invite.invite_id).unwrap().is_none(),
        "a confirmed proposal is used up"
    );

    let t = Instant::now();
    let kim = s.kim_connects().await.expect("Kim connects");
    println!(
        "[relay-e2e] teammate session (contact connect to open): {:?}",
        t.elapsed()
    );
    kim.record_paths(&PathStatsRecorder::for_database(&s.kim_device.db_path()));
    assert_eq!(*kim.role().borrow(), Some(Role::Viewer));
    let init = rpc(&kim, "load_initial_data", json!({})).await;
    assert_eq!(workspace_ids(&init), std::slice::from_ref(&s.wa), "{init}");
    assert!(!init.to_string().contains("SECRET-B"), "{init}");

    // Presence (#1127). The desktop's own session watches.
    let own = s.desktop_session().await;
    let mut own_events = own.event_stream();
    // The host sends events to a session from its first request on. Without
    // one, Kim's update below can come before the host serves this session.
    rpc(&own, "load_initial_data", json!({})).await;
    let mut kim_events = kim.event_stream();
    let v = rpc(
        &kim,
        "presence.update",
        json!({"workspace_id": s.wa, "chat_session_id": s.chat_a,
               "typing": true, "in_terminal": true,
               "author": {"kind": "relay", "account_id": s.sean.to_string(), "own_account": true}}),
    )
    .await;
    let kim_key = v["result"]["you"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    let me = participant(&v["result"]["presence"], &kim_key)
        .unwrap_or_else(|| panic!("Kim is not in {v}"))
        .clone();
    // Who she is comes from her verified session, not from the params.
    assert_eq!(me["author"]["kind"], "relay", "{me}");
    assert_eq!(me["author"]["account_id"], json!(s.kim_account.to_string()));
    assert_eq!(
        fp_digits(me["author"]["account_fingerprint"].as_str().unwrap()),
        fp_digits(&s.kim_fp)
    );
    assert_eq!(me["author"]["own_account"], false);
    // A Viewer can neither be typing nor in a terminal.
    assert_eq!(
        (me["typing"].clone(), me["in_terminal"].clone()),
        (json!(false), json!(false))
    );
    assert_eq!(me["chat_session_id"], json!(s.chat_a));
    // The other workspace is refused before it reaches the host.
    let before = s.account.host.calls().len();
    let v = rpc(&kim, "presence.update", json!({"workspace_id": s.wb})).await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    assert_eq!(
        s.account.host.calls().len(),
        before,
        "the refused report reached the host"
    );

    // The host's own user sees Kim in alpha.
    next_presence(
        &mut own_events,
        "Kim in alpha, on the desktop",
        |_| {},
        |p| p["workspace_id"] == s.wa.as_str() && participant(p, &kim_key).is_some(),
    )
    .await;
    // The desktop reports itself in SECRET-B, then in alpha. Kim receives
    // alpha's event and never SECRET-B's, which was published first.
    let v = rpc(&own, "presence.update", json!({"workspace_id": s.wb})).await;
    let own_key = v["result"]["you"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string();
    rpc(&own, "presence.update", json!({"workspace_id": s.wa})).await;
    let mut leaked = Vec::new();
    let sentinel = next_presence(
        &mut kim_events,
        "the desktop in alpha, for Kim",
        |p| {
            if p["workspace_id"] != s.wa.as_str() {
                leaked.push(p.clone());
            }
        },
        |p| p["workspace_id"] == s.wa.as_str() && participant(p, &own_key).is_some(),
    )
    .await;
    assert!(
        leaked.is_empty(),
        "presence outside Kim's grant: {leaked:?}"
    );
    let host_user = participant(&sentinel, &own_key).unwrap();
    assert_eq!(host_user["author"]["own_account"], true, "{sentinel}");

    // Removal: the host user takes the grant away. The session ends at
    // once (no grace, no resume), her presence goes with it, and she
    // cannot open another.
    let mut closed = kim.closed();
    let t = Instant::now();
    assert!(grants.revoke(s.kim_account, Some(sessions)).unwrap());
    wait_watch(&mut closed, "Kim's session closed", |c| *c).await;
    wait_no_kim_sessions(&s, "the host kept Kim's session").await;
    println!(
        "[relay-e2e] grant removal to Kim's session ending: {:?}",
        t.elapsed()
    );
    assert_eq!(
        kim.ended_reason().as_deref(),
        Some(end_reason::ACCESS_REVOKED)
    );
    next_presence(
        &mut own_events,
        "Kim gone from alpha",
        |_| {},
        |p| p["workspace_id"] == s.wa.as_str() && participant(p, &kim_key).is_none(),
    )
    .await;
    assert!(
        kim.send(json!({"method": "load_initial_data", "params": {}}))
            .await
            .is_err(),
        "a removed session answered"
    );
    let err = s.kim_connects().await.expect_err("no grant any more");
    assert!(matches!(err, SessionError::Denied(_)), "{err:?}");

    // Path counters (#1130): the host counted Kim's and the desktop's
    // sessions on the pipe; Kim, as guest, her own.
    drop(own);
    let host = host_path_stats(&s.account);
    assert!(host.host_sessions >= 2, "{host:#?}");
    let pipe = path_totals(&host, RelayPathKind::Pipe);
    assert!(
        pipe.sessions >= 2 && pipe.bytes_in > 0 && pipe.bytes_out > 0,
        "{host:#?}"
    );
    assert_eq!(
        path_totals(&host, RelayPathKind::Direct).sessions,
        0,
        "{host:#?}"
    );
    let guest = guest_path_stats(&s.kim_device.db_path());
    assert_eq!(
        (guest.guest_sessions, guest.host_sessions),
        (1, 0),
        "{guest:#?}"
    );
    let pipe = path_totals(&guest, RelayPathKind::Pipe);
    assert!(
        pipe.sessions == 1 && pipe.bytes_out > 0 && pipe.bytes_in > 0,
        "{guest:#?}"
    );

    s.stop().await;
}

/// Role and scope changes reach a live session (§11.5): Kim holds a
/// whole-machine Collaborator grant, prompts (recorded with her verified
/// identity, #1127), then the host user downgrades her to Viewer and
/// narrows her to one workspace while her session stays open. Then Sean
/// removes her from the team.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn role_and_scope_changes_reach_a_live_session() {
    let env = env();
    let Some(s) = Teammates::new(&env, "Live").await else {
        return;
    };
    s.kim_joins().await;
    s.grant(Role::Collaborator, GrantScope::WholeMachine);
    let kim = s.kim_connects().await.expect("Kim connects");
    assert_eq!(*kim.role().borrow(), Some(Role::Collaborator));
    let mut both = vec![s.wa.clone(), s.wb.clone()];
    both.sort();
    assert_eq!(
        workspace_ids(&rpc(&kim, "load_initial_data", json!({})).await),
        both
    );

    // Attribution (#1127): the prompt's author is the authenticated
    // caller, whatever the params claim.
    let m1 = Uuid::new_v4().to_string();
    let prompt = json!({"chat_session_id": s.chat_a, "content": "from Kim", "message_id": m1,
                        "author": {"kind": "relay", "account_id": s.sean.to_string(), "own_account": true}});
    let v = rpc(&kim, "send_chat_message", prompt.clone()).await;
    assert!(v.get("error").is_none(), "{v}");
    let host_db = Database::open(&s.account.host_device.db_path()).unwrap();
    let rows = host_db.chat_attributions(&s.chat_a).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(
        (row.action.as_str(), row.author_kind.as_str()),
        ("prompt", "relay")
    );
    assert_eq!(row.message_id.as_deref(), Some(m1.as_str()));
    assert_eq!(row.account_id, Some(s.kim_account.to_string()));
    assert_eq!(
        row.account_fingerprint.as_deref().map(fp_digits),
        Some(fp_digits(&s.kim_fp))
    );
    assert_eq!(row.device_id.as_deref(), Some(s.kim.device_id().as_str()));
    assert!(!row.own_account);
    assert!(row.session_id.is_some());
    // The history Kim reads names her as the author.
    let history = rpc(
        &kim,
        "load_chat_history",
        json!({"chat_session_id": s.chat_a}),
    )
    .await;
    let sent = history["result"]
        .as_array()
        .and_then(|m| m.iter().find(|m| m["id"] == m1.as_str()))
        .unwrap_or_else(|| panic!("message {m1} not in {history}"));
    assert_eq!(sent["author"]["kind"], "relay", "{sent}");
    assert_eq!(
        sent["author"]["account_id"],
        json!(s.kim_account.to_string())
    );
    assert_eq!(sent["author"]["own_account"], false);
    // Kim's own repeat of a stored message is answered before the host runs
    // it, with the text a phone reads as "already sent".
    let before = s.account.host.calls().len();
    let v = rpc(&kim, "send_chat_message", prompt).await;
    assert_eq!(
        v["error"]["message"], "UNIQUE constraint failed: chat_messages.id",
        "{v}"
    );
    assert_eq!(
        s.account.host.calls().len(),
        before,
        "the replay reached the host"
    );
    // The host's own desktop is recorded as the own account.
    let own = s.desktop_session().await;
    let m2 = Uuid::new_v4().to_string();
    let v = rpc(
        &own,
        "send_chat_message",
        json!({"chat_session_id": s.chat_a, "content": "from Sean", "message_id": m2}),
    )
    .await;
    assert!(v.get("error").is_none(), "{v}");
    let row = host_db
        .chat_attributions(&s.chat_a)
        .unwrap()
        .into_iter()
        .find(|r| r.message_id.as_deref() == Some(m2.as_str()))
        .expect("the desktop's prompt is recorded");
    assert!(row.own_account);
    assert_eq!(row.account_id, Some(s.sean.to_string()));
    drop(own);
    // That made the chat Sean's (#1487). Kim prompts another one.
    let kims_chat = host_db.create_chat_session(&s.wa).unwrap().id;
    let v = rpc(
        &kim,
        "send_chat_message",
        json!({"chat_session_id": kims_chat, "content": "from Kim"}),
    )
    .await;
    assert!(v.get("error").is_none(), "{v}");

    // A Collaborator may rename a chat.
    let rename = |name: &str| json!({"chat_session_id": s.chat_a, "name": name});
    let v = rpc(&kim, "rename_chat_session", rename("by Kim")).await;
    assert!(v.get("error").is_none(), "{v}");

    // Downgrade, live: the role changes from the next request on, in the
    // same session.
    let session_id = kim.session_id().to_string();
    let mut role = kim.role();
    let t = Instant::now();
    s.account
        .relay_host
        .grants()
        .set_role(
            s.kim_account,
            Role::Viewer,
            Some(s.account.relay_host.sessions()),
        )
        .unwrap();
    wait_watch(&mut role, "Kim's role to Viewer", |r| {
        *r == Some(Role::Viewer)
    })
    .await;
    println!(
        "[relay-e2e] role downgrade reaching the guest: {:?}",
        t.elapsed()
    );
    let before = s.account.host.calls().len();
    let v = rpc(&kim, "rename_chat_session", rename("by Viewer Kim")).await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    let v = rpc(
        &kim,
        "send_chat_message",
        json!({"chat_session_id": s.chat_a, "content": "still here?"}),
    )
    .await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    assert_eq!(
        workspace_ids(&rpc(&kim, "load_initial_data", json!({})).await),
        both,
        "reads still work, over the whole machine"
    );
    assert_eq!(
        s.account.host.calls()[before..],
        [("load_initial_data".to_string(), Role::Viewer)],
        "only the read reached the host"
    );
    let listed = s.kim_sessions();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].session_id.as_str(), listed[0].role),
        (session_id.as_str(), Role::Viewer)
    );

    // Narrowed, live, to alpha. The chat Kim prompted while she had the
    // whole machine is released: the host stops its agent on her behalf,
    // since an agent may reach anywhere on the disk (D67). Not in the chat
    // that Sean prompted after her.
    s.grant(Role::Viewer, s.only_alpha());
    let init = rpc(&kim, "load_initial_data", json!({})).await;
    assert_eq!(workspace_ids(&init), std::slice::from_ref(&s.wa), "{init}");
    assert!(!init.to_string().contains("SECRET-B"), "{init}");
    let before = s.account.host.calls().len();
    let v = rpc(&kim, "list_chat_sessions", json!({"workspace_id": s.wb})).await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    assert!(
        !s.account.host.calls()[before..]
            .iter()
            .any(|(m, _)| m == "list_chat_sessions"),
        "the refused listing reached the host"
    );
    let deadline = Instant::now() + WAIT;
    while !s
        .account
        .host
        .calls()
        .contains(&("stop_agent".to_string(), Role::Approver))
    {
        assert!(
            Instant::now() < deadline,
            "the prompted chat's agent was never stopped"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        s.account.host.stopped_chats(),
        std::slice::from_ref(&kims_chat),
        "the stop targets the chat that is still Kim's"
    );
    assert!(!*kim.closed().borrow(), "the session survived the changes");
    assert_eq!(s.kim_sessions()[0].session_id, session_id);

    // Team removal (D51): the relay ends Kim's team membership, so she can
    // no longer reach the host's shared device...
    let mut kim_teams = s.kim.teams();
    s.account
        .desktop
        .remove_team_member(s.team, s.kim_account)
        .await
        .unwrap();
    wait_watch(&mut kim_teams, "Sean's team gone for Kim", |t| {
        t.available && !t.teams.iter().any(|t| t.team_id == s.team)
    })
    .await;
    let err = s
        .kim_connects()
        .await
        .expect_err("not in the team any more");
    // (Kim's own client refuses from the relay's `team_list`; the relay's
    // `not_reachable` refusal is covered by the relay's own tests.)
    assert!(
        matches!(err, SessionError::Relay(RelayError::Mismatch(m))
            if m == "the device is not shared with a team of this account"),
        "{err:?}"
    );
    println!("[relay-e2e] connect after team removal refused: {err}");
    // ...but a session already running is the host's to end (D51,
    // PROTOCOL §12.2 "Leaving and removal", §11.5): the relay leaves live
    // pipes alone, and hosts decide by their own grants. Kim's grant
    // still stands, so the session keeps serving her until the host user
    // removes the grant, which ends it at once. This pins current
    // behaviour: if removing a member from the host's own team is to end
    // its grant too, the session must close here instead.
    let mut closed = kim.closed();
    let stayed_open = tokio::time::timeout(Duration::from_secs(2), closed.wait_for(|c| *c))
        .await
        .is_err();
    assert!(
        stayed_open,
        "the session closed within 2 s of the team removal"
    );
    let still = rpc(&kim, "load_initial_data", json!({})).await;
    assert_eq!(
        workspace_ids(&still),
        std::slice::from_ref(&s.wa),
        "{still}"
    );
    s.account
        .relay_host
        .grants()
        .revoke(s.kim_account, Some(s.account.relay_host.sessions()))
        .unwrap();
    wait_watch(&mut closed, "Kim's session closed", |c| *c).await;
    assert_eq!(
        kim.ended_reason().as_deref(),
        Some(end_reason::ACCESS_REVOKED)
    );
    wait_no_kim_sessions(&s, "the host kept Kim's session").await;

    let _ = kim.close().await;
    s.stop().await;
}

/// A malicious relay substitutes a key for the host it shows the guest
/// (§6.7). First the relay's database lists an attacker's key as a device
/// Sean shares with the team: Kim's verified copy of Sean's log does not
/// have it, so she refuses it. Then it also gains an add record for that
/// key in Sean's log, signed by the attacker: Kim, who pinned Sean through
/// the team, refuses Sean's log, so neither the real host nor the
/// substituted device gets a session, and nothing reaches the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_host_key_substituted_for_the_guest_is_refused() {
    let env = env();
    let Some(s) = Teammates::new(&env, "Substituted").await else {
        return;
    };
    s.kim_joins().await;
    s.grant(Role::Viewer, s.only_alpha());
    // Sanity: before tampering, Kim connects.
    let before = s.kim_connects().await.expect("session before tampering");
    let _ = before.close().await;
    // A closed guest leaves its logical session for the resume grace
    // period; nothing below may add one.
    let sessions_before = s.kim_sessions().len();
    let calls_before = s.account.host.calls().len();
    let pinned = s.kim.pin(s.sean).unwrap().expect("Kim pinned Sean");
    let pinned_head = pinned.head();

    // An attacker's key, as the relay would show it for Sean.
    let mallory = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "mallory").unwrap();
    let p = mallory.public_identity();
    let host_pin = s.account.desktop.own_pin().unwrap().unwrap();
    let (head_seq, head_hash) = host_pin.head();
    let forged = DeviceRecord {
        account_id: s.sean,
        seq: head_seq + 1,
        prev_hash: head_hash,
        created_at: claudette::relay::encoding::now_ms(),
        signer: p.ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Server,
            name: "e2e-host".into(),
        },
    }
    .sign(&mallory);
    // 1. The relay lists the attacker's key as a device Sean shares with
    //    the team (the device row `Devices.append` would write, and a
    //    share), but Sean's log is untouched: Kim's verified log does not
    //    have the key, so she refuses it.
    psql(
        &env,
        &format!(
            "INSERT INTO devices (device_id, account_id, epoch, x25519_pub, binding_sig, device_kind, \
             name, added_seq, inserted_at, updated_at) \
             SELECT '\\x{}', id, log_epoch, '\\x{}', '\\x{}', 2, 'e2e-host', {}, now(), now() \
             FROM accounts WHERE id = '{}' RETURNING added_seq",
            hex::encode(p.ed25519_public),
            hex::encode(p.x25519_public),
            hex::encode(p.binding_signature),
            head_seq + 1,
            s.sean
        ),
    )
    .await;
    psql(
        &env,
        &format!(
            "INSERT INTO team_shared_devices (team_id, device_id, account_id, inserted_at) \
             VALUES ('{}', '\\x{}', '{}', now())",
            s.team,
            hex::encode(p.ed25519_public),
            s.sean
        ),
    )
    .await;

    let err = s
        .kim_connects_to(p.ed25519_public)
        .await
        .expect_err("a key Sean's log does not have is refused");
    assert!(
        matches!(
            err,
            SessionError::Relay(RelayError::Trust(TrustError::DeviceNotActive { device_id }))
                if device_id == p.ed25519_public
        ),
        "{err:?}"
    );
    println!("[relay-e2e] a device the relay alone lists refused to the guest: {err}");

    // 2. The relay also adds the key to Sean's log, signed by the
    //    attacker. Kim refuses Sean's log, for the real host and for the
    //    substituted key alike.
    insert_log_entry(&env, s.sean, &forged).await;

    for (what, device) in [
        ("the real host", s.account.host_id()),
        ("the substituted key", p.ed25519_public),
    ] {
        let err = s
            .kim_connects_to(device)
            .await
            .expect_err("a substituted log is refused");
        assert!(
            matches!(
                err,
                SessionError::Relay(RelayError::Trust(TrustError::Invalid(
                    LogError::SignerNotActive { .. }
                )))
            ),
            "{what}: {err:?}"
        );
        println!("[relay-e2e] {what} refused to the guest: {err}");
    }
    // Kim's pin of Sean did not move, and she shows Sean as refused.
    assert_eq!(s.kim.pin(s.sean).unwrap().unwrap().head(), pinned_head);
    s.kim.refresh_teams();
    let mut teams = s.kim.teams();
    wait_watch(&mut teams, "Sean refused in Kim's contacts", |t| {
        t.contacts.iter().any(|c| {
            c.account_id == s.sean
                && matches!(
                    c.status,
                    claudette::relay::teams::ContactStatus::Refused { .. }
                )
        })
    })
    .await;
    assert_eq!(
        s.account.host.calls().len(),
        calls_before,
        "nothing reached the host"
    );
    assert_eq!(
        s.kim_sessions().len(),
        sessions_before,
        "no session was added"
    );
    s.stop().await;
}

/// D71, D72: a link whose fingerprint Sean's log contradicts. The relay
/// accepts the secret, so Kim joins on the relay; her client then finds
/// that the inviter's root does not have the link's fingerprint, refuses
/// Sean persistently, quarantines the team and leaves it. Her own team is
/// untouched. The refusal, the quarantine and the link's binding outlive
/// a restart, and the binding is kept although the relay's answer failed
/// (D74).
///
/// The failed link's binding is tentative (#1256, #1268), so it cannot
/// lock out the genuine link: a later genuine link from Sean replaces it,
/// passes every check, lifts the refusal and the quarantine, and confirms
/// Sean's real fingerprint. A confirmed binding is never replaced (D72):
/// a link naming another fingerprint after that is refused before
/// anything is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_link_the_inviters_log_contradicts_is_refused_and_remembered() {
    let env = env();
    let Some(mut s) = Teammates::new(&env, "Contradicted").await else {
        return;
    };
    let kims_team = s.kim.create_team("E2E Kim's own").await.unwrap();
    let sean_fp = fp_digits(
        &s.account
            .desktop
            .own_pin()
            .unwrap()
            .unwrap()
            .log()
            .account_fingerprint(),
    );
    // Another valid-looking fingerprint in the link.
    let wrong_fp: String = sean_fp
        .chars()
        .map(|c| char::from(b'0' + (c as u8 - b'0' + 1) % 10))
        .collect();
    let (invite_id, link) = s.link_invite().await;
    let tampered = link
        .url()
        .expose()
        .replace(&format!("fp={sean_fp}"), &format!("fp={wrong_fp}"));
    let tampered = InviteLink::parse(&tampered).unwrap();
    assert_eq!(
        tampered.inviter_fingerprint, wrong_fp,
        "the link was rewritten"
    );

    let err = s
        .kim
        .redeem_invite_link(&tampered)
        .await
        .expect_err("the inviter's log contradicts the link");
    assert!(
        matches!(
            err,
            RelayError::Trust(TrustError::FingerprintMismatch { .. })
        ),
        "{err:?}"
    );
    println!("[relay-e2e] contradicted link refused: {err}");
    // The relay did accept the secret: the invite is used...
    assert_eq!(
        psql(
            &env,
            &format!("SELECT used_at IS NOT NULL FROM team_invites WHERE id = '{invite_id}'")
        )
        .await,
        "t"
    );
    // ...but Kim left the team, which is quarantined; her own team stays.
    let member = |team: Uuid| {
        format!(
            "SELECT count(*) FROM team_members WHERE team_id = '{team}' AND account_id = '{}'",
            s.kim_account
        )
    };
    assert_eq!(
        psql(&env, &member(s.team)).await,
        "0",
        "Kim is still in Sean's team"
    );
    assert_eq!(
        psql(&env, &member(kims_team)).await,
        "1",
        "Kim left her own team"
    );
    let quarantined = s.kim_pins().quarantined().unwrap();
    assert!(quarantined.contains(&s.team), "{quarantined:?}");
    assert!(!quarantined.contains(&kims_team), "{quarantined:?}");
    // Sean is refused, bound to the link's fingerprint, and not pinned.
    let trust = s.kim_trust(s.sean);
    assert!(trust.refused_reason.is_some(), "{trust:?}");
    assert_eq!(
        trust.expected_fingerprint.as_deref().map(fp_digits),
        Some(wrong_fp.clone())
    );
    assert!(s.kim.pin(s.sean).unwrap().is_none());

    // The failed redeem confirmed nothing: the binding is tentative.
    assert!(!trust.expected_confirmed, "{trust:?}");

    // After a restart, the refusal, the quarantine and the tentative
    // binding all still hold.
    s.kim.shutdown().await;
    s.kim = s.kim_device.client().await;
    s.kim.connect().await.unwrap();
    s.kim.wait_ready(WAIT).await.expect("Kim back");
    let trust = s.kim_trust(s.sean);
    assert!(trust.refused_reason.is_some(), "{trust:?}");
    assert_eq!(
        trust.expected_fingerprint.as_deref().map(fp_digits),
        Some(wrong_fp.clone())
    );
    assert!(!trust.expected_confirmed, "{trust:?}");
    assert!(s.kim_pins().quarantined().unwrap().contains(&s.team));
    assert!(s.kim.pin(s.sean).unwrap().is_none());

    // #1268 (#1256): a tentative binding does not lock out the genuine
    // link. Sean's genuine link replaces it, passes every check, lifts the
    // refusal and the quarantine, and confirms his real fingerprint.
    let (_, genuine) = s.link_invite().await;
    let joined = s.kim.redeem_invite_link(&genuine).await.unwrap();
    assert!(joined.inviter_verified);
    assert_eq!(
        (joined.team_id, joined.inviter_account_id),
        (s.team, s.sean)
    );
    let trust = s.kim_trust(s.sean);
    assert!(trust.refused_reason.is_none(), "{trust:?}");
    assert_eq!(
        trust.expected_fingerprint.as_deref().map(fp_digits),
        Some(sean_fp.clone())
    );
    assert!(trust.expected_confirmed, "{trust:?}");
    assert_eq!(trust.verified_by.as_deref(), Some("link"));
    assert!(s.kim.pin(s.sean).unwrap().is_some());
    let quarantined = s.kim_pins().quarantined().unwrap();
    assert!(!quarantined.contains(&s.team), "{quarantined:?}");
    assert!(!quarantined.contains(&kims_team), "{quarantined:?}");
    assert_eq!(psql(&env, &member(s.team)).await, "1");

    // D72: the confirmed binding is never replaced. A link naming another
    // fingerprint for Sean is refused before it reaches the relay.
    let (other_id, other) = s.link_invite().await;
    let other = InviteLink::parse(
        &other
            .url()
            .expose()
            .replace(&format!("fp={sean_fp}"), &format!("fp={wrong_fp}")),
    )
    .unwrap();
    assert_eq!(
        other.inviter_fingerprint, wrong_fp,
        "the link was rewritten"
    );
    let err = s
        .kim
        .redeem_invite_link(&other)
        .await
        .expect_err("another fingerprint is confirmed for Sean");
    assert!(
        matches!(err, RelayError::FingerprintBound { .. }),
        "{err:?}"
    );
    assert_eq!(
        psql(
            &env,
            &format!("SELECT used_at IS NULL FROM team_invites WHERE id = '{other_id}'")
        )
        .await,
        "t",
        "the link was never sent"
    );
    let trust = s.kim_trust(s.sean);
    assert!(trust.refused_reason.is_none(), "{trust:?}");
    assert_eq!(
        trust.expected_fingerprint.as_deref().map(fp_digits),
        Some(sean_fp.clone())
    );
    s.stop().await;
}

/// D71, D72: the relay rewrites a redeemed invite to name another inviter
/// and team (Mallory's, a real third account). Kim's client checks the
/// reply against the link, refuses it, and quarantines and leaves only
/// the link's team and the team that appeared during the redeem. Neither
/// Mallory nor Sean is refused or pinned on the relay's word, Sean's link
/// binding stays, and Kim's own team is untouched. A genuine link from
/// Sean then works, and lifts the quarantine of his team.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_redeem_the_relay_rewrote_quarantines_only_the_links_team() {
    let env = env();
    let Some(s) = Teammates::new(&env, "Rewritten").await else {
        return;
    };
    let mallory_device = Device::new("mallory", &env.origin);
    let mallory = sign_in_root(&env, &mallory_device, "E2E Mallory").await;
    let mallory_account = mallory.own_account().unwrap();
    let mallorys_team = mallory.create_team("E2E Mallory's").await.unwrap();
    let kims_team = s.kim.create_team("E2E Kim's own").await.unwrap();
    let sean_fp = s
        .account
        .desktop
        .own_pin()
        .unwrap()
        .unwrap()
        .log()
        .account_fingerprint();

    let (invite_id, link) = s.link_invite().await;
    psql(
        &env,
        &format!(
            "UPDATE team_invites SET team_id = '{mallorys_team}', inviter_account_id = '{mallory_account}', \
             inviter_device_id = '\\x{}' WHERE id = '{invite_id}' RETURNING id",
            hex::encode(device_id_bytes(&mallory.device_id()))
        ),
    )
    .await;
    let err = s
        .kim
        .redeem_invite_link(&link)
        .await
        .expect_err("a rewritten redeem is refused");
    assert!(
        matches!(err, RelayError::Mismatch(m) if m == "team invite inviter is not the link's"),
        "{err:?}"
    );
    println!("[relay-e2e] rewritten redeem refused: {err}");

    // Quarantined: the link's team (never joined) and Mallory's (joined by
    // the relay during the redeem, then left). Not Kim's own.
    let quarantined = s.kim_pins().quarantined().unwrap();
    let mut expected = vec![s.team, mallorys_team];
    expected.sort();
    let mut got: Vec<Uuid> = quarantined.into_iter().collect();
    got.sort();
    assert_eq!(got, expected);
    let member = |team: Uuid| {
        format!(
            "SELECT count(*) FROM team_members WHERE team_id = '{team}' AND account_id = '{}'",
            s.kim_account
        )
    };
    assert_eq!(
        psql(&env, &member(mallorys_team)).await,
        "0",
        "Kim stayed in Mallory's team"
    );
    assert_eq!(
        psql(&env, &member(kims_team)).await,
        "1",
        "Kim left her own team"
    );
    // Nobody is refused or pinned on the relay's word.
    assert!(s.kim_trust(mallory_account).refused_reason.is_none());
    assert!(
        s.kim.pin(mallory_account).unwrap().is_none(),
        "Mallory was pinned"
    );
    let sean_trust = s.kim_trust(s.sean);
    assert!(sean_trust.refused_reason.is_none(), "{sean_trust:?}");
    assert_eq!(
        sean_trust.expected_fingerprint.as_deref().map(fp_digits),
        Some(fp_digits(&sean_fp)),
        "the link's binding stays"
    );

    // A genuine link from Sean works, and his team is no longer
    // quarantined.
    let (_, genuine) = s.link_invite().await;
    let joined = s.kim.redeem_invite_link(&genuine).await.unwrap();
    assert!(joined.inviter_verified);
    assert_eq!(
        (joined.team_id, joined.inviter_account_id),
        (s.team, s.sean)
    );
    let quarantined = s.kim_pins().quarantined().unwrap();
    assert!(!quarantined.contains(&s.team), "{quarantined:?}");
    assert!(quarantined.contains(&mallorys_team), "{quarantined:?}");
    assert_eq!(s.kim_trust(s.sean).verified_by.as_deref(), Some("link"));
    assert_eq!(psql(&env, &member(s.team)).await, "1");

    mallory.shutdown().await;
    drop(mallory_device);
    s.stop().await;
}
