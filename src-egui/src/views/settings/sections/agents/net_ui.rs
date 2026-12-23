//! UI state and drawing for the Agents settings network actions
//! (`backend::settings::agents::net`): backend Test / Refresh busy state,
//! the Claude Code sign-in rows (`ClaudeCodeAuthSetting` and the per-account
//! rows), the CLI logins and the repository MCP Detect / Refresh flow
//! (`McpSelectionModal`, shared with Add Repository).

use std::collections::{HashMap, HashSet};

use claudette::mcp::McpServer;
use claudette::mcp_supervisor::{McpConnectionState, McpStatusSnapshot};

use crate::backend::settings::agents::ops::RepositoryMcpServer;
use egui::{Color32, Ui};

use super::backend_cards;
use super::kit::{self, s_t, send};
use crate::backend::ToastKind;
use crate::backend::settings::agents::Cmd;
use crate::backend::settings::agents::auth::{
    AuthState, ClaudeAuthStatus, CliLogin, LoginEvent, clean_error,
};
use crate::backend::settings::agents::net::{NetCmd, NetUpdate};
use crate::chat_state::sign_in::Provider;
use crate::i18n::tf;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::views::Cx;
use crate::views::settings::widgets;

/// One sign-in row (the system login is keyed `""`).
#[derive(Debug, Default)]
pub struct AuthUi {
    pub requested: bool,
    pub checking: bool,
    pub status: Option<Result<ClaudeAuthStatus, String>>,
    pub login: Login,
    pub code: String,
    /// The chat failure a sign-in was started for (`claudeAuthFailure`),
    /// shown on the system row until a sign-in goes through.
    pub failure: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Login {
    #[default]
    Idle,
    Running {
        manual_url: Option<String>,
    },
    Success,
    Error(String),
}

/// A repository's Detect: its candidates once detected.
pub type Detect = (String, Option<Result<Vec<McpServer>, String>>);

/// The repository MCP flow.
#[derive(Debug, Default)]
pub struct McpUi {
    /// Every repository's servers as last read, for the composer's `+` menu.
    pub rows: HashMap<String, Vec<RepositoryMcpServer>>,
    /// The repository whose Detect is open, and its candidates (`None`
    /// while detecting).
    pub detect: Option<Detect>,
    pub selected: HashSet<String>,
    pub saving: bool,
    pub validating: HashSet<String>,
    pub toggling: HashSet<(String, String)>,
    pub status: HashMap<String, McpStatusSnapshot>,
    pub errors: HashMap<String, String>,
}

#[derive(Debug, Default)]
pub struct NetUi {
    /// Cards with a Test / Refresh in flight.
    pub busy: HashSet<String>,
    pub cli_login: Option<CliLogin>,
    /// A /login result goes to the requesting chat even if focus changed.
    chat_login: Option<(String, Option<CliLogin>)>,
    /// The account of the last Claude sign-in a chat started.
    chat_account: Option<String>,
    cli_result: Option<(CliLogin, Result<(), String>)>,
    pub auth: HashMap<String, AuthUi>,
    pub mcp: McpUi,
}

fn net(s: &mut AppState, c: NetCmd) {
    send(s, Cmd::Net(c));
}

fn key(account_id: Option<&str>) -> String {
    account_id.unwrap_or_default().to_string()
}

pub fn card_busy(s: &AppState, id: &str) -> bool {
    let n = &s.settings_ui.agents.net;
    n.busy.contains(id) || n.cli_login.is_some()
}

fn start_card(
    s: &mut AppState,
    id: &str,
) -> Option<(
    Box<claudette::agent_backend::AgentBackendConfig>,
    Option<String>,
)> {
    let card = s.settings_ui.agents.models.cards.get_mut(id)?;
    card.error = None;
    let secret = Some(std::mem::take(&mut card.secret)).filter(|v| !v.is_empty());
    let draft = Box::new(card.draft.clone());
    s.settings_ui.agents.net.busy.insert(id.to_string());
    Some((draft, secret))
}

/// Test (`ModelSettings` `test`).
pub fn test(s: &mut AppState, id: &str) {
    if let Some((draft, secret)) = start_card(s, id) {
        net(s, NetCmd::TestBackend { draft, secret });
    }
}

/// `ApiEndpointAddForm`: a new endpoint with a key is saved, then tested
/// with that key (the result lands on its card).
pub fn test_new(
    s: &mut AppState,
    draft: claudette::agent_backend::AgentBackendConfig,
    key: String,
) {
    s.settings_ui.agents.net.busy.insert(draft.id.clone());
    net(
        s,
        NetCmd::TestBackend {
            draft: Box::new(draft),
            secret: Some(key),
        },
    );
}

/// Refresh models.
pub fn refresh(s: &mut AppState, id: &str) {
    if let Some((draft, secret)) = start_card(s, id) {
        net(s, NetCmd::RefreshBackend { draft, secret });
    }
}

pub fn cli_login(s: &mut AppState, which: CliLogin) {
    cli_login_in(s, which, None);
}

fn cli_login_in(s: &mut AppState, which: CliLogin, workspace: Option<String>) {
    if s.settings_ui.agents.net.cli_login.is_none() {
        s.settings_ui.agents.net.cli_login = Some(which);
        s.settings_ui.agents.net.cli_result = None;
        net(s, NetCmd::CliLogin { which, workspace });
    }
}

/// `/login` (`loginHandler`): start the sign-in for the chat's provider and
/// show its card. Settings shows the same state. Returns the chat's reply.
pub(crate) fn login_from_chat(s: &mut AppState, session: &str, provider: &str) -> String {
    let provider = Provider::of_backend(provider);
    if let Err(e) = begin_chat_login(s, session, provider) {
        return e;
    }
    s.settings_ui.agents.net.chat_login = Some((session.into(), provider.cli()));
    s.agents.sign_in.panel = Some((session.into(), provider));
    let label = match provider {
        Provider::Claude => "slash_login_claude_opened",
        Provider::Codex => "slash_login_codex_opened",
        Provider::Antigravity => "slash_login_antigravity_opened",
    };
    crate::i18n::t("chat", label).into()
}

/// The failure card's Sign in button.
pub(crate) fn login_from_card(s: &mut AppState, session: &str, provider: Provider, card: String) {
    let failure = (provider == Provider::Claude)
        .then(|| s.transcripts.get(session))
        .flatten()
        .and_then(|t| t.messages.iter().find(|m| m.id == card))
        .map(|m| m.content.clone());
    if let Some(failure) = failure {
        let auth = &mut s.settings_ui.agents.net.auth;
        auth.entry(key(None)).or_default().failure = Some(failure);
    }
    match begin_chat_login(s, session, provider) {
        Ok(account) => s.agents.sign_in.started = Some((card, provider, account)),
        Err(e) => s.toasts.push(ToastKind::Error, e),
    }
}

/// Returns the Claude account it signs in, which is the workspace's own.
fn begin_chat_login(
    s: &mut AppState,
    session: &str,
    provider: Provider,
) -> Result<Option<String>, String> {
    let which = provider.cli();
    let mut account_id = None;
    let mut workspace = None;
    if which.is_none() {
        let error = crate::i18n::t("chat", "claude_account_lookup_failed");
        let Some(ws) = s.workspace_of_session(session).map(|w| w.id.clone()) else {
            return Err(error.into());
        };
        let cache = &mut s.settings_ui.agents.accounts;
        if cache.switching(&ws) {
            return Err(error.into());
        }
        let Some(selection) = cache.get(&ws) else {
            cache.retry(&ws);
            super::accounts::request(s, &ws, None);
            return Err(error.into());
        };
        account_id = selection.effective_id.clone();
        workspace = Some(ws);
    }
    if s.settings_ui.agents.net.signing_in() {
        return Err(tf(
            "chat",
            "slash_login_failed",
            &[("error", &"A sign-in flow is already in progress.")],
        ));
    }
    if let Some(cli) = which {
        let asking = s.workspace_of_session(session).map(|w| w.id.clone());
        cli_login_in(s, cli, asking);
    } else {
        let state = &mut s.settings_ui.agents.net;
        state.chat_account = account_id.clone();
        let a = state.auth.entry(key(account_id.as_deref())).or_default();
        a.login = Login::Running { manual_url: None };
        a.code.clear();
        net(
            s,
            NetCmd::ClaudeLogin {
                account_id: account_id.clone(),
                workspace,
            },
        );
    }
    Ok(account_id)
}

/// The card's Cancel. The CLIs have no cancel: their sign-in is let go, and
/// can be started again.
/// The usage panel's Claude card: sign in the default account in place.
pub(crate) fn login_default(s: &mut AppState) {
    if s.settings_ui.agents.net.signing_in() {
        return;
    }
    let a = s.settings_ui.agents.net.auth.entry(key(None)).or_default();
    a.login = Login::Running { manual_url: None };
    a.code.clear();
    net(
        s,
        NetCmd::ClaudeLogin {
            account_id: None,
            workspace: None,
        },
    );
}

/// The card's Cancel. The CLIs have no cancel here either.
pub(crate) fn cancel_default(s: &mut AppState) {
    net(s, NetCmd::ClaudeCancel);
}

pub(crate) fn cancel_from_chat(s: &mut AppState, provider: Provider) {
    s.agents.sign_in.panel = None;
    if provider.cli().is_some() {
        s.settings_ui.agents.net.cli_login = None;
        s.settings_ui.agents.net.chat_login = None;
        s.agents.sign_in.started = None;
    } else {
        net(s, NetCmd::ClaudeCancel);
    }
}

pub(crate) fn submit_code(s: &mut AppState, code: String) {
    net(s, NetCmd::ClaudeSubmitCode(code));
}

impl NetUi {
    fn signing_in(&self) -> bool {
        self.cli_login.is_some()
            || self
                .auth
                .values()
                .any(|a| matches!(a.login, Login::Running { .. }))
    }

