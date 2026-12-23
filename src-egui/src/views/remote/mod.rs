//! The Share this machine and Remote dialogs (share, add remote, pair remote, the sidebar's Nearby and
//! remote sections) and the TOFU certificate confirmation. Backend:
//! `backend::remote`. A connected machine's rows are in `remote_state`.

mod machines;
pub mod qr;
mod retry;
mod share;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use crate::backend::remote::{
    Discovered, HostStatus, RemoteCmd, RemoteUpdate, SavedRemote, parse_connection_string,
};
use crate::backend::{Command, ToastKind};
use crate::i18n::{t as tr, tf};
use crate::remote_state;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;

pub(crate) use machines::is_own;

/// Nearby: the pairing-token prompt for a discovered server.
#[derive(Debug, Clone, Default)]
pub struct PairPrompt {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub advertised: String,
    pub token: String,
    /// The field still has to take the keyboard.
    pub just_opened: bool,
    /// The token was sent and the machine has not answered.
    pub busy: bool,
    /// Why the last attempt failed; the dialog and token stay.
    pub error: Option<String>,
}

/// First contact: the certificate the user must trust before pairing.
#[derive(Debug, Clone, PartialEq)]
pub struct TrustPrompt {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub fingerprint: String,
    pub matches_advertised: bool,
}

#[derive(Debug, Default)]
pub struct RemoteUi {
    pub share_open: bool,
    pub remote_open: bool,
    pub host: HostStatus,
    pub host_busy: bool,
    pub host_error: Option<String>,
    pub saved: Vec<SavedRemote>,
    pub discovered: Vec<Discovered>,
    pub active: HashSet<String>,
    pub connecting: HashSet<String>,
    reconnects: retry::Reconnects,
    /// Add by connection string.
    pub conn_input: String,
    focus_connection: bool,
    pub adding: bool,
    pub error: Option<String>,
    pub pair: Option<PairPrompt>,
    pub trust: Option<TrustPrompt>,
    /// Why the last connect from the sidebar failed.
    pub connect_error: Option<String>,
    /// Dropped links that will be announced when they return.
    lost: HashSet<String>,
    /// The connection string the QR matrix was built for.
    pub qr: Option<(String, qr::Matrix)>,
    /// Auto-connect ran for this launch.
    pub auto_started: bool,
    /// Last share-status poll while the Share dialog is open.
    pub host_polled: Option<std::time::Instant>,
}

impl RemoteUi {
    /// A background reconnect is pending; the user can cancel it.
    pub fn reconnecting(&self, id: &str) -> bool {
        self.reconnects.pending(id)
    }
}

#[derive(Debug, Clone)]
pub enum RemoteAction {
    OpenShare,
    OpenRemote,
    Close,
    StartSharing,
    StopSharing,
    /// Ask before Reset pairing (it disconnects every paired device).
    ConfirmReset,
    ResetPairing,
    RefreshHost,
    /// Add by connection string (`claudette://host:port/token`).
    SubmitConnectionString,
    OpenPair(Discovered),
    SubmitPair,
    CancelPair,
    Trust,
    CancelTrust,
    Connect(String),
    Disconnect(String),
    Remove(String),
    SetAutoConnect(String, bool),
    /// The sidebar's `+` on a paired repository.
    CreateWorkspace(String),
    ArchiveWorkspace(String),
}

fn cmd(s: &mut AppState, c: RemoteCmd) {
    s.send(Command::Remote(c));
}

