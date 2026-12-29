pub mod auth;
pub mod handler;
pub mod host;
pub mod mdns;
pub mod mobile;
pub mod pairing;
pub mod relay;
pub mod relay_direct;
pub mod snapshot;
pub mod tls;
pub mod ws;

use std::path::PathBuf;
use std::sync::Arc;

use tokio::net::TcpListener;

use crate::auth::ServerConfig;
pub use crate::host::{RpcHost, StandaloneHost, authorize_call};
pub use crate::pairing::Pairing;

/// Default WebSocket port for claudette-server.
pub const DEFAULT_PORT: u16 = 7683;

/// Options for running the embedded server.
pub struct ServerOptions {
    pub port: u16,
    pub bind: String,
    pub name: Option<String>,
    pub no_mdns: bool,
    pub config_path: Option<PathBuf>,
    /// Where `cert.pem` / `key.pem` live. Defaults to [`config_dir`].
    pub tls_dir: Option<PathBuf>,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            bind: "0.0.0.0".to_string(),
            name: None,
            no_mdns: false,
            config_path: None,
            tls_dir: None,
        }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("claudette-server")
}

pub fn default_config_path() -> PathBuf {
    config_dir().join("server.toml")
}

pub fn db_path() -> PathBuf {
    claudette::path::data_dir().join("claudette.db")
}

/// A running server's public details plus the means to stop it.
pub struct ServerHandle {
    /// Pairing state: the live connection string, paired devices, roles.
    pairing: Arc<Pairing>,
    /// SHA-256 hex of the TLS certificate (what clients pin).
    pub cert_fingerprint: String,
    pub server_name: String,
    pub bind: String,
    pub port: u16,
    shutdown: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl ServerHandle {
    /// `claudette://host:port/pairing-token` for pairing the next client.
    /// Pairing tokens are single use, so this changes after every
    /// successful pairing; [`Pairing::subscribe`] follows it.
    pub fn connection_string(&self) -> String {
        self.pairing.connection_string()
    }

    /// Paired devices and roles, for the machine's owner. Local-only.
    pub fn pairing(&self) -> &Arc<Pairing> {
        &self.pairing
    }

    /// Stop accepting connections, close every established one, and drop
    /// the mDNS advertisement. Idempotent.
    pub fn stop(&mut self) {
        let _ = self.shutdown.send(true);
    }

    /// [`Self::stop`], then wait until the listener is closed and every
    /// connection task has ended. After this returns the port can be bound
    /// again and no connection can still save the pairing config.
    pub async fn stop_and_wait(&mut self) {
        self.stop();
        if !self.task.is_finished() {
            let _ = (&mut self.task).await;
        }
    }

    /// Wait for the accept loop to end (it only ends on [`Self::stop`] or a
    /// listener error).
    pub async fn wait(self) {
        let _ = self.task.await;
    }
}

/// Bind the WSS listener, start mDNS, and serve `host` in a background task.
/// Returns once the listener is bound, so a returned handle is always
/// accepting connections.
pub async fn start(options: ServerOptions, host: Arc<dyn RpcHost>) -> Result<ServerHandle, String> {
    // Install the default crypto provider for rustls. When both `aws-lc-rs` and
    // `ring` features are active (e.g. embedded in the Tauri binary where
    // tauri-plugin-updater pulls in ring), rustls cannot auto-detect and panics.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let config_path = options.config_path.unwrap_or_else(default_config_path);

    // Load or create config, applying overrides.
    let config = ServerConfig::edit_file(&config_path, |config| {
        config.server.port = options.port;
        config.server.bind = options.bind.clone();
        if let Some(ref name) = options.name {
            config.server.name = name.clone();
        }
        config.clone()
    })
    .map_err(|e| e.to_string())?;

    // Load or generate TLS certificate.
    let tls_dir = options.tls_dir.clone().unwrap_or_else(config_dir);
    let tls_config = tls::load_or_generate_tls(&tls_dir).map_err(|e| e.to_string())?;
    let fingerprint = tls::cert_fingerprint(&tls_dir).map_err(|e| e.to_string())?;

    let server_name = config.server.name.clone();

    let addr: std::net::SocketAddr = format!("{}:{}", options.bind, options.port)
        .parse()
        .map_err(|e| format!("invalid bind address: {e}"))?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;
    // Report the bound port, which differs from the requested one when the
    // caller asked for port 0.
    let port = listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(options.port);
    let acceptor = tokio_rustls::TlsAcceptor::from(tls_config);

    let mdns = if options.no_mdns {
        None
    } else {
        let short_fp = &fingerprint[..fingerprint.len().min(16)];
        match mdns::advertise(&server_name, port, short_fp) {
            Ok(daemon) => Some(daemon),
            Err(e) => {
                // Pairing by connection string still works without mDNS.
                tracing::warn!(target: "claudette::ws", error = %e, "mDNS advertisement failed");
                None
            }
        }
    };

    // Shared by every connection, so they all see pairing changes.
    let hostname = gethostname::gethostname().to_string_lossy().to_string();
    let pairing = Arc::new(Pairing::new(config, config_path, hostname, port));

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let ctx = ws::ConnectionContext {
        host,
        pairing: Some(Arc::clone(&pairing)),
        relay: None,
        shutdown: shutdown_rx.clone(),
    };
    let accept_shutdown = shutdown_rx;
    let sync_pairing = Arc::clone(&pairing);
    let task = tokio::spawn(async move {
        // Picks up edits the `claudette-server` subcommands make to
        // `server.toml` while this server runs. Its own task, so a slow
        // file lock never holds up accepting connections.
        let mut sync_shutdown = accept_shutdown.clone();
        let sync = tokio::spawn(async move {
            let mut tick = tokio::time::interval(pairing::SYNC_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = tick.tick() => sync_pairing.sync().await,
                    _ = async { sync_shutdown.wait_for(|stop| *stop).await.is_ok() } => break,
                }
            }
        });
        accept_loop(listener, acceptor, ctx, accept_shutdown).await;
        let _ = sync.await;
        if let Some(daemon) = mdns {
            let _ = daemon.shutdown();
        }
        tracing::info!(target: "claudette::ws", "server stopped");
    });