    /// The state of a chat's sign-in.
    pub(crate) fn login(&self, provider: Provider, account: Option<&str>) -> Login {
        let Some(cli) = provider.cli() else {
            return self
                .auth
                .get(&key(account))
                .map_or(Login::Idle, |a| a.login.clone());
        };
        if self.cli_login == Some(cli) {
            return Login::Running { manual_url: None };
        }
        match &self.cli_result {
            Some((which, Err(e))) if *which == cli => Login::Error(e.clone()),
            Some((which, Ok(()))) if *which == cli => Login::Success,
            _ => Login::Idle,
        }
    }

    pub(crate) fn chat_account(&self) -> Option<&str> {
        self.chat_account.as_deref()
    }
}

fn finish_chat_login(s: &mut AppState, which: Option<CliLogin>, error: Option<&str>) {
    let Some((session, _)) = s
        .settings_ui
        .agents
        .net
        .chat_login
        .take_if(|(_, cli)| *cli == which)
    else {
        return;
    };
    let text = match error {
        Some(e) => tf("chat", "slash_login_failed", &[("error", &clean_error(e))]),
        None => s_t("auth_success").into(),
    };
    crate::state_send::slash::apply(
        s,
        crate::backend::chat_ops::slash::Outcome::Message { session, text },
    );
}

fn count_models(b: &claudette::agent_backend::AgentBackendConfig) -> usize {
    b.discovered_models.len() + b.manual_models.len()
}

pub fn apply_update(s: &mut AppState, u: NetUpdate) {
    match u {
        NetUpdate::Tested { id, result } => {
            s.settings_ui.agents.net.busy.remove(&id);
            let m = &mut s.settings_ui.agents.models;
            m.endpoints.tested(
                &id,
                match &result {
                    Ok((status, _)) if status.ok => Ok(()),
                    Ok((status, _)) => Err(status.message.as_str()),
                    Err(e) => Err(e.as_str()),
                },
            );
            match result {
                Ok((status, list)) => {
                    if let Some(list) = list {
                        backend_cards::sync_cards(&mut m.cards, &list, None);
                        if let Some(l) = m.list.as_mut() {
                            l.backends = list;
                        }
                    }
                    if let Some(c) = m.cards.get_mut(&id) {
                        if status.ok {
                            c.status = Some(status.message);
                            c.error = None;
                        } else {
                            c.status = None;
                            c.error = Some(status.message);
                        }
                    }
                }
                Err(e) => {
                    if let Some(c) = m.cards.get_mut(&id) {
                        c.error = Some(e);
                    }
                }
            }
        }
        NetUpdate::Refreshed { id, result } => {
            s.settings_ui.agents.net.busy.remove(&id);
            let m = &mut s.settings_ui.agents.models;
            match result {
                Ok(list) => {
                    let count = list.iter().find(|b| b.id == id).map_or(0, count_models);
                    backend_cards::sync_cards(&mut m.cards, &list, None);
                    if let Some(l) = m.list.as_mut() {
                        l.backends = list;
                    }
                    if let Some(c) = m.cards.get_mut(&id) {
                        c.error = None;
                        c.status = Some(tf(
                            "settings",
                            "models_backend_status_refreshed",
                            &[("count", &count)],
                        ));
                    }
                }
                Err(e) => {
                    if let Some(c) = m.cards.get_mut(&id) {
                        c.error = Some(e);
                    }
                }
            }
        }
        NetUpdate::CliLogin { which, result } => {
            finish_chat_login(s, Some(which), result.as_ref().err().map(String::as_str));
            s.settings_ui.agents.net.cli_login = None;
            s.settings_ui.agents.net.cli_result = Some((which, result.clone()));
            if result.is_ok() {
                s.agents.sign_in.succeeded(Some(which), None);
            }
            let label = match which {
                CliLogin::Codex => "Codex",
                CliLogin::Antigravity => "Antigravity",
            };
            match result {
                Ok(()) => s
                    .toasts
                    .push(ToastKind::Success, format!("{label} sign-in complete")),
                Err(e) => s.toasts.push(ToastKind::Error, e),
            }
        }
        NetUpdate::ClaudeStatus { account_id, result } => {
            if result
                .as_ref()
                .is_ok_and(|st| st.verified && st.state == AuthState::SignedIn)
            {
                s.agents.sign_in.succeeded(None, account_id.as_deref());
                if let Some(a) = s
                    .settings_ui
                    .agents
                    .net
                    .auth
                    .get_mut(&key(account_id.as_deref()))
                {
                    a.failure = None;
                }
            }
            let a = s
                .settings_ui
                .agents
                .net
                .auth
                .entry(key(account_id.as_deref()))
                .or_default();
            a.checking = false;
            a.status = Some(result);
        }
        NetUpdate::ClaudeLogin { account_id, event } => {
            if account_id == s.settings_ui.agents.net.chat_account
                && let LoginEvent::Done(result) = &event
            {
                finish_chat_login(s, None, result.as_ref().err().map(String::as_str));
            }
            // A sign-in from the usage panel reads the limits again.
            if s.usage.open && matches!(&event, LoginEvent::Done(Ok(_))) {
                s.send(crate::backend::Command::LoadUsage { force: true });
            }
            let a = s
                .settings_ui
                .agents
                .net
                .auth
                .entry(key(account_id.as_deref()))
                .or_default();
            match event {
                LoginEvent::ManualUrl(url) => {
                    if matches!(a.login, Login::Running { manual_url: None }) {
                        a.login = Login::Running {
                            manual_url: Some(url),
                        };
                    }
                }
                LoginEvent::Done(Ok(_)) => {
                    a.login = Login::Success;
                    a.failure = None;
                }
                LoginEvent::Done(Err(e)) => a.login = Login::Error(e),
            }
        }
        NetUpdate::McpCandidates { repo_id, result } => {
            let m = &mut s.settings_ui.agents.net.mcp;
            if m.detect.as_ref().is_some_and(|(r, _)| *r == repo_id) {
                if let Ok(list) = &result {
                    m.selected = list.iter().map(|c| c.name.clone()).collect();
                }
                m.detect = Some((repo_id, Some(result)));
            }
        }
        NetUpdate::McpRows { repo_id, rows } => {
            let m = &mut s.settings_ui.agents.net.mcp;
            m.rows.insert(repo_id, rows);
        }
        NetUpdate::McpSaved { repo_id, rows } => {
            let agents = &mut s.settings_ui.agents;
            let m = &mut agents.net.mcp;
            m.rows.insert(repo_id.clone(), rows.clone());
            if let Some((id, data)) = &mut agents.repo.data
                && id == &repo_id
            {
                data.mcps = rows;
            }
            m.status.remove(&repo_id);
            m.validating.insert(repo_id.clone());
            if m.saving && m.detect.as_ref().is_some_and(|(id, _)| id == &repo_id) {
                m.saving = false;
                m.detect = None;
            }
        }
        NetUpdate::McpStatus { repo_id, snapshot } => {
            let m = &mut s.settings_ui.agents.net.mcp;
            m.validating.remove(&repo_id);
            m.status.insert(repo_id, snapshot);
        }
        NetUpdate::McpToggled {
            repo_id,
            name,
            result,
        } => {
            let agents = &mut s.settings_ui.agents;
            let m = &mut agents.net.mcp;
            m.toggling.remove(&(repo_id.clone(), name.clone()));
            match result {
                Ok((enabled, snapshot, warning)) => {
                    let known = m.rows.get_mut(&repo_id).into_iter().flatten();
                    for row in known.filter(|r| r.name == name) {
                        row.enabled = enabled;
                    }
                    if let Some((id, data)) = &mut agents.repo.data
                        && id == &repo_id
                        && let Some(row) = data.mcps.iter_mut().find(|r| r.name == name)
                    {
                        row.enabled = enabled;
                    }
                    if let Some(snap) = snapshot {
                        m.status.insert(repo_id.clone(), snap);
                    }
                    if let Some(warning) = warning {
                        m.errors.insert(
                            repo_id,
                            format!("Saved in Claudette. Could not update Claude Code settings. {warning}"),
                        );
                    }
                }
                Err(error) => {
                    m.errors.insert(repo_id, error);
                }
            }
        }
        NetUpdate::McpError { repo_id, error } => {
            let m = &mut s.settings_ui.agents.net.mcp;
            m.validating.remove(&repo_id);
            if m.detect.as_ref().is_some_and(|(id, _)| id == &repo_id) {
                m.saving = false;
            }
            m.errors.insert(repo_id, error);
        }
    }
}

// ---- Claude Code sign-in ----

fn ensure_status(s: &mut AppState, account_id: Option<&str>) {
    let a = s
        .settings_ui
        .agents
        .net
        .auth
        .entry(key(account_id))
        .or_default();
    if !a.requested {
        a.requested = true;
        a.checking = true;
        net(
            s,
            NetCmd::ClaudeStatus {
                account_id: account_id.map(str::to_string),
                validate: false,
            },
        );
    }
}

/// Re-check every row next time it is drawn (the section remounted).
pub fn remount(n: &mut NetUi) {
    for a in n.auth.values_mut() {
        a.requested = false;
    }
}

/// The status line (`renderStatus`): text and color.
pub fn status_line(a: &AuthUi, t_: &ThemeTokens) -> (String, Color32) {
    let ok = t_.c.status_running;
    let err = t_.c.accent_error;
    let muted = t_.c.text_muted;
    match &a.login {
        Login::Running { .. } => return (s_t("auth_signing_in_hint").to_string(), muted),
        Login::Success => return (s_t("auth_success").to_string(), ok),
        Login::Error(e) => return (clean_error(e), err),
        Login::Idle => {}
    }
    if let Some(failure) = &a.failure {
        let lead = s_t("auth_status_last_failure");
        return (format!("{lead} {}", clean_error(failure)), err);
    }
    if a.checking {
        return (s_t("auth_status_checking").to_string(), muted);
    }
    match &a.status {
        None => (s_t("auth_status_checking").to_string(), muted),
        Some(Err(e)) => (clean_error(e), err),
        Some(Ok(st)) => match st.state {
            AuthState::SignedIn if st.verified => (s_t("auth_status_verified").to_string(), ok),
            AuthState::SignedIn => (s_t("auth_status_signed_in").to_string(), ok),
            AuthState::SignedOut => (
                st.message
                    .as_deref()
                    .map(clean_error)
                    .unwrap_or_else(|| s_t("auth_status_signed_out").to_string()),
                err,
            ),
            AuthState::Unknown => (
                st.message
                    .as_deref()
                    .map(clean_error)
                    .unwrap_or_else(|| s_t("auth_status_unknown").to_string()),
                muted,
            ),
        },
    }
}

/// An added account's status line (`ClaudeAccountRow`'s `renderStatus`).
pub fn account_line(a: &AuthUi, t_: &ThemeTokens) -> (String, Color32) {
    let err = t_.c.accent_error;
    let muted = t_.c.text_muted;
    match &a.login {
        Login::Running { .. } => return (s_t("auth_signing_in_hint").to_string(), muted),
        Login::Error(e) => return (clean_error(e), err),
        Login::Idle | Login::Success => {}
    }
    match &a.status {
        Some(_) if a.checking => (s_t("claude_accounts_checking").to_string(), muted),
        None => (s_t("claude_accounts_checking").to_string(), muted),
        Some(Err(e)) => (clean_error(e), err),
        Some(Ok(st)) if st.state == AuthState::SignedIn => {
            let line = match &st.email {
                Some(email) => tf(
                    "settings",
                    "claude_accounts_signed_in_as",
                    &[("email", email)],
                ),
                None => s_t("claude_accounts_signed_in").to_string(),
            };
            (line, t_.c.status_running)
        }
        Some(Ok(_)) => (s_t("claude_accounts_signed_out").to_string(), muted),
    }
}

/// The status text, the manual URL link and the code form.
pub fn auth_status(ui: &mut Ui, s: &mut AppState, cx: &Cx, account_id: Option<&str>) {
    let t_ = cx.t;
    ensure_status(s, account_id);
    let a = s
        .settings_ui
        .agents
        .net
        .auth
        .entry(key(account_id))
        .or_default();
    let (line, color) = if account_id.is_some() {
        account_line(a, t_)
    } else {
        status_line(a, t_)
    };
    ui.add_space(6.0);
    kit::text(ui, &line, 12.0, crate::theme::fonts::Weight::Regular, color);
    let Login::Running {
        manual_url: Some(url),
    } = a.login.clone()
    else {
        return;
    };
    if ui
        .link(s_t("auth_manual_url"))
        .on_hover_text(&url)
        .clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
    }
    let mut submit = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let id = egui::Id::unique(("claude-auth-code", key(account_id)));
        let r = widgets::text_field(
            ui,
            t_,
            id,
            &mut a.code,
            s_t("auth_code_placeholder"),
            widgets::INPUT_MIN_W,
        );
        let ok = !a.code.trim().is_empty();
        submit = ok
            && (kit::button(ui, t_, s_t("auth_submit_code"), ok).clicked()
                || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))));
    });
    if submit {
        let code = std::mem::take(&mut a.code);
        net(s, NetCmd::ClaudeSubmitCode(code));
    }
}