pub fn apply(s: &mut AppState, a: RemoteAction) {
    let r = &mut s.remote;
    match a {
        RemoteAction::OpenShare => {
            r.share_open = true;
            r.host_error = None;
            // `ShareButton` starts the server before it opens the dialog.
            if r.host.running || r.host_busy {
                cmd(s, RemoteCmd::HostStatus);
            } else {
                apply(s, RemoteAction::StartSharing);
            }
        }
        RemoteAction::OpenRemote => {
            r.remote_open = true;
            r.focus_connection = true;
            r.error = None;
            cmd(s, RemoteCmd::Refresh);
        }
        RemoteAction::Close => {
            r.share_open = false;
            r.remote_open = false;
            r.conn_input.clear();
            r.trust = None;
            r.pair = None;
        }
        RemoteAction::StartSharing => {
            r.host_busy = true;
            r.host_error = None;
            cmd(s, RemoteCmd::HostStart);
        }
        RemoteAction::StopSharing => {
            r.host_busy = true;
            r.share_open = false;
            cmd(s, RemoteCmd::HostStop);
        }
        RemoteAction::ConfirmReset => {
            use crate::i18n::t as tr;
            s.confirm = Some(crate::ui::modal::Confirm {
                title: tr("modals", "share_reset").to_string(),
                body: tr("modals", "share_reset_hint").to_string(),
                confirm: tr("modals", "share_reset").to_string(),
                danger: true,
                action: Action::Remote(RemoteAction::ResetPairing),
            });
        }
        RemoteAction::ResetPairing => {
            r.host_busy = true;
            cmd(s, RemoteCmd::HostResetPairing);
        }
        RemoteAction::RefreshHost => cmd(s, RemoteCmd::HostStatus),
        RemoteAction::SubmitConnectionString => match parse_connection_string(&r.conn_input) {
            Ok(c) => {
                r.adding = true;
                r.error = None;
                cmd(
                    s,
                    RemoteCmd::Probe {
                        host: c.host,
                        port: c.port,
                        token: c.token,
                        advertised: None,
                    },
                );
            }
            Err(e) => r.error = Some(e),
        },
        RemoteAction::OpenPair(d) => {
            r.pair = Some(PairPrompt {
                name: d.name,
                host: d.host,
                port: d.port,
                advertised: d.cert_fingerprint_prefix,
                token: String::new(),
                just_opened: true,
                busy: false,
                error: None,
            });
        }
        RemoteAction::SubmitPair => {
            if let Some(p) = r.pair.as_mut().filter(|p| !p.busy) {
                p.busy = true;
                p.error = None;
                let p = p.clone();
                // A pasted connection string works here too.
                let token = parse_connection_string(&p.token)
                    .map(|c| c.token)
                    .unwrap_or_else(|_| p.token.trim().to_string());
                r.adding = true;
                r.error = None;
                cmd(
                    s,
                    RemoteCmd::Probe {
                        host: p.host,
                        port: p.port,
                        token,
                        advertised: Some(p.advertised).filter(|fp| !fp.is_empty()),
                    },
                );
            }
        }
        RemoteAction::CancelPair => r.pair = None,
        RemoteAction::Trust => {
            if let Some(t) = r.trust.take() {
                r.adding = true;
                cmd(
                    s,
                    RemoteCmd::Pair {
                        host: t.host,
                        port: t.port,
                        token: t.token,
                        fingerprint: t.fingerprint,
                    },
                );
            }
        }
        RemoteAction::CancelTrust => {
            r.trust = None;
            r.adding = false;
            if let Some(p) = r.pair.as_mut() {
                p.busy = false;
            }
        }
        RemoteAction::Connect(id) => {
            if !r.connecting.insert(id.clone()) {
                return;
            }
            r.reconnects.stop(&id, false);
            r.error = None;
            r.connect_error = None;
            cmd(s, RemoteCmd::Connect { id });
        }
        RemoteAction::Disconnect(id) => {
            r.lost.remove(&id);
            r.reconnects.stop(&id, r.connecting.contains(&id));
            remember_auto_connect(s, &id, false);
            cmd(s, RemoteCmd::Disconnect { id });
        }
        RemoteAction::Remove(id) => {
            r.lost.remove(&id);
            r.reconnects.stop(&id, r.connecting.contains(&id));
            cmd(s, RemoteCmd::Remove { id });
        }
        RemoteAction::SetAutoConnect(id, on) => {
            if !on && r.reconnects.pending(&id) {
                r.reconnects.stop(&id, r.connecting.contains(&id));
            }
            if let Some(c) = r.saved.iter_mut().find(|c| c.id == id) {
                c.auto_connect = on;
            }
            cmd(s, RemoteCmd::SetAutoConnect { id, on });
        }
        RemoteAction::CreateWorkspace(repo) => remote_state::create_workspace(s, &repo),
        RemoteAction::ArchiveWorkspace(ws) => remote_state::archive(s, &ws),
    }
}

fn remember_auto_connect(s: &mut AppState, id: &str, on: bool) {
    if s.remote
        .saved
        .iter()
        .any(|c| c.id == id && c.auto_connect != on)
    {
        apply(s, RemoteAction::SetAutoConnect(id.to_owned(), on));
    }
}

fn name_of(s: &AppState, id: &str) -> String {
    s.remote
        .saved
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| id.to_string())
}

