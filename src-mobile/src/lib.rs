//! Claudette mobile binary — Tauri 2 iOS / Android client.
//!
//! This binary is a **thin remote-control client**: it doesn't run `claude`
//! subprocesses and doesn't touch git. It opens an authenticated
//! connection to a paired Claudette server (desktop GUI or headless
//! `claudette-server`) and pipes RPC calls + events between the webview
//! and that server: direct WSS for QR pairing, or a relayed session
//! (#1122, `relay`) to a machine in the user's relay account. The only
//! SQLite it opens is the relay's small `relay/relay.sqlite` (pins and
//! settings, no secrets); the relay key lives in the OS keychain (the
//! Keychain on iOS, the Android Keystore on Android).
//!
//! The full feature set is built up across Phases 5–8 of the mobile
//! foundation work; this scaffold ships just enough to compile and boot
//! an empty webview so `cargo tauri ios dev` produces a runnable app
//! before any screens exist.

#[cfg(target_os = "android")]
pub mod android;
pub mod commands;
pub mod direct;
pub mod link;
pub mod relay;
pub mod relay_commands;
pub mod relay_link;
pub mod relay_push;
pub mod secret_storage;
pub mod state;
pub mod storage;
#[cfg(test)]
mod test_support;

/// Tauri entry point. The `mobile_entry_point` attribute exposes a
/// FFI-friendly `start_app` symbol when building for iOS / Android so
/// the platform-specific shells (Swift wrapper, JNI bridge) can launch
/// the runtime. For the desktop fallback build, `main.rs` calls into
/// this same function.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(true)
        .init();

    let connections = state::ConnectionManager::default();
    // Holds no client until the user starts an enrolment or opens the
    // relay device list: nothing relay-related runs at launch.
    let relay = relay::RelayState::default();

    // The barcode-scanner plugin is `#![cfg(mobile)]` upstream — it only
    // exists on iOS / Android targets. Branch the builder so the desktop
    // fallback build (`cargo tauri dev --bin claudette-mobile`) keeps
    // working for fast UI iteration without dragging the mobile plugin
    // into desktop linkage. Each branch produces the same `Builder<…>`
    // type and runs through the same invoke-handler / run path below.
    #[cfg(mobile)]
    let builder = tauri::Builder::default()
        .manage(connections)
        .manage(relay)
        .plugin(tauri_plugin_barcode_scanner::init());
    #[cfg(not(mobile))]
    let builder = tauri::Builder::default().manage(connections).manage(relay);

    builder
        .invoke_handler(tauri::generate_handler![
            commands::version,
            commands::pair_with_connection_string,
            commands::list_saved_connections,
            commands::connect_saved,
            commands::forget_connection,
            commands::send_rpc,
            commands::connection_states,
            commands::resume_connections,
            secret_storage::secret_storage_status,
            secret_storage::secret_storage_reset,
            relay_commands::classify_scan,
            relay_commands::relay_status,
            relay_commands::relay_begin_enrol,
            relay_commands::relay_poll_enrol,
            relay_commands::relay_confirm_enrol,
            relay_commands::relay_start_sign_in,
            relay_commands::relay_poll_sign_in,
            relay_commands::relay_cancel,
            relay_commands::relay_devices,
            relay_commands::relay_connect,
            relay_commands::relay_turn_off,
            relay_commands::relay_turn_on,
            relay_commands::relay_reset,
            relay_commands::relay_push_enable,
            relay_commands::relay_push_disable,
            relay_commands::relay_push_wake,
            relay_commands::disconnect,
        ])
        .run(tauri::generate_context!())
        .expect("error while running claudette mobile app");
}