/// Verify sign-in / Sign in (Re-authenticate), or Cancel while running.
/// `rtl`: the row lays out right to left, so Sign in is drawn first.
pub fn auth_buttons(ui: &mut Ui, s: &mut AppState, cx: &Cx, account_id: Option<&str>, rtl: bool) {
    let t_ = cx.t;
    let a = s
        .settings_ui
        .agents
        .net
        .auth
        .entry(key(account_id))
        .or_default();
    let running = matches!(a.login, Login::Running { .. });
    let checking = a.checking;
    let signed_in = matches!(&a.status, Some(Ok(st)) if st.state == AuthState::SignedIn);
    if running {
        if kit::button(ui, t_, s_t("auth_cancel"), true).clicked() {
            net(s, NetCmd::ClaudeCancel);
        }
        return;
    }
    let sign_label = if signed_in {
        s_t("auth_reauthenticate")
    } else {
        s_t("auth_sign_in")
    };
    let any_running = s
        .settings_ui
        .agents
        .net
        .auth
        .values()
        .any(|a| matches!(a.login, Login::Running { .. }));
    let mut sign = false;
    let mut verify = false;
    for first in [rtl, !rtl] {
        if first {
            sign = kit::icon_btn(ui, t_, Some("sign-in"), sign_label, !any_running).clicked();
        } else {
            verify = kit::icon_btn(ui, t_, Some("refresh"), "", !checking)
                .on_hover_text(s_t("auth_refresh_status"))
                .clicked();
        }
    }
    let account = account_id.map(str::to_string);
    let a = s
        .settings_ui
        .agents
        .net
        .auth
        .entry(key(account_id))
        .or_default();
    if sign {
        a.login = Login::Running { manual_url: None };
        a.code.clear();
        net(
            s,
            NetCmd::ClaudeLogin {
                account_id: account,
                workspace: None,
            },
        );
    } else if verify {
        a.checking = true;
        a.login = Login::Idle;
        net(
            s,
            NetCmd::ClaudeStatus {
                account_id: account,
                validate: true,
            },
        );
    }
}

