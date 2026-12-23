//! mDNS Nearby: browse `_claudette._tcp` for servers on the LAN, and on macOS advertise the share.
//!
//! Browsing starts at launch on purpose, the one documented exception to
//! the privacy-prompt contract (it may raise the macOS Local Network
//! prompt), so the Nearby list is already populated when the Remote dialog
//! opens.
//!
//! macOS goes through the system's Bonjour (`dns_sd`, [`bonjour`]), which
//! costs no binary size and shares mDNSResponder's socket; elsewhere the
//! `mdns-sd` crate browses, and the server crate advertises with it.

use std::sync::Mutex;

use super::{Discovered, RemoteUpdate, emit, fingerprint_matches_any};
use crate::backend::Worker;

#[cfg(target_os = "macos")]
pub mod bonjour;

/// `_claudette._tcp` (the server's `SERVICE_TYPE`, without `.local.`).
pub const SERVICE: &str = "_claudette._tcp";

/// fullname → server, as resolved.
static SEEN: Mutex<Vec<(String, Discovered)>> = Mutex::new(Vec::new());

/// Apply one resolution (`Some`) or removal (`None`) of `fullname`;
/// returns whether the list changed. A host:port seen under another name
/// replaces the old entry.
pub(crate) fn apply(
    seen: &mut Vec<(String, Discovered)>,
    fullname: &str,
    server: Option<Discovered>,
) -> bool {
    let before = seen.clone();
    match server {
        Some(s) => {
            seen.retain(|(name, d)| name != fullname && (d.host != s.host || d.port != s.port));
            seen.push((fullname.to_string(), s));
        }
        None => seen.retain(|(name, _)| name != fullname),
    }
    *seen != before
}

/// Record a change and, when the list changed, publish it.
fn observe(w: &Worker, rt: &tokio::runtime::Handle, fullname: &str, server: Option<Discovered>) {
    let changed = SEEN
        .lock()
        .map(|mut s| apply(&mut s, fullname, server))
        .unwrap_or(false);
    if changed {
        let w = w.clone();
        rt.spawn(async move { publish(&w).await });
    }
}

/// The current list with `is_paired` against saved certificate pins.
pub async fn publish(w: &Worker) {
    let pins: Vec<String> = crate::backend::with_db(w, |db| {
        db.list_remote_connections().map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_default()
    .into_iter()
    .filter_map(|c| c.cert_fingerprint)
    .collect();
    let list = SEEN
        .lock()
        .map(|s| s.iter().map(|(_, d)| d.clone()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|mut d| {
            d.is_paired = fingerprint_matches_any(&d.cert_fingerprint_prefix, &pins);
            d
        })
        .collect();
    emit(w, RemoteUpdate::Discovered(list));
}

/// `CLAUDETTE_LOOPBACK_SHARE=<port>`: share on 127.0.0.1 only and neither
/// browse nor advertise. For test instances, which must stay invisible to
/// the network.
pub fn loopback() -> Option<u16> {
    std::env::var("CLAUDETTE_LOOPBACK_SHARE").ok()?.parse().ok()
}

pub fn off() -> bool {
    loopback().is_some()
}

/// Start browsing (call once, inside the worker runtime).
#[cfg(target_os = "macos")]
pub fn start(w: &Worker) {
    if off() {
        return;
    }
    let rt = tokio::runtime::Handle::current();
    let w = w.clone();
    let spawned = std::thread::Builder::new()
        .name("claudette-bonjour".into())
        .spawn(move || {
            let result = bonjour::browse(SERVICE, |fullname, server| {
                observe(&w, &rt, fullname, server);
            });
            if let Err(e) = result {
                tracing::warn!(target: "claudette::remote", error = %e, "Bonjour browse failed");
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(target: "claudette::remote", error = %e, "Bonjour thread failed to start");
    }
}

/// Start browsing (call once, inside the worker runtime).
#[cfg(not(target_os = "macos"))]
pub fn start(w: &Worker) {
    if off() {
        return;
    }
    use mdns_sd::{ServiceDaemon, ServiceEvent};
    let daemon = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(target: "claudette::remote", error = %e, "mDNS daemon failed to start");
            return;
        }
    };
    let receiver = match daemon.browse(&format!("{SERVICE}.local.")) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(target: "claudette::remote", error = %e, "mDNS browse failed");
            return;
        }
    };
    let rt = tokio::runtime::Handle::current();
    let w = w.clone();
    crate::backend::spawn_detached(async move {
        // Keep the daemon alive for the life of the browse.
        let _daemon = daemon;
        while let Ok(event) = receiver.recv_async().await {
            match event {
                ServiceEvent::ServiceResolved(info) => {
                    let server = Discovered {
                        name: info
                            .get_property_val_str("name")
                            .unwrap_or_default()
                            .to_string(),
                        host: info.get_hostname().trim_end_matches('.').to_string(),
                        port: info.get_port(),
                        cert_fingerprint_prefix: info
                            .get_property_val_str("fingerprint")
                            .unwrap_or_default()
                            .to_string(),
                        is_paired: false,
                    };
                    observe(&w, &rt, info.get_fullname(), Some(server));
                }
                ServiceEvent::ServiceRemoved(_, fullname) => observe(&w, &rt, &fullname, None),
                _ => {}
            }
        }
    });
}

/// The TXT record the server advertises: `version`, `name`, `fingerprint`
/// (the first 16 hex digits), as `claudette_server::mdns::advertise`.
#[cfg(any(target_os = "macos", test))]
pub fn txt_entries<'a>(name: &'a str, fingerprint_prefix: &'a str) -> [(&'static str, &'a str); 3] {
    [
        ("version", crate::app::VERSION),
        ("name", name),
        ("fingerprint", fingerprint_prefix),
    ]
}

/// The advertised instance name, `"<name> (<hostname>)"`.
#[cfg(any(target_os = "macos", test))]
pub fn instance_name(name: &str, hostname: &str) -> String {
    format!("{name} ({hostname})")
}