    Ok(ServerHandle {
        pairing,
        cert_fingerprint: fingerprint,
        server_name,
        bind: options.bind,
        port,
        shutdown: shutdown_tx,
        task,
    })
}

/// Accept connections on `listener` until `shutdown`, then close it and
/// wait for every connection task, including ones still handshaking or
/// authenticating, to end.
pub(crate) async fn accept_loop(
    listener: TcpListener,
    acceptor: tokio_rustls::TlsAcceptor,
    ctx: ws::ConnectionContext,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            // Reap finished connections so the set doesn't grow forever.
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            _ = async { shutdown.wait_for(|stop| *stop).await.is_ok() } => break,
        };
        let (stream, peer_addr) = match accepted {
            Ok(pair) => pair,
            Err(e) => {
                tracing::warn!(target: "claudette::ws", error = %e, "accept failed");
                continue;
            }
        };
        connections.spawn(ws::handle_connection(
            ctx.clone(),
            acceptor.clone(),
            stream,
            peer_addr,
        ));
    }
    drop(listener);
    while connections.join_next().await.is_some() {}
}

/// Build the standalone host: the server's own DB-backed state, plugin
/// registry, and shell-env capture.
pub fn standalone_host() -> Arc<StandaloneHost> {
    let db_path = db_path();
    // Opening applies migrations. No factory is setting up a workspace at
    // launch, so a hold found now was left by a crash.
    let _ = claudette::factory::workspace_hold::clear_at_startup(&db_path);

    // Capture the user's interactive shell env so agents and terminals see
    // the same PATH/toolchains they'd get from a terminal. The desktop app
    // does this at launch; a headless server has to do it itself.
    let shell_env_denylist: Vec<String> = claudette::db::Database::open(&db_path)
        .ok()
        .and_then(|db| db.get_app_setting("shell_env:denylist").ok().flatten())
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();
    claudette::env::prewarm_shell_env(shell_env_denylist);

    let worktree_base_dir = {
        let default = claudette::path::claudette_home().join("workspaces");
        if let Ok(db) = claudette::db::Database::open(&db_path) {
            db.get_app_setting("worktree_base_dir")
                .ok()
                .flatten()
                .map(PathBuf::from)
                .unwrap_or(default)
        } else {
            default
        }
    };

    // Mirror the Tauri-side plugin bootstrap so remote-launched agents
    // pick up env-provider activation. Seeding bundled plugins is
    // idempotent — if the desktop app has already populated the dir,
    // this is a no-op; if the user is running headless, it makes the
    // standard providers (direnv / mise / dotenv / nix-devshell)
    // available without any manual setup.
    let plugin_dir = claudette::path::claudette_home().join("plugins");
    let _ = std::fs::create_dir_all(&plugin_dir);
    for warning in claudette::plugin_runtime::seed::seed_bundled_plugins(&plugin_dir) {
        tracing::warn!(target: "claudette::plugin", "{}", warning);
    }
    let plugins = claudette::plugin_runtime::PluginRegistry::discover(&plugin_dir);
    tracing::info!(
        target: "claudette::plugin",
        count = plugins.plugins.len(),
        plugins = %plugins
            .plugins
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", "),
        "plugins discovered"
    );

    // Hydrate enable/disable + setting overrides from app_settings,
    // matching the Tauri binary's startup behavior. Failures are
    // non-fatal: the registry just runs with manifest defaults.
    if let Ok(db) = claudette::db::Database::open(&db_path) {
        hydrate_plugin_registry_from_db(&plugins, &db);
    }

    Arc::new(StandaloneHost {
        state: Arc::new(ws::ServerState::new_with_plugins(
            db_path,
            worktree_base_dir,
            plugins,
        )),
    })
}