// ---- Repository MCP servers ----

/// The status dot color and hover text for a saved server.
pub fn mcp_dot(
    s: &AppState,
    t_: &ThemeTokens,
    repo_id: &str,
    name: &str,
) -> (Color32, String, Option<String>) {
    let st = s
        .settings_ui
        .agents
        .net
        .mcp
        .status
        .get(repo_id)
        .and_then(|snap| snap.servers.iter().find(|v| v.name == name));
    match st {
        None => (t_.c.status_idle, "pending".into(), None),
        Some(v) => {
            let (c, label) = match v.state {
                McpConnectionState::Connected => (t_.c.status_running, "connected"),
                McpConnectionState::Failed => (t_.c.status_stopped, "failed"),
                McpConnectionState::Disabled => (t_.c.text_faint, "disabled"),
                McpConnectionState::Pending => (t_.c.status_idle, "pending"),
            };
            (c, label.into(), v.last_error.clone())
        }
    }
}

/// Turn a repository's server on or off (`setMcpServerEnabled`).
pub fn toggle(s: &mut AppState, repo_id: &str, server_id: String, name: String, enabled: bool) {
    let m = &mut s.settings_ui.agents.net.mcp;
    m.errors.remove(repo_id);
    if !m.toggling.insert((repo_id.into(), name.clone())) {
        return;
    }
    send(
        s,
        Cmd::SetMcpEnabled {
            repo_id: repo_id.into(),
            server_id,
            name,
            enabled,
        },
    );
}

