use serde_json::json;

use super::*;
use crate::backend::remote::Discovered;

fn state() -> AppState {
    AppState::default()
}

#[test]
fn opening_share_starts_the_server() {
    let mut s = state();
    apply(&mut s, RemoteAction::OpenShare);
    assert!(s.remote.share_open && s.remote.host_busy);
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::Remote(RemoteCmd::HostStart)]
    ));
    // Already running: only the status is read again.
    let mut s = state();
    s.remote.host.running = true;
    apply(&mut s, RemoteAction::OpenShare);
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::Remote(RemoteCmd::HostStatus)]
    ));
}

#[test]
fn a_bad_connection_string_is_reported_without_a_request() {
    let mut s = state();
    s.remote.conn_input = "http://nope".into();
    apply(&mut s, RemoteAction::SubmitConnectionString);
    assert!(s.remote.error.is_some());
    assert!(s.outbox.is_empty());
}

#[test]
fn a_connection_string_probes_before_pairing() {
    let mut s = state();
    s.remote.conn_input = "claudette://studio:7683/tok".into();
    apply(&mut s, RemoteAction::SubmitConnectionString);
    assert!(s.remote.adding);
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::Remote(RemoteCmd::Probe { host, port: 7683, token, advertised: None })]
            if host == "studio" && token == "tok"
    ));
}

#[test]
fn trusting_a_certificate_pairs_with_it_pinned() {
    let mut s = state();
    apply_update(
        &mut s,
        RemoteUpdate::ConfirmTrust {
            host: "h".into(),
            port: 1,
            token: "t".into(),
            fingerprint: "ff".into(),
            matches_advertised: false,
        },
    );
    assert!(s.remote.trust.is_some());
    assert!(!s.remote.adding);
    apply(&mut s, RemoteAction::Trust);
    assert!(s.remote.trust.is_none());
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::Remote(RemoteCmd::Pair { fingerprint, .. })] if fingerprint == "ff"
    ));
}

#[test]
fn cancelling_trust_sends_nothing() {
    let mut s = state();
    s.remote.trust = Some(TrustPrompt {
        host: "h".into(),
        port: 1,
        token: "t".into(),
        fingerprint: "ff".into(),
        matches_advertised: true,
    });
    apply(&mut s, RemoteAction::CancelTrust);
    assert!(s.remote.trust.is_none());
    assert!(s.outbox.is_empty());
}

#[test]
fn nearby_pairing_carries_the_advertised_fingerprint_and_accepts_a_pasted_string() {
    let mut s = state();
    apply(
        &mut s,
        RemoteAction::OpenPair(Discovered {
            name: "Studio".into(),
            host: "studio.local".into(),
            port: 7683,
            cert_fingerprint_prefix: "abcd".into(),
            is_paired: false,
        }),
    );
    s.remote.pair.as_mut().unwrap().token = "claudette://studio.local:7683/tok".into();
    apply(&mut s, RemoteAction::SubmitPair);
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::Remote(RemoteCmd::Probe { token, advertised: Some(a), .. })]
            if token == "tok" && a == "abcd"
    ));
}

#[test]
fn pairing_keeps_the_dialog_on_failure_and_closes_both_on_success() {
    let mut s = state();
    s.remote.remote_open = true;
    apply(
        &mut s,
        RemoteAction::OpenPair(Discovered {
            name: "Studio".into(),
            host: "studio.local".into(),
            port: 7683,
            cert_fingerprint_prefix: String::new(),
            is_paired: false,
        }),
    );
    s.remote.pair.as_mut().unwrap().token = "tok".into();
    apply(&mut s, RemoteAction::SubmitPair);
    apply(&mut s, RemoteAction::SubmitPair);
    assert_eq!(s.outbox.len(), 1, "one probe while it is in flight");
    apply_update(
        &mut s,
        RemoteUpdate::Failed {
            id: None,
            error: "refused".into(),
        },
    );
    let pair = s.remote.pair.as_ref().unwrap();
    assert!(!pair.busy);
    assert_eq!(pair.token, "tok");
    assert_eq!(pair.error.as_deref(), Some("refused"));
    apply(&mut s, RemoteAction::SubmitPair);
    apply_update(&mut s, connected());
    assert!(s.remote.pair.is_none() && !s.remote.remote_open);
}