pub fn apply_update(s: &mut AppState, u: RemoteUpdate) {
    match u {
        RemoteUpdate::Saved(list) => s.remote.saved = list,
        RemoteUpdate::AutoConnect(ids) => {
            for id in ids {
                if !s.remote.connecting.contains(&id) {
                    s.remote.reconnects.schedule(&id);
                }
            }
        }
        RemoteUpdate::Discovered(list) => s.remote.discovered = list,
        RemoteUpdate::Active(ids) => s.remote.active = ids.into_iter().collect(),
        RemoteUpdate::Host(h) => {
            if s.remote.host.connection_string != h.connection_string {
                s.remote.qr = None;
            }
            s.remote.host = h;
            s.remote.host_busy = false;
        }
        RemoteUpdate::HostError(e) => {
            s.remote.host_busy = false;
            s.remote.host_error = Some(e);
        }
        RemoteUpdate::ConfirmTrust {
            host,
            port,
            token,
            fingerprint,
            matches_advertised,
        } => {
            s.remote.adding = false;
            s.remote.trust = Some(TrustPrompt {
                host,
                port,
                token,
                fingerprint,
                matches_advertised,
            });
        }
        RemoteUpdate::Connected {
            id,
            name,
            initial_data,
        } => {
            let r = &mut s.remote;
            let requested = r.connecting.remove(&id);
            if !requested {
                // Pairing worked: both dialogs close (`closeModal`).
                if std::mem::take(&mut r.adding) {
                    r.remote_open = false;
                    r.pair = None;
                }
                r.conn_input.clear();
            }
            let automatic = r.reconnects.pending(&id);
            if !r.reconnects.accept(&id) {
                cmd(s, RemoteCmd::Disconnect { id });
                return;
            }
            r.active.insert(id.clone());
            r.connect_error = None;
            let returned = r.lost.remove(&id);
            if let Some(c) = r.saved.iter_mut().find(|c| c.id == id) {
                c.name = name.clone();
            }
            if requested && !automatic {
                remember_auto_connect(s, &id, true);
            }
            if returned {
                s.toasts.push(
                    ToastKind::Success,
                    tf("sidebar", "remote_reconnected", &[("name", &name)]),
                );
            }
            remote_state::connected(s, &id, &initial_data);
        }
        RemoteUpdate::Failed { id, error } => {
            let r = &mut s.remote;
            let mut background = false;
            if let Some(id) = &id {
                let requested = r.connecting.remove(id);
                background = r.reconnects.pending(id);
                if r.reconnects.failed(id, &error) {
                    return;
                }
                if !requested {
                    r.adding = false;
                }
            } else {
                r.adding = false;
                // A Nearby pairing reports its failure where the token is.
                if let Some(p) = r.pair.as_mut().filter(|p| p.busy) {
                    p.busy = false;
                    p.error = Some(error);
                    return;
                }
            }
            let saved = id
                .as_ref()
                .and_then(|id| r.saved.iter().find(|c| &c.id == id))
                .cloned();
            let Some(saved) = saved else {
                if r.remote_open {
                    r.error = Some(error);
                } else {
                    s.toasts.push(ToastKind::Error, error);
                }
                return;
            };
            let name = [("name", &saved.name as &dyn std::fmt::Display)];
            let repair = if is_certificate_mismatch(&error) {
                Some(tf("sidebar", "remote_certificate_changed", &name))
            } else if error.contains("Authentication failed") || error.contains("need to re-pair") {
                Some(tf("sidebar", "remote_needs_repair", &name))
            } else {
                None
            };
            if background {
                s.toasts.push(ToastKind::Error, repair.unwrap_or(error));
                return;
            }
            // Pairing again with the machine's token updates this entry.
            if repair.is_some() {
                r.pair = Some(PairPrompt {
                    name: saved.name,
                    host: saved.host,
                    port: saved.port,
                    just_opened: true,
                    ..Default::default()
                });
            }
            r.connect_error = Some(repair.unwrap_or(error));
        }
        RemoteUpdate::Disconnected { id, lost } => {
            s.remote.active.remove(&id);
            remote_state::disconnected(s, &id);
            if lost {
                s.remote.lost.insert(id.clone());
                s.remote.reconnects.schedule(&id);
                let name = name_of(s, &id);
                s.toasts.push(
                    ToastKind::Error,
                    tf("sidebar", "remote_connection_lost", &[("name", &name)]),
                );
            }
        }
        RemoteUpdate::Removed { id, revoke_error } => {
            let name = name_of(s, &id);
            s.remote.active.remove(&id);
            remote_state::forget(s, &id);
            if let Some(e) = revoke_error {
                let reset = tr("modals", "share_reset");
                s.toasts.push(
                    ToastKind::Error,
                    tf(
                        "sidebar",
                        "remote_revoke_failed",
                        &[("name", &name), ("error", &e), ("reset", &reset)],
                    ),
                );
            }
        }
        RemoteUpdate::Resync(id) => remote_state::resync(s, &id),
        RemoteUpdate::Refreshed { id, initial_data } => {
            if s.remote.active.contains(&id) {
                remote_state::merge(s, &id, &initial_data);
            }
        }
        RemoteUpdate::Workspace(change) => remote_state::change(s, change),
        RemoteUpdate::ArchiveFailed(id) | RemoteUpdate::CreateDone(id) => {
            s.remotes.busy.remove(&id);
        }
        RemoteUpdate::ChatsChanged(ws) => remote_state::chats_changed(s, ws),
        RemoteUpdate::AgentsChanged(cs) => remote_state::agents_changed(s, cs),
        RemoteUpdate::TurnSettings(settings) => remote_state::turn_settings(s, *settings),
        RemoteUpdate::HistoryFailed(cs) => remote_state::history_failed(s, &cs),
        RemoteUpdate::Unconfirmed {
            chat_session_id,
            message_id,
        } => remote_state::unconfirmed(s, chat_session_id, message_id),
        RemoteUpdate::Delivered {
            chat_session_id,
            message_id,
            accepted,
        } => remote_state::delivered(s, &chat_session_id, &message_id, accepted),
    }
}