pub fn reconnect(s: &mut AppState, repo_id: &str, name: &str) {
    let m = &mut s.settings_ui.agents.net.mcp;
    if !m.validating.insert(repo_id.into()) {
        return;
    }
    m.errors.remove(repo_id);
    net(
        s,
        NetCmd::ReconnectMcp {
            repo_id: repo_id.into(),
            name: name.into(),
        },
    );
}

/// Re-detection is a choice. Refresh only validates the existing selection.
pub fn mcp_actions(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str, has_servers: bool) {
    let t_ = cx.t;
    let m = &s.settings_ui.agents.net.mcp;
    let busy = m.validating.contains(repo_id) || m.toggling.iter().any(|(id, _)| id == repo_id);
    let detecting = m.detect.as_ref().is_some_and(|(r, _)| r == repo_id);
    use crate::views::settings::sections::workspace::kit::icon_btn;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
        if icon_btn(
            ui,
            t_,
            s_t("repo_mcp_detect"),
            None,
            !detecting && !busy,
            None,
        )
        .clicked()
        {
            let m = &mut s.settings_ui.agents.net.mcp;
            m.detect = Some((repo_id.into(), None));
            m.errors.remove(repo_id);
            net(s, NetCmd::DetectMcps(repo_id.into()));
        }
        if has_servers
            && icon_btn(
                ui,
                t_,
                s_t("repo_mcp_refresh"),
                None,
                !detecting && !busy,
                None,
            )
            .clicked()
        {
            let m = &mut s.settings_ui.agents.net.mcp;
            m.validating.insert(repo_id.into());
            m.errors.remove(repo_id);
            net(s, NetCmd::ValidateMcps(repo_id.into()));
        }
    });
    if let Some(e) = s.settings_ui.agents.net.mcp.errors.get(repo_id) {
        kit::error(ui, t_, e);
    }
}