/// Run the standalone claudette-server until the process is killed.
///
/// Prints the connection string to stdout once the listener is bound.
pub async fn run(options: ServerOptions) -> Result<(), Box<dyn std::error::Error>> {
    let no_mdns = options.no_mdns;
    let host = standalone_host();
    let handle = start(options, host.clone()).await?;

    if !no_mdns {
        println!(
            "mDNS: advertising as _claudette._tcp on port {}",
            handle.port
        );
    }
    println!(
        "claudette-server v{} listening on wss://{}:{}",
        env!("CARGO_PKG_VERSION"),
        handle.bind,
        handle.port,
    );
    println!("Name: {}", handle.server_name);
    println!();
    println!("Connection string (paste into Claudette; it pairs one device):");
    println!("  {}", handle.connection_string());
    println!();
    println!("Certificate fingerprint: {}", handle.cert_fingerprint);
    println!();
    println!("Ready for connections.\n");

    // Announce each new device.
    let mut paired = handle.pairing().subscribe_paired();
    tokio::spawn(async move {
        while let Ok(device) = paired.recv().await {
            println!("Paired {} ({}) as {}.", device.name, device.id, device.role);
        }
    });

    // Each pairing uses the connection string up; print its replacement.
    let mut changes = handle.pairing().subscribe();
    let mut shown = changes.borrow_and_update().clone();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            let current = changes.borrow_and_update().clone();
            if current != shown {
                println!("New connection string (the previous one no longer pairs):");
                println!("  {current}");
                println!();
                shown = current;
            }
        }
    });

    // Relayed sessions, only when the relay is enabled for this data
    // directory and the server is enrolled.
    let relay = match relay::start_relay_host_if_enabled(
        &db_path(),
        host,
        handle.server_name.clone(),
        env!("CARGO_PKG_VERSION"),
    )
    .await
    {
        Ok(relay) => relay,
        Err(e) => {
            eprintln!("Relay: not accepting relayed sessions: {e}");
            None
        }
    };
    if let Some(relay) = &relay {
        println!(
            "Relay: accepting sessions through {}",
            relay.client().origin().as_str()
        );
    }

    handle.wait().await;
    if let Some(relay) = relay {
        relay.stop().await;
    }
    Ok(())
}

