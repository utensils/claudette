//! The network-action UI state: card status lines, the sign-in row and
//! the MCP detect flow.

use claudette::agent_backend::AgentBackendConfig;
use claudette::mcp::{McpServer, McpSource};
use claudette::mcp_supervisor::McpStatusSnapshot;

use super::backend_cards;
use super::net_ui::{self, AuthUi, Login};
use crate::backend::settings::agents::auth::{AuthState, ClaudeAuthStatus, LoginEvent};
use crate::backend::settings::agents::discovery::Status;
use crate::backend::settings::agents::net::NetUpdate;
use crate::state::AppState;

fn with_card(id: &str) -> AppState {
    let mut s = AppState::default();
    let mut b = AgentBackendConfig::builtin_ollama();
    b.id = id.into();
    backend_cards::sync_cards(&mut s.settings_ui.agents.models.cards, &[b], None);
    s
}

#[test]
fn test_result_sets_status_or_error_and_clears_busy() {
    let mut s = with_card("ollama");
    s.settings_ui.agents.net.busy.insert("ollama".into());
    assert!(net_ui::card_busy(&s, "ollama"));
    net_ui::apply_update(
        &mut s,
        NetUpdate::Tested {
            id: "ollama".into(),
            result: Ok((
                Status {
                    ok: true,
                    message: "Connected. Found 2 model(s).".into(),
                },
                None,
            )),
        },
    );
    assert!(!net_ui::card_busy(&s, "ollama"));
    let c = &s.settings_ui.agents.models.cards["ollama"];
    assert_eq!(c.status.as_deref(), Some("Connected. Found 2 model(s)."));
    assert!(c.error.is_none());
    net_ui::apply_update(
        &mut s,
        NetUpdate::Tested {
            id: "ollama".into(),
            result: Ok((
                Status {
                    ok: false,
                    message: "rejected".into(),
                },
                None,
            )),
        },
    );
    let c = &s.settings_ui.agents.models.cards["ollama"];
    assert!(c.status.is_none());
    assert_eq!(c.error.as_deref(), Some("rejected"));
}

#[test]
fn refresh_result_counts_models() {
    let mut s = with_card("ollama");
    let mut b = AgentBackendConfig::builtin_ollama();
    b.discovered_models = vec![claudette::agent_backend::AgentBackendModel {
        id: "m".into(),
        label: "m".into(),
        context_window_tokens: 1,
        discovered: true,
    }];
    net_ui::apply_update(
        &mut s,
        NetUpdate::Refreshed {
            id: "ollama".into(),
            result: Ok(vec![b]),
        },
    );
    let c = &s.settings_ui.agents.models.cards["ollama"];
    assert_eq!(c.draft.discovered_models.len(), 1);
    assert!(c.status.as_deref().is_some_and(|m| m.contains('1')));
}

fn status(state: AuthState, verified: bool, message: Option<&str>) -> ClaudeAuthStatus {
    ClaudeAuthStatus {
        state,
        logged_in: state == AuthState::SignedIn,
        verified,
        auth_method: None,
        message: message.map(str::to_string),
        email: None,
    }
}

#[test]
fn sign_in_row_status_lines() {
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    let mut a = AuthUi {
        checking: true,
        ..Default::default()
    };
    let (line, _) = net_ui::status_line(&a, &t);
    assert!(!line.is_empty());
    a.checking = false;
    a.status = Some(Ok(status(AuthState::SignedIn, true, None)));
    assert_eq!(net_ui::status_line(&a, &t).1, t.c.status_running);
    a.status = Some(Ok(status(
        AuthState::SignedOut,
        false,
        Some("Error: Expired · please run /login"),
    )));
    let (line, c) = net_ui::status_line(&a, &t);
    assert_eq!(line, "Expired");
    assert_eq!(c, t.c.accent_error);
    // A running flow wins over the stored status.
    a.login = Login::Running { manual_url: None };
    assert_ne!(net_ui::status_line(&a, &t).0, "Expired");
}