pub(crate) fn mcp_selection(ctx: &egui::Context, t_: &ThemeTokens, s: &mut AppState) {
    use crate::views::repo_dialogs::servers::{Choice, Choices, picker};
    let m = &mut s.settings_ui.agents.net.mcp;
    let Some((repo, result)) = &m.detect else {
        return;
    };
    if s.settings_ui.section.strip_prefix("repo:") != Some(repo) {
        if !m.saving {
            m.detect = None
        }
        return;
    }
    let (servers, error) = match result {
        Some(Ok(list)) => (list.as_slice(), m.errors.get(repo).map(String::as_str)),
        Some(Err(e)) => ([].as_slice(), Some(e.as_str())),
        None => ([].as_slice(), None),
    };
    match picker(
        ctx,
        t_,
        Choices {
            servers,
            checked: &|name| m.selected.contains(name),
            saving: m.saving,
            error,
            loading: result.is_none(),
        },
    ) {
        Some(Choice::Toggle(name)) => {
            let was_selected = m.selected.remove(&name);
            if !was_selected {
                m.selected.insert(name);
            }
        }
        Some(Choice::Save) => {
            m.saving = true;
            m.errors.remove(repo);
            let repo_id = repo.to_owned();
            let servers = servers
                .iter()
                .filter(|server| m.selected.contains(&server.name))
                .cloned()
                .collect();
            net(s, NetCmd::SaveMcps { repo_id, servers });
        }
        Some(Choice::Close) => m.detect = None,
        None => {}
    }
}