#[test]
fn auto_connect_runs_once_after_hydration() {
    let mut s = state();
    sync(&mut s);
    assert!(s.outbox.is_empty());
    s.hydrated = true;
    sync(&mut s);
    sync(&mut s);
    let autos = s
        .outbox
        .iter()
        .filter(|c| matches!(c, Command::Remote(RemoteCmd::AutoConnect)))
        .count();
    assert_eq!(autos, 1);
}

#[test]
fn reset_pairing_asks_first() {
    let mut s = state();
    apply(&mut s, RemoteAction::ConfirmReset);
    let c = s.confirm.as_ref().unwrap();
    assert!(c.danger);
    assert!(matches!(
        c.action,
        Action::Remote(RemoteAction::ResetPairing)
    ));
    assert!(s.outbox.is_empty());
}

#[test]
fn the_share_dialog_hides_this_machines_own_advertisement() {
    assert!(machines::is_own("abcdef0123", "abcdef"));
    assert!(!machines::is_own("abcdef0123", "ffff"));
    assert!(!machines::is_own("", "abcdef"));
    assert!(!machines::is_own("abcdef", ""));
}

#[test]
fn qr_codes_encode_the_connection_string() {
    let m = qr::Matrix::encode("claudette://studio.local:7683/0123456789abcdef0123456789abcdef")
        .unwrap();
    // Version 4+ for ~70 bytes at medium correction; square, finder in the corner.
    assert!(m.size >= 33);
    assert_eq!(m.dark.len(), m.size * m.size);
    assert!(m.is_dark(0, 0) && m.is_dark(6, 0) && m.is_dark(0, 6));
    assert!(!m.is_dark(7, 7));
    assert!(!m.is_dark(m.size, 0));
}

#[test]
fn share_expands_after_start_and_after_a_resize() {
    use crate::theme::{self, ThemeRegistry};
    let mut s = state();
    let ctx = egui::Context::default();
    let t = ThemeRegistry::load().get(theme::DEFAULT_DARK);
    ctx.set_fonts(theme::fonts::definitions());
    ctx.global_style_mut(|st| theme::visuals::apply(st, &t));
    let render = |s: &mut AppState, height: f32| {
        for _ in 0..4 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., height),
                    )),
                    ..Default::default()
                },
                |ui| share::show(ui.ctx(), &t, s),
            );
            out.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(egui::Id::unique("remote-share")))
            .unwrap()
    };
    let ready = render(&mut s, 850.);
    assert!(ready.height() > 100.);
    s.remote.host = HostStatus {
        running: true,
        connection_string: Some("claudette://studio:7683/test".into()),
        ..Default::default()
    };
    let sharing = render(&mut s, 850.);
    assert!(
        sharing.height() > ready.height() + 200.,
        "{ready:?} to {sharing:?}"
    );
    let compact = render(&mut s, 360.);
    assert!(compact.top() > 0. && compact.bottom() < 360.);
    let restored = render(&mut s, 850.);
    assert!((restored.height() - sharing.height()).abs() < 1.);
}

fn saved_studio(s: &mut AppState) {
    s.remote.saved.push(SavedRemote {
        id: "studio".into(),
        name: "Studio".into(),
        host: "127.0.0.1".into(),
        port: 7683,
        cert_fingerprint: Some("ff".into()),
        auto_connect: true,
        has_session: true,
    });
}

fn connected() -> RemoteUpdate {
    RemoteUpdate::Connected {
        id: "studio".into(),
        name: "Studio".into(),
        initial_data: json!({}),
    }
}