#[test]
fn an_account_row_names_its_state_and_email() {
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    let mut a = AuthUi {
        checking: true,
        ..Default::default()
    };
    assert_eq!(net_ui::account_line(&a, &t).0, "Checking…");
    a.checking = false;
    let mut signed_in = status(AuthState::SignedIn, true, None);
    a.status = Some(Ok(signed_in.clone()));
    assert_eq!(net_ui::account_line(&a, &t).0, "Signed in");
    signed_in.email = Some("a@example.com".into());
    a.status = Some(Ok(signed_in));
    assert_eq!(net_ui::account_line(&a, &t).0, "Signed in as a@example.com");
    a.status = Some(Ok(status(AuthState::SignedOut, false, Some("x"))));
    assert_eq!(net_ui::account_line(&a, &t).0, "Not signed in");

    // The system row keeps reporting the chat failure it was asked to fix.
    a.failure = Some("Token expired".into());
    assert_eq!(
        net_ui::status_line(&a, &t).0,
        "Last chat authentication failure: Token expired"
    );
}

#[test]
fn login_events_drive_the_row() {
    let mut s = AppState::default();
    s.settings_ui
        .agents
        .net
        .auth
        .entry(String::new())
        .or_default()
        .login = Login::Running { manual_url: None };
    let ev = |e| NetUpdate::ClaudeLogin {
        account_id: None,
        event: e,
    };
    net_ui::apply_update(&mut s, ev(LoginEvent::ManualUrl("https://a".into())));
    // Only the first URL is kept.
    net_ui::apply_update(&mut s, ev(LoginEvent::ManualUrl("https://b".into())));
    assert_eq!(
        s.settings_ui.agents.net.auth[""].login,
        Login::Running {
            manual_url: Some("https://a".into())
        }
    );
    net_ui::apply_update(
        &mut s,
        ev(LoginEvent::Done(Err("Sign-in cancelled.".into()))),
    );
    assert_eq!(
        s.settings_ui.agents.net.auth[""].login,
        Login::Error("Sign-in cancelled.".into())
    );
}

#[test]
fn mcp_detect_selects_everything_and_save_closes() {
    let mut s = AppState::default();
    s.settings_ui.agents.net.mcp.detect = Some(("r1".into(), None));
    let srv = |n: &str| McpServer {
        name: n.into(),
        config: serde_json::json!({"command":"x"}),
        source: McpSource::ProjectMcpJson,
    };
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpCandidates {
            repo_id: "r1".into(),
            result: Ok(vec![srv("a"), srv("b")]),
        },
    );
    assert_eq!(s.settings_ui.agents.net.mcp.selected.len(), 2);
    // A stale reply for another repository is ignored.
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpCandidates {
            repo_id: "other".into(),
            result: Ok(vec![]),
        },
    );
    assert!(matches!(
        &s.settings_ui.agents.net.mcp.detect,
        Some((r, Some(Ok(l)))) if r == "r1" && l.len() == 2
    ));
    s.settings_ui.agents.net.mcp.saving = true;
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpSaved {
            repo_id: "r1".into(),
            rows: vec![],
        },
    );
    let m = &s.settings_ui.agents.net.mcp;
    assert!(!m.saving && m.detect.is_none());
    assert!(m.validating.contains("r1"));
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpStatus {
            repo_id: "r1".into(),
            snapshot: McpStatusSnapshot {
                repository_id: "r1".into(),
                servers: vec![],
            },
        },
    );
    assert!(s.settings_ui.agents.net.mcp.detect.is_none());
    assert!(s.settings_ui.agents.net.mcp.status.contains_key("r1"));
    assert!(!s.settings_ui.agents.net.mcp.validating.contains("r1"));
}