fn is_certificate_mismatch(e: &str) -> bool {
    e.contains("fingerprint mismatch")
}

/// After hydration, once: reconnect the machines marked auto-connect.
pub fn sync(s: &mut AppState) {
    if s.hydrated && !s.remote.auto_started {
        s.remote.auto_started = true;
        if crate::os::background::enabled() {
            cmd(s, RemoteCmd::AutoConnect);
        }
        cmd(s, RemoteCmd::Refresh);
    }
}

/// Every pass, drawn or not: a covered window reconnects too.
pub fn tick(ctx: &egui::Context, s: &mut AppState) {
    sync(s);
    retry::tick(ctx, s, std::time::Instant::now());
}

pub fn show(ctx: &egui::Context, t: &ThemeTokens, s: &mut AppState) {
    if s.remote.share_open {
        share::show(ctx, t, s);
    }
    if s.remote.remote_open {
        machines::show(ctx, t, s);
    }
    if s.remote.pair.is_some() {
        machines::show_pair(ctx, t, s);
    }
    if s.remote.trust.is_some() {
        machines::show_trust(ctx, t, s);
    }
}

/// Queue a remote action from a view.
pub(super) fn act(s: &mut AppState, a: RemoteAction) {
    s.act(Action::Remote(a));
}

/// A Level-3 dialog of `width`; returns whether it was dismissed (Esc or
/// a backdrop click).
pub(super) fn dialog(
    ctx: &egui::Context,
    t: &ThemeTokens,
    id: &str,
    width: f32,
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    modal(ctx, t, id, width, |ui| {
        let max_height = (ctx.content_rect().height() * 0.8 - FRAME).max(100.);
        // Area remembers its previous size. Allow the scroll viewport to
        // grow when sharing starts, a device is paired, or the window grows.
        ui.set_max_height(max_height);
        egui::ScrollArea::vertical()
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                body(ui);
            });
    })
}

// The card has a 1px border and 20px horizontal padding.
const FRAME: f32 = 42.;

fn modal(
    ctx: &egui::Context,
    t: &ThemeTokens,
    id: &str,
    width: f32,
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    crate::ui::modal::new(egui::Id::unique(id))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(crate::ui::modal::frame(t))
        .show(ctx, |ui| {
            ui.set_width(width.min((ctx.content_rect().width() * 0.92 - FRAME).max(1.)));
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            body(ui);
        })
        .should_close()
}

/// The shared modal title (16px semibold).
pub(super) fn title(ui: &mut egui::Ui, t: &ThemeTokens, s: &str) {
    use crate::theme::fonts::{Weight, sans};
    ui.add(
        egui::Label::new(
            egui::RichText::new(s)
                .font(sans(16.0, Weight::SemiBold))
                .line_height(Some(22.4))
                .color(t.c.text_primary),
        )
        .wrap(),
    );
    ui.add_space(16.0);
}

/// `.label` (12px) and `.smallHint` (11px): regular weight, wrapped.
pub(super) fn small(ui: &mut egui::Ui, s: &str, size: f32, color: egui::Color32) {
    use crate::theme::fonts::{Weight, sans};
    ui.add(
        egui::Label::new(
            egui::RichText::new(s)
                .font(sans(size, Weight::Regular))
                .line_height(Some(size * 1.55))
                .color(color),
        )
        .wrap(),
    );
}

/// A wrapped caption-size error line.
pub(super) fn error_line(ui: &mut egui::Ui, t: &ThemeTokens, error: Option<&str>) {
    use crate::theme::fonts::Type;
    if let Some(e) = error {
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(crate::ui::primitives::text(
                e,
                Type::Caption,
                t.c.accent_error,
            ))
            .wrap(),
        );
    }
}