#[test]
fn explicit_disconnect_turns_off_autoconnect_until_a_successful_manual_connection() {
    let mut s = state();
    saved_studio(&mut s);
    apply(&mut s, RemoteAction::Disconnect("studio".into()));
    assert!(!s.remote.saved[0].auto_connect);
    assert!(s.outbox.iter().any(|c| matches!(
        c,
        Command::Remote(RemoteCmd::SetAutoConnect { on: false, .. })
    )));
    apply(&mut s, RemoteAction::Connect("studio".into()));
    assert!(!s.remote.saved[0].auto_connect);
    apply_update(&mut s, connected());
    assert!(s.remote.saved[0].auto_connect);
    assert!(s.outbox.iter().any(|c| matches!(
        c,
        Command::Remote(RemoteCmd::SetAutoConnect { on: true, .. })
    )));
}

#[test]
fn disconnect_or_removal_supersedes_an_inflight_remote_connection() {
    for action in [
        RemoteAction::Disconnect("studio".into()),
        RemoteAction::Remove("studio".into()),
    ] {
        let mut s = state();
        saved_studio(&mut s);
        apply(&mut s, RemoteAction::Connect("studio".into()));
        apply(&mut s, action);
        s.outbox.clear();
        apply_update(&mut s, connected());
        assert!(!s.remote.active.contains("studio"));
        assert!(
            matches!(s.outbox.as_slice(),[Command::Remote(RemoteCmd::Disconnect{id})] if id=="studio")
        );
    }
}

#[test]
fn automatic_remote_retries_wait_back_off_and_never_resend_actions() {
    use std::time::{Duration, Instant};
    let mut s = state();
    let ctx = egui::Context::default();
    saved_studio(&mut s);
    apply_update(&mut s, RemoteUpdate::AutoConnect(vec!["studio".into()]));
    for sec in [1, 2, 5, 10, 30, 30] {
        let now = Instant::now();
        retry::tick(&ctx, &mut s, now + Duration::from_secs(sec - 1));
        assert!(s.outbox.is_empty());
        for _ in 0..2 {
            retry::tick(&ctx, &mut s, now + Duration::from_secs(sec + 1));
        }
        assert!(
            matches!(s.outbox.as_slice(),[Command::Remote(RemoteCmd::Connect{id})] if id=="studio")
        );
        s.outbox.clear();
        apply_update(
            &mut s,
            RemoteUpdate::Failed {
                id: Some("studio".into()),
                error: "offline".into(),
            },
        );
        assert!(s.remote.reconnects.pending("studio"));
    }
    apply(&mut s, RemoteAction::Disconnect("studio".into()));
    s.outbox.clear();
    retry::tick(&ctx, &mut s, Instant::now() + Duration::from_secs(60));
    assert!(s.outbox.is_empty());
    assert!(!s.remote.reconnects.pending("studio"));
}

#[test]
fn dropped_connections_stop_retrying_when_pairing_needs_attention() {
    for error in [
        "Certificate fingerprint mismatch",
        "Authentication failed (1/3)",
        "need to re-pair",
    ] {
        let mut s = state();
        saved_studio(&mut s);
        apply_update(
            &mut s,
            RemoteUpdate::Disconnected {
                id: "studio".into(),
                lost: true,
            },
        );
        assert!(s.remote.reconnects.pending("studio"));
        apply_update(
            &mut s,
            RemoteUpdate::Failed {
                id: Some("studio".into()),
                error: error.into(),
            },
        );
        assert!(!s.remote.reconnects.pending("studio"));
        assert!(
            s.remote.pair.is_none(),
            "a background failure opens nothing"
        );
        assert!(!s.toasts.is_empty());
        // Asked for, it offers to pair with the same machine again.
        apply(&mut s, RemoteAction::Connect("studio".into()));
        apply_update(
            &mut s,
            RemoteUpdate::Failed {
                id: Some("studio".into()),
                error: error.into(),
            },
        );
        assert!(s.remote.connect_error.is_some());
        assert_eq!(s.remote.pair.as_ref().unwrap().host, "127.0.0.1");
    }
}