#[test]
fn chat_login_reports_the_worker_result_only_to_the_initiating_tab() {
    use crate::backend::settings::agents::auth::CliLogin;
    use crate::state::tests_support::{session, workspace};
    let mut s = AppState::default();
    s.workspaces.push(workspace("ws"));
    s.sessions
        .insert("ws".into(), vec![session("a", "ws"), session("b", "ws")]);
    s.active_session.insert("ws".into(), "b".into());
    let pending = net_ui::login_from_chat(&mut s, "a", "codex-subscription");
    assert_eq!(pending, crate::i18n::t("chat", "slash_login_codex_opened"));
    assert_eq!(s.settings_ui.agents.net.cli_login, Some(CliLogin::Codex));
    assert!(net_ui::login_from_chat(&mut s, "b", "codex").contains("already in progress"));
    net_ui::apply_update(
        &mut s,
        NetUpdate::CliLogin {
            which: CliLogin::Codex,
            result: Err("fixture offline".into()),
        },
    );
    assert!(s.transcripts["a"].local[0].text.contains("fixture offline"));
    assert!(!s.transcripts.contains_key("b"));
    super::accounts::loaded(&mut s, "ws", None);
    net_ui::login_from_chat(&mut s, "b", "anthropic");
    net_ui::apply_update(
        &mut s,
        NetUpdate::ClaudeLogin {
            account_id: Some("separate".into()),
            event: LoginEvent::Done(Err("wrong account".into())),
        },
    );
    assert!(!s.transcripts.contains_key("b"));
    net_ui::apply_update(
        &mut s,
        NetUpdate::ClaudeLogin {
            account_id: None,
            event: LoginEvent::Done(Err("fixture did not launch".into())),
        },
    );
    assert_eq!(s.transcripts["b"].local.len(), 1);
    assert!(
        s.transcripts["b"].local[0]
            .text
            .contains("fixture did not launch")
    );
}
#[test]
fn chat_login_fails_closed_and_uses_the_requesting_workspaces_account() {
    use crate::backend::{
        Command,
        settings::{
            SettingsCmd,
            agents::{Cmd, net::NetCmd},
        },
    };
    use crate::state::tests_support::{session, workspace};
    let mut s = AppState::default();
    s.workspaces.push(workspace("w"));
    s.sessions.insert("w".into(), vec![session("chat", "w")]);
    assert_eq!(
        net_ui::login_from_chat(&mut s, "chat", "anthropic"),
        crate::i18n::t("chat", "claude_account_lookup_failed")
    );
    assert!(
        !s.outbox
            .iter()
            .any(|cmd| matches!(cmd, Command::Settings(SettingsCmd::Agents(Cmd::Net(_)))))
    );
    super::accounts::loaded(&mut s, "w", Some("orion"));
    net_ui::login_from_chat(&mut s, "chat", "anthropic");
    assert!(
        matches!(s.outbox.last(),Some(Command::Settings(SettingsCmd::Agents(Cmd::Net(NetCmd::ClaudeLogin{workspace:Some(ws),account_id:Some(a)})))) if ws=="w"&&a=="orion")
    );
    for id in [None, Some("orion".to_owned())] {
        net_ui::apply_update(
            &mut s,
            NetUpdate::ClaudeLogin {
                account_id: id.clone(),
                event: LoginEvent::Done(Err("cancel".into())),
            },
        );
        assert_eq!(s.transcripts.contains_key("chat"), id.is_some());
    }
}
#[test]
fn mcp_status_and_errors_only_close_the_matching_project() {
    let mut s = AppState::default();
    let m = &mut s.settings_ui.agents.net.mcp;
    m.detect = Some(("r1".into(), None));
    m.saving = true;
    m.validating.insert("r1".into());
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpSaved {
            repo_id: "r2".into(),
            rows: vec![],
        },
    );
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpStatus {
            repo_id: "r2".into(),
            snapshot: McpStatusSnapshot {
                repository_id: "r2".into(),
                servers: vec![],
            },
        },
    );
    net_ui::apply_update(
        &mut s,
        NetUpdate::McpError {
            repo_id: "r2".into(),
            error: "other".into(),
        },
    );
    let m = &s.settings_ui.agents.net.mcp;
    assert!(m.saving && m.detect.is_some() && m.validating.contains("r1"));
    assert_eq!(m.errors["r2"], "other");
    assert!(!m.errors.contains_key("r1"));
}