fn hydrate_plugin_registry_from_db(
    plugins: &claudette::plugin_runtime::PluginRegistry,
    db: &claudette::db::Database,
) {
    if let Ok(entries) = db.list_app_settings_with_prefix("plugin:") {
        for (key, value) in entries {
            let rest = &key["plugin:".len()..];
            if let Some((plugin_name, tail)) = rest.split_once(':') {
                if tail == "enabled" && value == "false" {
                    plugins.set_disabled(plugin_name, true);
                } else if let Some(setting_key) = tail.strip_prefix("setting:")
                    && let Ok(json_value) = serde_json::from_str::<serde_json::Value>(&value)
                {
                    plugins.set_setting(plugin_name, setting_key, Some(json_value));
                }
            }
        }
    }

    if let Ok(entries) = db.list_app_settings_with_prefix("repo:") {
        for (key, value) in entries {
            let rest = &key["repo:".len()..];
            let Some((repo_id, tail)) = rest.split_once(':') else {
                continue;
            };
            let Some(rest) = tail.strip_prefix("plugin:") else {
                continue;
            };
            let Some((plugin_name, tail)) = rest.split_once(':') else {
                continue;
            };
            if let Some(setting_key) = tail.strip_prefix("setting:")
                && let Ok(json_value) = serde_json::from_str::<serde_json::Value>(&value)
            {
                plugins.set_repo_setting(repo_id, plugin_name, setting_key, Some(json_value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::hydrate_plugin_registry_from_db;

    fn write_settings_plugin(dir: &std::path::Path) {
        let plugin_dir = dir.join("env-settings");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{
                "name": "env-settings",
                "display_name": "Settings fixture",
                "version": "1.0.0",
                "description": "test-only env-provider",
                "kind": "env-provider",
                "operations": ["detect", "export"]
            }"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("init.lua"),
            r#"
            local M = {}
            function M.detect() return true end
            function M.export() return { env = {}, watched = {} } end
            return M
            "#,
        )
        .unwrap();
    }

    #[test]
    fn hydrate_plugin_registry_loads_global_and_per_repo_settings() {
        let plugin_root = tempfile::tempdir().unwrap();
        write_settings_plugin(plugin_root.path());
        let plugins = claudette::plugin_runtime::PluginRegistry::discover(plugin_root.path());

        let db_root = tempfile::tempdir().unwrap();
        let db = claudette::db::Database::open(&db_root.path().join("test.db")).unwrap();
        db.set_app_setting("plugin:env-settings:enabled", "false")
            .unwrap();
        db.set_app_setting("plugin:env-settings:setting:mode", "\"global\"")
            .unwrap();
        db.set_app_setting("repo:repo-a:plugin:env-settings:setting:mode", "\"repo-a\"")
            .unwrap();
        db.set_app_setting(
            "repo:repo-a:plugin:env-settings:setting:extra",
            "{\"ok\":true}",
        )
        .unwrap();

        hydrate_plugin_registry_from_db(&plugins, &db);

        assert!(plugins.is_disabled("env-settings"));
        assert_eq!(
            plugins
                .effective_config("env-settings")
                .get("mode")
                .and_then(|v| v.as_str()),
            Some("global")
        );

        let mut ws_info = claudette::plugin_runtime::host_api::WorkspaceInfo {
            repo_id: Some("repo-a".to_string()),
            ..Default::default()
        };
        let repo_config = plugins.effective_config_for_invocation("env-settings", &ws_info);
        assert_eq!(
            repo_config.get("mode").and_then(|v| v.as_str()),
            Some("repo-a")
        );
        assert_eq!(
            repo_config
                .get("extra")
                .and_then(|v| v.get("ok"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );

        ws_info.repo_id = Some("repo-b".to_string());
        let other_config = plugins.effective_config_for_invocation("env-settings", &ws_info);
        assert_eq!(
            other_config.get("mode").and_then(|v| v.as_str()),
            Some("global")
        );
    }

    #[test]
    fn hydrate_plugin_registry_ignores_malformed_repo_settings() {
        let plugin_root = tempfile::tempdir().unwrap();
        write_settings_plugin(plugin_root.path());
        let plugins = claudette::plugin_runtime::PluginRegistry::discover(plugin_root.path());

        let db_root = tempfile::tempdir().unwrap();
        let db = claudette::db::Database::open(&db_root.path().join("test.db")).unwrap();
        db.set_app_setting("repo:repo-a:plugin:env-settings:setting:mode", "not-json")
            .unwrap();
        db.set_app_setting("repo:repo-a:plugin:missing:setting:mode", "\"ignored\"")
            .unwrap();

        hydrate_plugin_registry_from_db(&plugins, &db);

        let ws_info = claudette::plugin_runtime::host_api::WorkspaceInfo {
            repo_id: Some("repo-a".to_string()),
            ..Default::default()
        };
        let config = plugins.effective_config_for_invocation("env-settings", &ws_info);
        assert!(
            !config.contains_key("mode"),
            "malformed repo setting should not be hydrated"
        );
    }
}

mod child_runs;
pub mod subagents;
