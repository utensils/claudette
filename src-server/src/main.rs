use std::path::PathBuf;

use clap::{Parser, Subcommand};

use claudette::remote_access::Role;
use claudette_server::auth::{PairedDevice, ServerConfig, connection_string};
use claudette_server::{DEFAULT_PORT, ServerOptions, default_config_path};

#[derive(Parser)]
#[command(
    name = "claudette-server",
    version,
    about = "Headless Claudette backend for remote access"
)]
struct Cli {
    /// WebSocket port.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,

    /// Bind address.
    #[arg(long, default_value = "0.0.0.0")]
    bind: String,

    /// Display name for this server.
    #[arg(long)]
    name: Option<String>,

    /// Disable mDNS advertisement.
    #[arg(long)]
    no_mdns: bool,

    /// Config file path.
    #[arg(long)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Generate a new pairing token (revokes all sessions).
    RegenerateToken,
    /// Print the connection string for this server. It pairs one device.
    ShowConnectionString,
    /// Print a fresh connection string; the previous one stops working.
    /// Paired devices are kept.
    NewPairing {
        /// Role the next device to pair gets (viewer, collaborator,
        /// approver, operator, owner). Defaults to the current setting.
        #[arg(long)]
        role: Option<Role>,
    },
    /// List paired devices with their ids and roles.
    Devices,
    /// Change a paired device's role. A running server disconnects the
    /// device; the new role applies when it reconnects.
    SetRole {
        /// Device id from `devices` (or a unique prefix of it).
        device: String,
        /// viewer, collaborator, approver, operator or owner.
        role: Role,
    },
    /// Revoke one paired device. A running server disconnects it.
    Revoke {
        /// Device id from `devices` (or a unique prefix of it).
        device: String,
    },
}

fn hostname() -> String {
    gethostname::gethostname().to_string_lossy().to_string()
}

fn print_devices(devices: &[PairedDevice]) {
    if devices.is_empty() {
        println!("No paired devices.");
        return;
    }
    println!(
        "{:<16}  {:<12}  {:<20}  {:<20}  NAME",
        "ID", "ROLE", "PAIRED", "LAST SEEN"
    );
    for d in devices {
        println!(
            "{:<16}  {:<12}  {:<20}  {:<20}  {}",
            d.id, d.role, d.created_at, d.last_seen, d.name
        );
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // Returning the error from `main` would print its `Debug` form.
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Install the shared `tracing` subscriber before any code path emits
    // events. Without this, the conversions in `lib.rs` / `ws.rs` /
    // `handler.rs` (plugin bootstrap warnings, TLS handshake failures,
    // per-connection auth diagnostics) would be dropped on the floor when
    // someone runs the standalone `claudette-server` binary — only the
    // Tauri-embedded path installed the subscriber before. Held for the
    // life of `run` so the non-blocking file appender flushes pending
    // writes on exit.
    let _log_handle = claudette::logging::init();

    // Snapshot the launch env before anything mutates it — the shell-env
    // capture diffs against this to forward only what the user's shell
    // init adds (mirrors the desktop app's `main`).
    claudette::env::set_launch_env_snapshot(
        std::env::vars_os()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect(),
    );

    let cli = Cli::parse();
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);

    match &cli.command {
        Some(Commands::RegenerateToken) => {
            // Under the config lock, so a running server neither loses this
            // nor overwrites it; it disconnects every device within a second.
            let config = ServerConfig::edit_file(&config_path, |config| {
                config.regenerate_token();
                config.clone()
            })?;
            println!("Pairing token regenerated. All existing sessions have been revoked.");
            println!("\nNew connection string:");
            println!(
                "  {}",
                connection_string(&hostname(), config.server.port, &config.auth.pairing_token)
            );
        }
        Some(Commands::ShowConnectionString) => {
            let config = ServerConfig::read_file(&config_path)?;
            println!(
                "{}",
                connection_string(&hostname(), config.server.port, &config.auth.pairing_token)
            );
        }
        Some(Commands::NewPairing { role }) => {
            let config = ServerConfig::edit_file(&config_path, |config| {
                match role {
                    // Rotates the token when the role changes.
                    Some(role) if config.auth.pairing_role.as_str() != role.as_str() => {
                        config.set_pairing_role(*role)
                    }
                    _ => config.rotate_pairing_token(),
                }
                config.clone()
            })?;
            println!(
                "Connection string (pairs one device as {}):",
                config.auth.pairing_role.as_str()
            );
            println!(
                "  {}",
                connection_string(&hostname(), config.server.port, &config.auth.pairing_token)
            );
        }
        Some(Commands::Devices) => {
            let config = ServerConfig::read_file(&config_path)?;
            print_devices(&config.paired_devices());
        }
        Some(Commands::SetRole { device, role }) => {
            let device = ServerConfig::edit_existing_file(&config_path, |config| {
                config.set_device_role(device, *role)
            })??;
            println!("{} ({}) is now {}.", device.name, device.id, device.role);
        }
        Some(Commands::Revoke { device }) => {
            let device = ServerConfig::edit_existing_file(&config_path, |config| {
                config.revoke_device(device)
            })??;
            println!("Revoked {} ({}).", device.name, device.id);
        }
        None => {
            claudette_server::run(ServerOptions {
                port: cli.port,
                bind: cli.bind,
                name: cli.name,
                no_mdns: cli.no_mdns,
                config_path: cli.config,
                tls_dir: None,
            })
            .await?;
        }
    }

    Ok(())
}
