// Prevents additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_mcp_documents;
mod agent_mcp_sink;
mod agents;
mod app_info;
mod boot_probation;
mod claude_teammate_bridge;
mod commands;
mod doc_kit;
mod doc_protocol;
mod document_events;
mod ipc;
mod ipc_documents;
mod ipc_local_cli;
mod mdns;
mod missing_cli;
mod mobile_rpc;
#[cfg(target_os = "macos")]
mod notification_macos;
mod ops_hooks;
#[cfg(feature = "voice")]
mod platform_speech;
mod presence;
mod pty;
mod pty_tracker;
#[cfg(feature = "server")]
mod relay_host;
mod relay_people;
mod relay_ui;
mod remote;
#[cfg(feature = "server")]
mod remote_host;
mod remote_pty;
mod state;
mod subprocess_cleanup;
mod tail_backoff;
mod tray;
mod usage;
#[cfg(feature = "voice")]
mod voice;
mod webview2_check;
mod window_state;
mod window_work;

use std::path::{Path, PathBuf};

/// RAII holder for the running IPC server + its discovery file. Tauri's
/// managed-state container drops both on shutdown, ensuring the socket
/// file is unlinked and `app.json` is removed.
struct IpcGuard {
    _server: ipc::IpcServer,
    _file: app_info::AppInfoFile,
}

/// RFC 3339 / ISO 8601 timestamp builder for the discovery file's
/// `started_at`. `chrono` is already a workspace dep (used elsewhere
/// in this file), so we just delegate.
fn chrono_iso_now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Other live Claudette processes likely running against the same
/// database. We do **not** block the second launch — multi-instance dev is
/// a supported workflow — but two processes against the same SQLite file
/// is the most plausible origin of cross-session message bleed-through
/// (insert paths race on `chat_messages.chat_session_id`, transcript
/// JSONLs in `~/.claude/projects/<encoded-cwd>/<sid>.jsonl` interleave).
///
/// `scripts/dev.sh` drops `${TMPDIR}/claudette-dev/<pid>.json` when it
/// launches; we scan that directory and cross-reference with the live
/// process table. Stale files from crashed dev runs are ignored (PID not
/// alive).
///
/// Two callers: [`warn_if_concurrent_dev_instance`], so a postmortem can
/// start from "two PIDs were alive at the same time" rather than guessing,
/// and the orphaned-workflow sweep, which must not rewrite rows a peer may
/// still own.
///
/// Note the coverage this gives. A peer is only visible if it wrote a
/// discovery file, which means `dev.sh` launches and nothing else — two
/// *release* builds against one database produce an empty result here. An
/// empty return means "no peer we can see", not "no peer".
pub(crate) fn live_peer_instances(db_path: &Path) -> Vec<PeerInstance> {
    peer_instances_in(
        &std::env::temp_dir().join("claudette-dev"),
        db_path,
        dev_launcher_pid(),
    )
}

/// PID of the `scripts/dev.sh` shell that launched us, when there is one.
///
/// That shell writes the discovery file, stays alive for the whole session,
/// and its PID is what the file records — so without excluding it, a dev build
/// counts its own launcher as a live peer sharing its database and skips its
/// own orphaned-workflow sweep. The launcher exports this so we can tell "my
/// launcher" from "somebody else's instance"; the two are indistinguishable
/// from the file's contents alone, since they legitimately share a data dir.
fn dev_launcher_pid() -> Option<u32> {
    std::env::var("CLAUDETTE_DEV_LAUNCHER_PID")
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The scan itself, with the discovery directory and launcher PID injected.
///
/// Split out from [`live_peer_instances`] so it can be tested against a
/// fixture directory: this result now gates a database mutation (the
/// orphaned-workflow sweep), not just a log line, so a false "no peers"
/// has consequences beyond a missing warning. The launcher PID is a parameter
/// rather than an environment read for the same reason — a test must be able
/// to set it without mutating process-global state.
fn peer_instances_in(dir: &Path, db_path: &Path, launcher_pid: Option<u32>) -> Vec<PeerInstance> {
    use std::fs;

    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let our_pid = std::process::id();
    let our_data_dir = db_path.parent().map(normalize_dev_data_dir);
    let mut peers: Vec<PeerInstance> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(pid) = parsed.get("pid").and_then(|v| v.as_u64()) else {
            continue;
        };
        let pid = pid as u32;
        if pid == our_pid || Some(pid) == launcher_pid {
            continue;
        }
        if !is_pid_alive(pid) {
            continue;
        }
        let cwd = parsed
            .get("cwd")
            .and_then(|v| v.as_str())
            .unwrap_or("(unknown)")
            .to_string();
        let peer_data_dir = parsed
            .get("claudette_data_dir")
            .and_then(|v| v.as_str())
            .map(Path::new)
            .map(normalize_dev_data_dir);
        if peer_data_dir.is_some() && peer_data_dir != our_data_dir {
            continue;
        }
        peers.push(PeerInstance {
            pid,
            cwd,
            data_dir: peer_data_dir,
        });
    }

    peers
}

/// A live Claudette process that may be sharing our database.
pub(crate) struct PeerInstance {
    pid: u32,
    cwd: String,
    data_dir: Option<PathBuf>,
}

fn warn_if_concurrent_dev_instance(peers: &[PeerInstance], db_path: &Path) {
    let our_pid = std::process::id();
    for peer in peers {
        // `scripts/dev.sh` records the effective `CLAUDETTE_DATA_DIR` in its
        // discovery file, so `peer_instances_in` has already dropped peers
        // that are clearly isolated (a `--new` / `--clone` sandbox) and the
        // launcher shell itself. Discovery files written before that key
        // existed do not carry it; those still count, because legacy dev
        // launches shared the default DB by construction.
        tracing::warn!(
            target: "claudette::startup",
            our_pid,
            peer_pid = peer.pid,
            peer_cwd = %peer.cwd,
            peer_data_dir = peer.data_dir.as_ref().map(|p| p.display().to_string()),
            our_db_path = %db_path.display(),
            "another Claudette dev instance is alive — if it's running \
             against the same DB, concurrent SQLite writers can cross-pollute \
             chat_messages rows and corrupt resumed Claude CLI transcripts"
        );
    }
}

fn normalize_dev_data_dir(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| normalize_path_lexically(path))
}

fn normalize_path_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    // `kill(pid, 0)` is the standard "is this PID alive?" probe — it
    // performs the permission check without sending a signal. EPERM
    // means the process exists but we're not allowed to signal it
    // (still alive); only ESRCH means it's gone.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if r == 0 {
        return true;
    }
    // Read errno via `std::io::Error::last_os_error` rather than
    // platform-specific `__error` / `__errno_location` symbols — keeps
    // the helper portable across macOS and Linux without a second
    // cfg-split.
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(not(unix))]
fn is_pid_alive(_pid: u32) -> bool {
    // Windows has its own ergonomics for liveness probing
    // (`OpenProcess` + `GetExitCodeProcess`). The dev-launcher
    // discovery file is currently only written on macOS/Linux by
    // `scripts/dev.sh`, so until the launcher gains a Windows
    // analog populated discovery files won't appear here. Return
    // `false` so any stray stale file (e.g. from a copied home
    // directory) doesn't trigger a "another dev instance is alive"
    // warning for a PID that isn't actually running. A real
    // Windows probe can replace this when the launcher does.
    false
}

/// Install a panic hook that emits the panic through `tracing` (so it
/// lands in the daily log file) and then delegates to the previously
/// registered hook (the default `Backtrace::capture` + stderr banner).
/// One hook covers every `tokio::spawn` and `std::thread::spawn` task —
/// `set_hook` is process-global.
///
/// Captured fields:
/// - `panic`     — the panic payload (`PanicHookInfo::payload()`).
/// - `location`  — `file:line:col` so postmortems start on the right line.
/// - `thread`    — `Thread::current().name().unwrap_or("unnamed")`.
/// - `backtrace` — `std::backtrace::Backtrace::force_capture()`. We
///   force here because the panic-hook contract is "this is the one
///   chance to record a useful trace"; the per-process `RUST_BACKTRACE`
///   env var only governs the *default* hook's printout.
fn install_tracing_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let backtrace = std::backtrace::Backtrace::force_capture();

        tracing::error!(
            target: "claudette::panic",
            panic = %payload,
            location = %location,
            thread = %thread,
            backtrace = %backtrace,
            "thread panicked"
        );

        // Delegate to the default hook last so its stderr banner
        // shows up *after* our structured event, keeping the file
        // log's ordering intuitive (event then trailer).
        prev(info);
    }));
}

#[cfg(target_os = "macos")]
use tauri::Emitter;
use tauri::Manager;

use claudette::db::Database;

// Accelerator for the "Close Window" menu item on macOS.
//
// We intentionally do NOT use the platform default (`CmdOrCtrl+W`) here —
// that would let the macOS native menu catch the key before the webview
// does, which prevents the terminal's `Cmd+W = close pane` shortcut from
// ever firing. Using `Cmd+Shift+W` for close-window matches iTerm2 /
// Safari / Chrome conventions, and leaves `Cmd+W` free to reach xterm.
//
// `macos_close_window_accelerator_does_not_shadow_terminal_close` in the
// tests below locks in this invariant.
#[cfg(target_os = "macos")]
const MACOS_CLOSE_WINDOW_ACCELERATOR: &str = "CmdOrCtrl+Shift+W";

// URLs for the macOS Help submenu — mirrored from the TS side's single
// source of truth at `src/ui/src/helpUrls.ts`. Update both together
// when any of these change. The frontend Help menu and Settings → Help
// section import the matching constants from that file.
#[cfg(target_os = "macos")]
const HELP_DOCS_URL: &str = "https://utensils.io/claudette/getting-started/installation/";
#[cfg(target_os = "macos")]
const HELP_RELEASE_URL_BASE: &str = "https://github.com/utensils/claudette/releases/tag/";
#[cfg(target_os = "macos")]
const HELP_ISSUES_URL: &str =
    "https://github.com/utensils/claudette/issues/new?template=bug_report.md";

// Map a `CARGO_PKG_VERSION` string to the GitHub Release tag that actually
// exists for that build. Nightly versions stamped by `.github/workflows/nightly.yml`
// (`${NEXT_MINOR}-dev.${COMMITS}.g${SHORT}`) all resolve to the rolling `nightly`
// tag; stable versions get `v<version>`. Mirrors `releaseTagFor` in
// `src/ui/src/helpUrls.ts` — update both together.
#[cfg(target_os = "macos")]
fn release_tag_for(version: &str) -> String {
    if version.contains("-dev.") {
        "nightly".to_string()
    } else {
        format!("v{version}")
    }
}

fn main() {
    // Snapshot the launchd-provided env BEFORE any other code can
    // mutate it. Used by claudette::env::shell_env's diff logic to
    // forward only vars the user's shell init *added* on top of
    // launchd's baseline. Subsequent code in main() and setup hooks
    // freely mutates env without affecting this snapshot.
    {
        // Use `vars_os()` + lossy conversion rather than `vars()`: the
        // latter panics if any env key/value is not valid UTF-8 (possible
        // on Unix), which would crash the GUI at launch for users with
        // non-UTF8 env entries. The shell-env diff only needs string keys
        // for comparison, so a lossy snapshot is fine here.
        let snapshot: std::collections::BTreeMap<String, String> = std::env::vars_os()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();
        claudette::env::set_launch_env_snapshot(snapshot);
    }

    // Install the rustls crypto provider before any TLS usage. Both
    // aws-lc-rs and ring are active (tauri-plugin-updater pulls in ring),
    // so rustls cannot auto-detect — we must pick one explicitly.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // Subsidiary entry points run as short-lived child processes
    // (Claude CLI's stdio MCP grandchild, command hooks, the embedded
    // claudette-server). They need `tracing::*` events for their
    // own error paths, but NOT the GUI's heavy init: opening the
    // SQLite DB to read `diagnostics.log_level`, creating the rolling
    // file appender at `~/.claudette/logs/`, and walking the
    // retention sweep would all be wasted work for processes that
    // exit in milliseconds, and N children writing to the same
    // daily file would contend on the appender's internal lock.
    //
    // We dispatch them FIRST and pin them to a stderr-only
    // subscriber so their `tracing::error!`s still reach the
    // parent's captured stderr. The parent's daily file log
    // covers the GUI side; child diagnostics show up in the
    // parent's stderr capture and / or the agent's transcript.
    let args: Vec<String> = std::env::args().collect();
    let child_mode = args.iter().find_map(|a| match a.as_str() {
        #[cfg(feature = "server")]
        "--server" => Some("--server"),
        "--agent-mcp" => Some("--agent-mcp"),
        "--agent-hook" => Some("--agent-hook"),
        _ if claude_teammate_bridge::is_send_chat_launch(&args) => Some("--claudette-send-chat"),
        _ if claude_teammate_bridge::is_teammate_launch(&args) => Some("--claude-teammate-bridge"),
        _ => None,
    });
    if let Some(mode) = child_mode {
        let _log_handle = claudette::logging::init_stderr_only();
        let rt = tokio::runtime::Runtime::new().expect("Failed to create tokio runtime");
        match mode {
            #[cfg(feature = "server")]
            "--server" => rt.block_on(async {
                if let Err(e) =
                    claudette_server::run(claudette_server::ServerOptions::default()).await
                {
                    tracing::error!(target: "claudette::startup", error = %e, "embedded claudette-server exited with error");
                    std::process::exit(1);
                }
            }),
            "--agent-mcp" => rt.block_on(async {
                if let Err(e) = claudette::agent_mcp::server::run_stdio().await {
                    tracing::error!(target: "claudette::startup", error = %e, "agent-mcp child exited with error");
                    std::process::exit(1);
                }
            }),
            "--agent-hook" => rt.block_on(async {
                if let Err(e) = claudette::agent_mcp::hook::run_stdin().await {
                    tracing::error!(target: "claudette::startup", error = %e, "agent-hook child exited with error");
                    std::process::exit(1);
                }
            }),
            "--claudette-send-chat" => rt.block_on(async {
                if let Err(e) = claude_teammate_bridge::run_send_chat_from_args(args).await {
                    tracing::error!(target: "claudette::startup", error = %e, "claudette send-chat child exited with error");
                    eprintln!("claudette send-chat failed: {e}");
                    std::process::exit(1);
                }
            }),
            "--claude-teammate-bridge" => rt.block_on(async {
                if let Err(e) = claude_teammate_bridge::run_from_args(args).await {
                    tracing::error!(target: "claudette::startup", error = %e, "claude teammate bridge exited with error");
                    eprintln!("claude teammate bridge failed: {e}");
                    std::process::exit(1);
                }
            }),
            _ => unreachable!("child_mode is one of the matched arms"),
        }
        return;
    }

    if let Some(result) = boot_probation::run_helper_from_args(&args) {
        if let Err(e) = result {
            eprintln!("boot rollback helper failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    // GUI path. Heavy init runs only here, after we've ruled out the
    // subsidiary entry points above.
    //
    // Tracing is brought up before plugin discovery and DB open so
    // their `tracing::info!`/`warn!` events land in the log file. The
    // handle is held for the whole `main` so the non-blocking file
    // appender's worker thread flushes pending writes on process
    // exit. Errors here are non-fatal: stderr-only logging still
    // covers us.
    //
    // Resolving the DB path once up-front lets us thread the
    // persisted `diagnostics.log_level` override into
    // `init_with_override` before the subscriber is built. Cheap
    // call: `dirs::data_dir()` is a syscall pair on macOS / a
    // registry read on Windows.
    let early_data_dir = claudette::path::data_dir();
    let early_db_path = early_data_dir.join("claudette.db");
    let persisted_log_level = commands::diagnostics::read_persisted_log_level(&early_db_path);
    let _log_handle = claudette::logging::init_with_override(persisted_log_level.as_deref());

    // Panic hook — run after the subscriber is installed so the event
    // lands in the rolling log file (and the existing daily one).
    // We delegate to whatever hook was previously registered (the
    // default in our case) so terminals attached to a `cargo tauri dev`
    // run still see the standard stderr panic banner. The webview-side
    // counterpart of this hook lives in `src/ui/src/utils/log.ts`.
    install_tracing_panic_hook();

    // Windows only: if the WebView2 Runtime is missing, Tauri's webview
    // initialization would fail with a generic system error dialog and exit.
    // Probe the runtime registry up-front and show a native MessageBox with
    // a download link instead. No-op on macOS/Linux.
    webview2_check::ensure_installed();

    // Determine database and worktree paths. Reuse the values resolved
    // above for the persisted-log-level read so the two never drift.
    let data_dir = early_data_dir;
    let db_path = early_db_path;
    let _ = boot_probation::record_boot_stage(
        &data_dir,
        boot_probation::BootStage::ProcessStarted,
        None,
    );

    // Stamp the resolved primary paths so a multi-instance dev session
    // can be reconstructed from the log file alone — knowing which DB
    // and worktree base each PID was holding is the first question
    // when investigating cross-session contamination.
    tracing::info!(
        target: "claudette::startup",
        pid = std::process::id(),
        data_dir = %data_dir.display(),
        db_path = %db_path.display(),
        "claudette paths resolved"
    );

    // Heuristic warning when another live Claudette dev process appears
    // to be running against this same DB path. Tauri's GUI build does
    // not enforce single-instance (multi-instance is intentional for
    // dev work), but two processes against the same SQLite file is the
    // most plausible source of cross-session message bleed-through.
    // The dev launcher (`scripts/dev.sh`) drops a discovery file at
    // `${TMPDIR}/claudette-dev/<pid>.json` we can scan here.
    let peer_instances = live_peer_instances(&db_path);
    warn_if_concurrent_dev_instance(&peer_instances, &db_path);

    // Ensure DB exists and migrations are applied. Stamp the install date on
    // first-ever startup so lifetime stats ("days using Claudette") have an
    // anchor. Errors here are non-fatal — downstream code re-opens the DB.
    if let Ok(db) = Database::open(&db_path)
        && db.get_app_setting("install_date").ok().flatten().is_none()
    {
        let now = chrono::Utc::now().to_rfc3339();
        let _ = db.set_app_setting("install_date", &now);
    }
    // Nothing in this process can be creating a factory workspace yet (no
    // window, IPC socket or remote session is up), so a hold found now was
    // left by a crash. Skipped when a peer instance shares the database, as
    // the sweep below is: the hold may be its live one. One short write; a
    // hold left in place lapses after a day.
    if peer_instances.is_empty() {
        let _ = claudette::factory::workspace_hold::clear_at_startup(&db_path);
    }

    // Resolve `Workflow` activities that a previous app session left mid-run.
    // Background tasks live inside the Claude CLI process and none survive a
    // restart, so anything still marked in-flight here belongs to a run that
    // can never report again. Left alone, each one pins a status pill above
    // the composer on every reload, forever. Non-fatal: a failure here costs
    // a stale pill, not a broken boot.
    //
    // Skipped when a peer instance is alive, because the inference above
    // ("nothing can still be running") only holds for a process lifecycle we
    // own. A peer may be running workflows against this same database right
    // now, and sweeping them to `stopped` would blank a live run's pill the
    // next time that instance re-hydrates from disk.
    //
    // The asymmetry is what makes skipping the right default: not sweeping
    // leaves a stale pill — the status quo this fix targets, recoverable on
    // the next clean start — whereas sweeping wrongly blanks a run that is
    // genuinely in flight.
    //
    // This does not close the hole, and is not meant to read as if it does:
    // peers are discovered through `scripts/dev.sh` discovery files, so two
    // *release* builds sharing a database remain undetectable here. That
    // configuration is already documented as unsupported for worse reasons —
    // concurrent SQLite writers cross-pollute `chat_messages` and corrupt
    // resumed CLI transcripts, per the warning above.
    if peer_instances.is_empty() {
        if let Ok(db) = Database::open(&db_path) {
            match db.resolve_orphaned_workflow_activities() {
                Ok(0) => {}
                Ok(count) => tracing::info!(
                    target: "claudette::chat",
                    count,
                    "resolved orphaned workflow activities from a previous session"
                ),
                Err(e) => tracing::warn!(
                    target: "claudette::chat",
                    error = %e,
                    "failed to resolve orphaned workflow activities"
                ),
            }
        }
    } else {
        tracing::info!(
            target: "claudette::chat",
            peer_count = peer_instances.len(),
            "skipped resolving orphaned workflow activities — a peer instance \
             is alive and may own runs that are still in flight"
        );
    }

    // Load worktree base dir from settings, or use default.
    let worktree_base_dir = {
        let default = claudette::path::claudette_home().join("workspaces");
        if let Ok(db) = Database::open(&db_path) {
            db.get_app_setting("worktree_base_dir")
                .ok()
                .flatten()
                .map(PathBuf::from)
                .unwrap_or(default)
        } else {
            default
        }
    };

    // Initialize plugin registry: seed bundled plugins, then discover.
    let plugin_dir = claudette::path::claudette_home().join("plugins");
    let _ = std::fs::create_dir_all(&plugin_dir);
    let seed_warnings = claudette::plugin_runtime::seed::seed_bundled_plugins(&plugin_dir);
    for warning in &seed_warnings {
        tracing::warn!(target: "claudette::plugin", "{warning}");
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

    // Hydrate the registry's in-memory state (globally disabled plugins,
    // user setting overrides) from app_settings so the very first call
    // after startup reflects what the user configured previously. Any
    // failure here is non-fatal: the registry just runs with defaults.
    if let Ok(db) = Database::open(&db_path) {
        // One-shot migration from the old global `auto_allow` /
        // `auto_trust` toggles. The old toggles were footguns: a
        // single click bypassed direnv's / mise's per-path safety for
        // *every* future workspace on the machine. The new model keeps
        // mise scoped per repo and direnv scoped per approved .envrc
        // content digest.
        //
        // Idempotent: once the legacy keys are removed, subsequent
        // startups skip this branch entirely. We don't write a "ran"
        // marker — the source-key absence IS the marker.
        migrate_legacy_env_provider_trust(&db);

        plugins.hydrate_from_db(&db);
    }

    let sweep_trash_base = peer_instances.is_empty().then(|| worktree_base_dir.clone());
    let app_state = state::AppState::new(db_path.clone(), worktree_base_dir, plugins);

    let remote_manager = remote::RemoteConnectionManager::new();
    let mcp_supervisor = std::sync::Arc::new(claudette::mcp_supervisor::McpSupervisor::new());

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .manage(app_state)
        .manage(remote_manager)
        .manage(relay_ui::RelayUiState::default())
        .manage(relay_people::RelayPeopleState::default())
        .manage(presence::PresenceState::default())
        .manage(mcp_supervisor)
        .manage(claudette::process_watch::ChildProcessWatch::default());
    #[cfg(feature = "server")]
    {
        builder = builder.manage(relay_host::RelayHostState::default());
    }

    // Custom app menu (macOS only): replace the default Quit item (which
    // calls NSApp.terminate() immediately) with one we can intercept to
    // confirm quit when agents are running.
    //
    // Built with the `*Builder` API and applied via `app.set_menu()` from
    // `.setup()` rather than the `.menu(|app| ...)` configuration closure.
    // Tauri's `.menu(...)` path appears to register the resulting menu in
    // a way that triggers AppKit's auto-detection of a Help submenu (which
    // injects a Spotlight-style search field into it); building inside
    // `setup` and calling `set_menu` directly skips that registration. See
    // `../aethon/src-tauri/src/commands/extensions.rs` for the same
    // pattern in another Tauri 2 project where the Help menu renders
    // search-field-free.
    #[cfg(target_os = "macos")]
    {
        builder = builder.on_menu_event(|app, event| {
            if event.id().as_ref() == "help-keyboard-shortcuts" {
                // Bring the window forward and emit a frontend-handled event;
                // the modal lives in React so we can't open it directly here.
                tray::show_and_focus(app);
                let _ = app.emit("menu://show-keyboard-shortcuts", ());
            } else if event.id().as_ref() == "help-changelog" {
                // Deep-link to the GitHub Release page for the running
                // version. Stable URL — doesn't depend on CHANGELOG.md
                // anchor formatting (which embeds the release date).
                let url = format!(
                    "{}{}",
                    HELP_RELEASE_URL_BASE,
                    release_tag_for(env!("CARGO_PKG_VERSION"))
                );
                if let Err(e) = commands::shell::opener::open(&url) {
                    tracing::warn!(target: "claudette::ui", url = %url, error = %e, "failed to open changelog URL");
                }
            } else if event.id().as_ref() == "help-open-docs" {
                // Deep-link into the Getting Started page so all three
                // Help surfaces (sidebar, Settings, macOS menu) land
                // users in the same place. Single source of truth for
                // the URL is `HELP_DOCS_URL` (mirrored in TS at
                // `src/ui/src/helpUrls.ts`).
                if let Err(e) = commands::shell::opener::open(HELP_DOCS_URL) {
                    tracing::warn!(target: "claudette::ui", url = HELP_DOCS_URL, error = %e, "failed to open docs URL");
                }
            } else if event.id().as_ref() == "help-report-issue" {
                // GitHub issue tracker. Mirrors Aethon's "Report an
                // Issue…" item — gives users a one-click path to file a
                // bug report.
                if let Err(e) = commands::shell::opener::open(HELP_ISSUES_URL) {
                    tracing::warn!(target: "claudette::ui", url = HELP_ISSUES_URL, error = %e, "failed to open issues URL");
                }
            } else if event.id().as_ref() == "zoom-in" {
                let _ = app.emit("zoom-in", ());
            } else if event.id().as_ref() == "zoom-out" {
                let _ = app.emit("zoom-out", ());
            } else if event.id().as_ref() == "reset-zoom" {
                let _ = app.emit("reset-zoom", ());
            } else if event.id().as_ref() == "open-settings" {
                tray::show_and_focus(app);
                let _ = app.emit("open-settings", ());
            } else if event.id().as_ref() == "close-window" {
                // Route to the existing CloseRequested flow so the
                // macOS "hide instead of quit" logic in
                // on_window_event stays in one place.
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.close();
                }
            } else if event.id().as_ref() == "quit-app" {
                let state = app.state::<state::AppState>();
                let running = state
                    .agents
                    .try_read()
                    .map_or(true, |a| tray::has_running_agents(&a));
                if running {
                    let handle = app.clone();
                    {
                        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
                        handle
                            .dialog()
                            .message("Agents are still running. Quit anyway?")
                            .title("Quit Claudette")
                            .buttons(MessageDialogButtons::OkCancelCustom(
                                "Quit".into(),
                                "Cancel".into(),
                            ))
                            .show(move |confirmed| {
                                if confirmed {
                                    handle.exit(0);
                                }
                            });
                    }
                } else {
                    app.exit(0);
                }
            }
        });
    }

    let builder = doc_protocol::register(builder, db_path.clone());

    let builder = builder
        .setup(move |app| {
            let boot_state = std::sync::Arc::clone(
                &app.state::<state::AppState>().boot_probation,
            );
            boot_probation::show_pending_report(app.handle(), &data_dir);
            boot_probation::start_monitor(app.handle().clone(), boot_state, data_dir.clone());
            commands::chat::child_runs::reconcile_on_start(app.handle());
            doc_protocol::init_availability(app.handle());
            if let Some(trash_base) = sweep_trash_base {
                tauri::async_runtime::spawn(claudette::git::sweep_worktree_trash(trash_base));
            }

            // Start mDNS browser to discover nearby claudette-server instances.
            if let Err(e) = mdns::start_mdns_browser(app.handle()) {
                tracing::warn!(target: "claudette::mdns", error = %e, "failed to start browser");
            }
            // Relayed sessions: only when the relay is enabled and this
            // device is enrolled (#1119, D52).
            relay_ui::spawn_if_enabled(app.handle().clone());

            // Discover `claude --help` flags BEFORE the first turn can fire,
            // so user-toggled flags from Settings are honoured even on a
            // turn started in the first ~100ms after launch. We block_on
            // here (rather than spawn) because:
            //   - `claude --help` returns in ~50-100ms typically;
            //   - the alternative (spawn) leaves a race where send_chat_message
            //     hits the `Loading` arm in `cached_claude_flag_defs` and
            //     silently delivers `extra_claude_flags = Vec::new()`.
            // The existing `Loading` arm in `list_claude_flags` and
            // `cached_claude_flag_defs` stays as a defensive belt against
            // any future async-init regression.
            let flag_defs_handle =
                std::sync::Arc::clone(&app.state::<state::AppState>().claude_flag_defs);
            tauri::async_runtime::block_on(async move {
                match claudette::claude_help::discover_claude_flags().await {
                    Ok(defs) => {
                        let mut guard = flag_defs_handle.write().await;
                        *guard = state::ClaudeFlagDiscovery::Ok(defs);
                    }
                    Err(msg) => {
                        tracing::warn!(target: "claudette::startup", error = %msg, "claude-flags discovery failed");
                        let mut guard = flag_defs_handle.write().await;
                        *guard = state::ClaudeFlagDiscovery::Err(msg);
                    }
                }
            });

            // macOS native menu — built and applied here (rather than via
            // tauri::Builder::menu) so AppKit doesn't auto-promote the
            // "Help" submenu to its built-in help-search behavior. See
            // the comment block above the `on_menu_event` handler for
            // the full rationale.
            #[cfg(target_os = "macos")]
            {
                use tauri::menu::{
                    MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder,
                };
                let app_handle = app.handle();
                let app_menu = SubmenuBuilder::new(app_handle, "Claudette")
                    .item(&PredefinedMenuItem::about(app_handle, None, None)?)
                    .separator()
                    .item(
                        &MenuItemBuilder::with_id("open-settings", "Settings...")
                            .accelerator("CmdOrCtrl+,")
                            .build(app_handle)?,
                    )
                    .separator()
                    .item(&PredefinedMenuItem::services(app_handle, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::hide(app_handle, None)?)
                    .item(&PredefinedMenuItem::hide_others(app_handle, None)?)
                    .item(&PredefinedMenuItem::show_all(app_handle, None)?)
                    .separator()
                    .item(
                        &MenuItemBuilder::with_id("quit-app", "Quit Claudette")
                            .accelerator("CmdOrCtrl+Q")
                            .build(app_handle)?,
                    )
                    .build()?;
                let edit_menu = SubmenuBuilder::new(app_handle, "Edit")
                    .item(&PredefinedMenuItem::undo(app_handle, None)?)
                    .item(&PredefinedMenuItem::redo(app_handle, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::cut(app_handle, None)?)
                    .item(&PredefinedMenuItem::copy(app_handle, None)?)
                    .item(&PredefinedMenuItem::paste(app_handle, None)?)
                    .item(&PredefinedMenuItem::select_all(app_handle, None)?)
                    .build()?;
                let view_menu = SubmenuBuilder::new(app_handle, "View")
                    .item(
                        &MenuItemBuilder::with_id("zoom-in", "Zoom In")
                            .accelerator("CmdOrCtrl+Equal")
                            .build(app_handle)?,
                    )
                    .item(
                        &MenuItemBuilder::with_id("zoom-out", "Zoom Out")
                            .accelerator("CmdOrCtrl+Minus")
                            .build(app_handle)?,
                    )
                    .separator()
                    .item(
                        &MenuItemBuilder::with_id("reset-zoom", "Actual Size")
                            .accelerator("CmdOrCtrl+Shift+0")
                            .build(app_handle)?,
                    )
                    .build()?;
                // Custom Close Window item. We can't use
                // `PredefinedMenuItem::close_window` because it bakes in
                // Cmd+W on macOS, which would shadow the terminal's
                // `Cmd+W = close pane` shortcut — the OS menu would catch
                // the key before the webview saw it.
                let window_menu = SubmenuBuilder::new(app_handle, "Window")
                    .item(&PredefinedMenuItem::minimize(app_handle, None)?)
                    .item(&PredefinedMenuItem::maximize(app_handle, None)?)
                    .item(
                        &MenuItemBuilder::with_id("close-window", "Close Window")
                            .accelerator(MACOS_CLOSE_WINDOW_ACCELERATOR)
                            .build(app_handle)?,
                    )
                    .separator()
                    .item(&PredefinedMenuItem::fullscreen(app_handle, None)?)
                    .build()?;
                // Help menu — two items, no auto-search. AppKit's
                // helpMenu auto-detection only fires when the menu is
                // attached via `tauri::Builder::menu(...)`; here we go
                // the `set_menu` route from setup, which skips that.
                // (Compare to ../aethon/src-tauri/src/commands/extensions.rs.)
                // The "What's New" item label embeds the running version
                // so users can see which release the link will open before
                // clicking. Built from `CARGO_PKG_VERSION` at compile time
                // so it tracks `Cargo.toml` (release-please source of truth).
                let whats_new_label = format!("What's New (v{})", env!("CARGO_PKG_VERSION"));
                let help_menu = SubmenuBuilder::new(app_handle, "Help")
                    .item(
                        &MenuItemBuilder::with_id("help-keyboard-shortcuts", "Keyboard Shortcuts…")
                            .accelerator("CmdOrCtrl+Slash")
                            .build(app_handle)?,
                    )
                    .item(
                        &MenuItemBuilder::with_id("help-changelog", whats_new_label.as_str())
                            .build(app_handle)?,
                    )
                    .separator()
                    .item(
                        &MenuItemBuilder::with_id("help-open-docs", "Claudette Documentation")
                            .build(app_handle)?,
                    )
                    .item(
                        &MenuItemBuilder::with_id("help-report-issue", "Report an Issue…")
                            .build(app_handle)?,
                    )
                    .build()?;
                let menu = MenuBuilder::new(app_handle)
                    .items(&[&app_menu, &edit_menu, &view_menu, &window_menu, &help_menu])
                    .build()?;
                app.set_menu(menu)?;
            }

            // Restore the main window before showing it. The window starts
            // hidden in tauri.conf.json so users never see the default
            // 1200x800/maximized placement flash before saved bounds apply.
            window_state::restore_main_window(app);

            // Register the UNUserNotificationCenter delegate and request
            // authorization. Replaces the old `mac-notification-sys`
            // integration (issue #736) — the previous crate spawned a
            // runloop-polling thread per toast that never got reaped, leaking
            // ~N² CPU. UNUserNotificationCenter is delegate-based and
            // OS-managed; per-workspace click routing is preserved via
            // `userInfo[workspace_id]` (see notification_macos.rs).
            //
            // Requires a code-signed bundle: scripts/dev.sh + release builds
            // both supply one. Bare `cargo tauri dev` will silently no-op
            // (logged as a warning) — switch to scripts/dev.sh for toasts.
            #[cfg(target_os = "macos")]
            notification_macos::init(app.handle().clone());

            // Start debug eval TCP server (dev builds only).
            #[cfg(debug_assertions)]
            commands::debug::start_debug_server(app.handle().clone());

            // Pre-warm the Claude Code User-Agent cache on a std thread
            // (tokio runtime may not be available during setup).
            std::thread::spawn(usage::warm_user_agent_cache_sync);

            // Pre-warm the shell-env cache. On Unix, this schedules
            // `$SHELL -l -i -c '<emit>'` — a NUL-delimited env dump via
            // `env -0` (or the fish equivalent) — on its own worker thread.
            // Calling the scheduler directly marks the probe as running before
            // setup continues, so immediate agent/terminal launches can await
            // it without racing the worker. On Windows this is a no-op.
            // Read user-supplied shell-env deny patterns from app_settings
            // so the very first probe already filters per the user's policy.
            let user_deny: Vec<String> = match claudette::db::Database::open(&db_path) {
                Ok(db) => db
                    .get_app_setting("shell_env:denylist")
                    .ok()
                    .flatten()
                    .map(|s| {
                        s.lines()
                            .map(str::to_string)
                            .filter(|l| !l.is_empty())
                            .collect()
                    })
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            claudette::env::prewarm_shell_env(user_deny);

            // Set up the system tray icon (respects tray_enabled setting).
            if let Err(e) = tray::setup_tray(app.handle()) {
                tracing::warn!(target: "claudette::tray", error = %e, "failed to setup tray");
            }

            // Start background SCM polling for PR status and CI checks.
            commands::scm::start_scm_polling(app.handle().clone());

            // Start the native agent scheduler. It rehydrates persisted
            // wakeups/routines on boot and dispatches overdue rows through
            // the same chat-send path as user-entered prompts.
            commands::scheduling::start_scheduler(app.handle().clone());
            commands::factory::supervisor::start(app.handle());
            commands::workflow::start_supervisor(app.handle());

            // Build the env-provider fs watcher now that the AppHandle
            // exists. On a change: invalidate the matching cache entry
            // and emit a Tauri event so the EnvPanel (and other
            // subscribers) can refetch without waiting for the next
            // spawn. If `notify` can't start (Linux inotify watch cap
            // hit, headless CI with no kernel support, etc.) we fall
            // back to pure lazy mtime invalidation.
            commands::env::setup_env_watcher(app.handle().clone());

            // Build the file-viewer fs watcher. Construction failure
            // here only disables realtime buffer refresh — file viewer
            // continues to work via the initial-load path. Same
            // fallback shape as the env watcher above.
            commands::files::watcher::setup_file_watcher(app.handle().clone());

            // One-time checkpoint-storage maintenance: legacy blob backfill
            // (#940 / #942), a retroactive purge of already-archived
            // workspaces' checkpoint snapshots (#1002), and a single
            // post-boot SQLite space reclaim that returns the pages both
            // freed. Each step is a one-shot gated by its own `app_settings`
            // marker, so this is a cheap no-op on subsequent boots.
            //
            // Wait for `boot_ok` before doing this maintenance. The updater's
            // boot-probation rollback window is 20s; draining a multi-GB
            // freelist can take far longer and can make foreground DB reads
            // wait on SQLite locks. Starting only after boot acknowledgement
            // keeps a healthy upgrade from being rolled back. Ordering
            // matters: the archived sweep runs between backfill and reclaim
            // so the single VACUUM reclaims both freelists in one rewrite.
            let maintenance_db_path = app.state::<state::AppState>().db_path.clone();
            let maintenance_boot =
                std::sync::Arc::clone(&app.state::<state::AppState>().boot_probation);
            tauri::async_runtime::spawn(async move {
                maintenance_boot.wait_until_acknowledged().await;
                if let Err(e) =
                    claudette::checkpoint_backfill::run_backfill(&maintenance_db_path).await
                {
                    tracing::warn!(
                        target: "claudette::db",
                        error = %e,
                        "checkpoint blob backfill failed; will retry on next launch"
                    );
                    return;
                }
                // Retroactive #1002 sweep of already-archived workspaces. A
                // failure here is non-fatal to the reclaim below (which still
                // has the backfill's freelist to drain), so log and continue
                // rather than return — the sweep retries on the next launch.
                if let Err(e) = claudette::checkpoint_backfill::run_archived_checkpoint_sweep(
                    &maintenance_db_path,
                )
                .await
                {
                    tracing::warn!(
                        target: "claudette::db",
                        error = %e,
                        "archived-workspace checkpoint sweep failed; will retry on next launch"
                    );
                }
                if let Err(e) = claudette::checkpoint_backfill::run_post_backfill_space_reclaim(
                    &maintenance_db_path,
                )
                .await
                {
                    tracing::warn!(
                        target: "claudette::db",
                        error = %e,
                        "checkpoint post-backfill space reclaim failed; will retry on next launch"
                    );
                }
            });

            commands::documents::spawn_startup_sweep(
                app.state::<state::AppState>().db_path.clone(),
                std::sync::Arc::clone(&app.state::<state::AppState>().boot_probation),
            );

            // Start the local IPC server the `claudette` CLI talks to.
            // Spawned async on the Tauri runtime; the resulting
            // `IpcServer` + discovery file are managed so they live for
            // the app's lifetime and `Drop` cleans up the socket on
            // shutdown.
            let ipc_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match ipc::IpcServer::start(ipc_app.clone()).await {
                    Ok(server) => {
                        let info = app_info::AppInfo {
                            pid: std::process::id(),
                            socket: server.socket.clone(),
                            token: server.token.clone(),
                            app_version: env!("CARGO_PKG_VERSION").to_string(),
                            started_at: chrono_iso_now(),
                        };
                        match app_info::AppInfoFile::write(&info) {
                            Ok(file) => {
                                tracing::info!(
                                    target: "claudette::ipc",
                                    socket = %server.socket,
                                    discovery = %app_info::app_info_path().display(),
                                    "listening"
                                );
                                ipc_app.manage(IpcGuard {
                                    _server: server,
                                    _file: file,
                                });
                            }
                            Err(e) => {
                                tracing::warn!(target: "claudette::ipc", error = %e, "failed to write app.json");
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(target: "claudette::ipc", error = %e, "failed to start");
                    }
                }
            });

            Ok(())
        })
        .on_page_load(|webview, load| {
            if webview.label() == "main" && load.event() == tauri::webview::PageLoadEvent::Started {
                webview.state::<state::AppState>().window_work.page_loads();
            }
        })
        .on_window_event(|window, event| {
            match event {
                tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => {
                    window_state::schedule_main_window_save(window.clone());
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    window_state::save_main_window_now(window);
                    // On macOS, Cmd+W always hides (standard behavior).
                    #[cfg(target_os = "macos")]
                    {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                    // On Linux, hide to tray only when agents are running;
                    // otherwise let the close proceed normally (quits the app).
                    #[cfg(not(target_os = "macos"))]
                    {
                        let state = window.app_handle().state::<state::AppState>();
                        let has_tray = state.tray_handle.lock().is_ok_and(|g| g.is_some());
                        // Fail closed: if the lock is contended, assume agents
                        // are running so we don't accidentally quit mid-task.
                        let running = state
                            .agents
                            .try_read()
                            .map_or(true, |a| tray::has_running_agents(&a));
                        if has_tray && running {
                            api.prevent_close();
                            let _ = window.hide();
                        }
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            // Devtools (webview inspector — Help → Open dev tools)
            commands::devtools::open_devtools,
            // Data
            commands::data::load_initial_data,
            window_work::report_window_work,
            // Boot-health probation
            commands::boot::boot_stage,
            commands::boot::boot_ok,
            // Repository
            commands::repository::add_repository,
            commands::repository::init_repository,
            commands::repository::update_repository_settings,
            commands::repository::relink_repository,
            commands::repository::remove_repository,
            commands::repository::get_repo_config,
            commands::repository::get_default_branch,
            commands::repository::list_git_remotes,
            commands::repository::list_git_remote_branches,
            commands::repository::reorder_repositories,
            commands::repository::set_setup_script_auto_run,
            commands::repository::set_archive_script_auto_run,
            commands::repository::update_repository_required_inputs,
            // Workspace
            commands::workspace::create_workspace,
            commands::review_state::list_review_changes,
            commands::review_workspace::create_review_workspace,
            commands::workspace::fork_workspace_at_checkpoint,
            commands::workspace::run_workspace_setup,
            commands::workspace::archive_workspace,
            commands::workspace_code_trust::allow_workspace_code,
            commands::workspace_code_trust::workspace_code_head,
            commands::workspace_code_trust::answer_allow_code_request,
            commands::workspace_sleep::sleep_workspace,
            commands::workspace_sleep::wake_workspace,
            commands::workspace::restore_workspace,
            commands::workspace::rename_workspace,
            commands::workspace::reorder_workspaces,
            commands::workspace::delete_workspace,
            commands::workspace::delete_workspaces_bulk,
            commands::workspace::cancel_workspaces_bulk,
            commands::workspace::generate_workspace_name,
            commands::workspace::refresh_branches,
            commands::workspace::refresh_workspace_branch,
            commands::workspace::discover_worktrees,
            commands::workspace::import_worktrees,
            commands::workspace::purge_stray_worktree,
            commands::storage::compute_storage_stats,
            commands::storage::compute_reclaimable_bytes_for_workspaces,
            commands::storage::scan_orphaned_worktrees,
            commands::storage::purge_orphaned_worktree,
            commands::workspace::open_workspace_in_terminal,
            commands::workspace::notify_workspace_selected,
            // Slash commands
            commands::slash_commands::list_slash_commands,
            commands::slash_commands::record_slash_command_usage,
            // Session additional directories (/add-dir, @add-dir)
            commands::session_dirs::list_session_additional_dirs,
            commands::session_dirs::add_session_additional_dir,
            commands::session_dirs::remove_session_additional_dir,
            commands::session_dirs::clear_session_additional_dirs,
            // Documents settings
            commands::documents_settings::documents_settings_get,
            commands::documents_settings::documents_set_enabled,
            commands::documents_settings::documents_set_cdn_allowlist,
            commands::documents_settings::documents_set_claude_artifacts_mode,
            // Pinned prompts
            commands::pinned_prompts::get_pinned_prompts,
            commands::pinned_prompts::list_pinned_prompts_in_scope,
            commands::pinned_prompts::create_pinned_prompt,
            commands::pinned_prompts::update_pinned_prompt,
            commands::pinned_prompts::delete_pinned_prompt,
            commands::pinned_prompts::reorder_pinned_prompts,
            // Files
            commands::files::listing::list_workspace_files,
            commands::files::workspace_ops::read_workspace_file,
            commands::files::workspace_ops::read_workspace_file_for_viewer,
            commands::files::workspace_ops::read_workspace_file_bytes,
            commands::files::workspace_ops::read_workspace_file_at_revision,
            commands::files::code_excerpt::read_workspace_code_excerpt,
            commands::files::workspace_ops::write_workspace_file,
            commands::files::workspace_ops::resolve_workspace_path,
            commands::files::workspace_ops::open_workspace_path,
            commands::files::workspace_ops::reveal_workspace_path,
            commands::files::workspace_ops::create_workspace_file,
            commands::files::workspace_ops::rename_workspace_path,
            commands::files::workspace_ops::trash_workspace_path,
            commands::files::workspace_ops::restore_workspace_path_from_trash,
            commands::files::attachments::save_attachment_bytes,
            commands::files::attachments::open_attachment_in_browser,
            commands::files::attachments::open_attachment_with_default_app,
            commands::files::attachments::copy_attachment_file_to_clipboard,
            commands::files::attachments::copy_image_to_clipboard,
            commands::files::watcher::watch_workspace_files,
            commands::files::watcher::unwatch_workspace_files,
            // Chat
            commands::chat::send::load_chat_history,
            commands::chat::send::load_chat_history_page,
            commands::chat::send::send_chat_message,
            commands::chat::send::steer_queued_chat_message,
            commands::chat::attachments::load_attachments_for_session,
            commands::chat::attachments::load_attachment_data,
            commands::chat::attachments::read_file_as_base64,
            commands::chat::conclusions::load_agent_conclusions_for_session,
            commands::chat::lifecycle::stop_agent,
            commands::chat::lifecycle::reset_agent_session,
            commands::chat::lifecycle::prepare_cross_harness_migration,
            commands::chat::interaction::clear_attention,
            commands::chat::interaction::submit_agent_answer,
            commands::chat::interaction::submit_agent_approval,
            commands::chat::interaction::submit_plan_approval,
            commands::chat::remote_control::get_claude_remote_control_status,
            commands::chat::remote_control::set_claude_remote_control,
            commands::chat::checkpoint::list_checkpoints,
            commands::chat::checkpoint::rollback_to_checkpoint,
            commands::chat::checkpoint::clear_conversation,
            commands::chat::checkpoint::save_turn_tool_activities,
            commands::chat::checkpoint::update_turn_tool_activity_progress,
            commands::chat::checkpoint::update_turn_agent_activity,
            commands::review_settings::get_review_settings,
            commands::review_settings::set_review_prompt,
            commands::review_settings::set_review_model,
            commands::review_settings::reset_review_settings,
            commands::subagent_model::resolve_subagent_model,
            commands::chat::checkpoint::resolve_stale_workflow_activities,
            commands::chat::checkpoint::load_completed_turns,
            commands::chat::session::list_chat_sessions,
            commands::chat::session::get_chat_session,
            commands::chat::subagents::get_subagent_runs,
            commands::chat::subagents::get_pending_subagent_controls,
            commands::chat::child_processes::list_chat_child_processes,
            commands::chat::child_runs::list_child_runs,
            commands::chat::child_runs::request_child_run_stop,
            commands::chat::session::create_chat_session,
            commands::chat::session::rename_chat_session,
            commands::chat::session::set_session_cli_invocation,
            commands::chat::session::reorder_chat_sessions,
            commands::chat::session::archive_chat_session,
            commands::chat::session::restore_chat_session,
            commands::chat::session::set_selected_chat_session,
            // Plan
            commands::plan::read_plan_file,
            // Agent-managed files (plans, memory, …)
            commands::agent_files::read_agent_managed_file,
            // Metrics
            commands::metrics::get_dashboard_metrics,
            commands::metrics::get_workspace_metrics_batch,
            commands::metrics::get_analytics_metrics,
            commands::metrics::get_usage_breakdown,
            commands::metrics::get_session_cost,
            commands::metrics::get_workspace_usage_totals,
            commands::metrics::get_metric_detail,
            // Diff
            commands::diff::load_diff_files,
            commands::diff::compute_workspace_merge_base,
            commands::diff::load_file_diff,
            commands::diff::revert_file,
            commands::diff::discard_file,
            commands::diff::stage_file,
            commands::diff::unstage_file,
            commands::diff::stage_files,
            commands::diff::unstage_files,
            commands::diff::discard_files,
            commands::diff::load_commit_file_diff,
            // Terminal
            commands::terminal::create_terminal_tab,
            commands::terminal::delete_terminal_tab,
            commands::terminal::ensure_claudette_terminal_tab,
            commands::terminal::list_terminal_tabs,
            commands::terminal::update_terminal_tab_order,
            commands::terminal::start_agent_task_tail,
            commands::terminal::stop_agent_task_tail,
            commands::terminal::stop_agent_background_task,
            // Native agent scheduling
            commands::scheduling::schedule_wakeup,
            commands::scheduling::create_cron_routine,
            commands::scheduling::update_scheduled_routine,
            commands::scheduling::list_scheduled_routines,
            commands::scheduling::delete_scheduled_routine,
            commands::scheduling::run_scheduled_routine,
            commands::scheduling::pause_scheduled_routine,
            commands::scheduling::resume_scheduled_routine,
            commands::scheduling::list_scheduled_task_runs,
            commands::bots::list_bots,
            commands::bots::get_bot,
            commands::bots::create_bot,
            commands::bots::update_bot,
            commands::bots::delete_bot,
            commands::bots::approve_repository_bot,
            commands::bots::revoke_repository_bot_approval,
            commands::workflow::start_bot_run,
            commands::workflow::stop_workflow_run,
            commands::workflow::answer_workflow_run,
            commands::workflow::get_workflow_run,
            commands::workflow::list_workflow_runs,
            commands::workflow::turn::get_workspace_turn,
            commands::workflow_definitions::list_workflow_definitions,
            commands::workflow_definitions::get_workflow_definition,
            commands::workflow_definitions::validate_workflow_definition,
            commands::workflow_definitions::create_workflow_definition,
            commands::workflow_definitions::update_workflow_definition,
            commands::workflow_definitions::delete_workflow_definition,
            commands::bundle::export_claudette_bundle,
            commands::bundle::preview_claudette_bundle_import,
            commands::bundle::apply_claudette_bundle_import,
            commands::bundle::write_bundle_file,
            commands::bundle::read_bundle_file,
            commands::factory::list_factories,
            commands::factory::get_factory,
            commands::factory::list_factory_tasks,
            commands::factory::list_factory_runs,
            commands::factory::list_factory_events,
            commands::factory::manage::create_factory,
            commands::factory::manage::get_recipe_for_new_factory,
            commands::factory::manage::validate_factory_recipe,
            commands::factory::lua_workflow::validate_lua_workflow,
            commands::factory::lua_workflow::simulate_lua_workflow,
            commands::factory::manage::get_factory_status,
            commands::factory::manage::get_factory_for_workspace,
            commands::factory::manage::update_factory_settings,
            commands::factory::manage::pause_factory,
            commands::factory::manage::resume_factory,
            commands::factory::manage::complete_factory,
            commands::factory::manage::archive_factory,
            commands::factory::manage::create_factory_task,
            commands::factory::manage::update_factory_task,
            commands::factory::manage::reorder_factory_backlog,
            commands::factory::manage::complete_factory_owner_action,
            commands::factory::manage::list_factory_events_page,
            commands::factory::manage::get_factory_usage,
            commands::factory::manage::link_factory_pr,
            commands::factory::insights::get_factory_insights,
            commands::factory::insights::get_factories_overview,
            commands::factory::insights::get_factory_overview,
            commands::factory::insights::get_factory_task_story,
            commands::factory::insights::get_factories_portfolio,
            commands::factory::insights::request_factory_task_changes,
            commands::factory::review_loop::get_factory_task_review_rounds,
            commands::factory::review_loop::answer_factory_review_loop,
            commands::factory::review_loop::set_factory_task_review_loop,
            commands::factory::recipes::get_default_factory_recipe,
            commands::factory::recipes::list_factory_builtin_briefs,
            commands::factory::recipes::list_factory_recipe_templates,
            commands::factory::recipes::save_factory_recipe_template,
            commands::factory::recipes::delete_factory_recipe_template,
            commands::factory::recipes::preview_factory_prompt,
            commands::factory::recipes::check_factory_recipe_prompts,
            commands::factory::stall::factory_run_nudge,
            commands::factory::stall::factory_run_stop,
            commands::factory::stall::factory_run_resume,
            commands::factory::recipes::factory_describe_review_loop,
            commands::factory::recipes::list_factory_builtin_recipe_templates,
            commands::factory::start::validate_factory_setup,
            commands::factory::start::factory_setup_estimate,
            commands::factory::proposals::get_factory_proposal,
            commands::factory::proposals::list_factory_proposals,
            commands::factory::proposals::dismiss_factory_proposal,
            commands::factory::proposals::clear_factory_proposal_refusal,
            commands::scheduling::list_scheduled_calendar,
            // PTY
            pty::spawn_pty,
            pty::write_pty,
            pty::resize_pty,
            pty::close_pty,
            pty::interrupt_pty_foreground,
            pty::detect_shell,
            // Settings
            // CLI install/uninstall (Settings → CLI)
            commands::cli::cli_status,
            commands::cli::install_cli_on_path,
            commands::cli::uninstall_cli_from_path,
            commands::settings::get_app_setting,
            commands::settings::set_app_setting,
            commands::settings::delete_app_setting,
            commands::settings::list_app_settings_with_prefix,
            commands::settings::list_user_themes,
            commands::settings::list_notification_sounds,
            commands::settings::list_system_fonts,
            commands::settings::play_notification_sound,
            commands::settings::run_notification_command,
            commands::settings::get_git_username,
            // Diagnostics — frontend log bridge, log dir surface,
            // persisted log-level override.
            commands::diagnostics::log_from_frontend,
            commands::diagnostics::get_log_dir,
            commands::diagnostics::open_log_dir,
            commands::diagnostics::get_diagnostics_settings,
            commands::diagnostics::set_log_level,
            commands::diagnostics::set_frontend_verbosity,
            commands::dialog::file_dialog_capability,
            commands::agent_backends::list_agent_backends,
            commands::agent_backends::auto_detect_agent_backends,
            commands::agent_backends::save_agent_backend,
            commands::agent_backends::set_agent_backend_runtime_harness,
            commands::agent_backends::delete_agent_backend,
            commands::agent_backends::save_agent_backend_secret,
            commands::agent_backends::refresh_agent_backend_models,
            commands::agent_backends::test_agent_backend,
            commands::agent_backends::launch_codex_login,
            commands::agent_backends::launch_antigravity_login,
            // Claude flags
            commands::claude_flags::list_claude_flags,
            commands::claude_flags::refresh_claude_flags,
            commands::claude_flags::get_claude_flag_state,
            commands::claude_flags::set_claude_flag_state,
            commands::claude_flags::clear_claude_flag_repo_override,
            commands::claude_flags::clear_claude_flag_global,
            // Updater
            commands::updater::check_for_updates_with_channel,
            commands::updater::install_pending_update,
            // Plugins
            commands::plugin::list_plugins,
            commands::plugin::list_plugin_catalog,
            commands::plugin::list_plugin_marketplaces,
            commands::plugin::install_plugin,
            commands::plugin::uninstall_plugin,
            commands::plugin::enable_plugin,
            commands::plugin::disable_plugin,
            commands::plugin::update_plugin,
            commands::plugin::update_all_plugins,
            commands::plugin::add_plugin_marketplace,
            commands::plugin::remove_plugin_marketplace,
            commands::plugin::update_plugin_marketplace,
            commands::plugin::load_plugin_configuration,
            commands::plugin::save_plugin_top_level_configuration,
            commands::plugin::save_plugin_channel_configuration,
            // Sound Packs (CESP)
            commands::cesp::cesp_fetch_registry,
            commands::cesp::cesp_list_installed,
            commands::cesp::cesp_install_pack,
            commands::cesp::cesp_update_pack,
            commands::cesp::cesp_delete_pack,
            commands::cesp::cesp_preview_sound,
            commands::cesp::cesp_play_for_event,
            // Shell Integration
            commands::shell::open_in_editor,
            commands::shell::open_url,
            // MCP
            commands::mcp::detect_mcp_servers,
            commands::mcp::save_repository_mcps,
            commands::mcp::load_repository_mcps,
            commands::mcp::delete_repository_mcp,
            commands::mcp::get_mcp_status,
            commands::mcp::ensure_and_validate_mcps,
            commands::mcp::reconnect_mcp_server,
            commands::mcp::set_mcp_server_enabled,
            // Apps
            commands::apps::detect_installed_apps,
            commands::apps::open_workspace_in_app,
            // Remote
            commands::remote::list_remote_connections,
            commands::remote::pair_with_server,
            commands::remote::connect_remote,
            commands::remote::disconnect_remote,
            commands::remote::remove_remote_connection,
            commands::remote::list_discovered_servers,
            commands::remote::add_remote_connection,
            commands::remote::send_remote_command,
            commands::remote::list_active_remote_connections,
            commands::remote::set_remote_auto_connect,
            // Relay
            commands::relay::relay_get_status,
            commands::relay::relay_start,
            commands::relay::relay_set_enabled,
            commands::relay::relay_set_url,
            commands::relay::relay_set_direct_connections,
            commands::relay::relay_clear_error,
            commands::relay::relay_sign_in_invite,
            commands::relay::relay_start_oidc,
            commands::relay::relay_redeem,
            commands::relay::relay_confirm_account,
            commands::relay::relay_cancel_flow,
            commands::relay::relay_create_ticket,
            commands::relay::relay_revoke_ticket,
            commands::relay::relay_approve_request,
            commands::relay::relay_deny_request,
            commands::relay::relay_revoke_device,
            commands::relay::relay_sign_out,
            commands::relay::relay_remove_here,
            commands::relay::relay_connect_device,
            commands::relay_stats::relay_path_stats,
            commands::relay_shares::relay_doc_share,
            commands::relay_shares::relay_doc_withdraw,
            commands::relay_shares::relay_doc_shares,
            commands::relay_shares::relay_received_docs,
            commands::relay_shares::relay_received_doc_get,
            commands::relay_shares::relay_received_doc_delete,
            commands::relay_people::relay_list_people,
            commands::relay_people::relay_person_fingerprint,
            commands::relay_people::relay_grant_person,
            commands::relay_people::relay_set_person_role,
            commands::relay_people::relay_remove_person,
            commands::relay_people::relay_end_session,
            commands::relay_people::relay_set_ask_before_join,
            commands::relay_people::relay_answer_join_request,
            commands::relay_people::relay_propose_invite_grant,
            commands::relay_people::relay_confirm_invite_grant,
            commands::relay_people::relay_dismiss_invite_proposal,
            commands::presence::presence_report_local,
            commands::presence::presence_leave_local,
            commands::relay_teams::relay_team_create,
            commands::relay_teams::relay_team_rename,
            commands::relay_teams::relay_team_leave,
            commands::relay_teams::relay_team_remove_member,
            commands::relay_teams::relay_team_share_device,
            commands::relay_teams::relay_team_invite_link,
            commands::relay_teams::relay_team_invite_account,
            commands::relay_teams::relay_team_redeem_link,
            commands::relay_teams::relay_team_accept_invite,
            commands::relay_teams::relay_team_decline_invite,
            commands::relay_teams::relay_contact_reverify,
            commands::relay_teams::relay_contact_compare_fingerprint,
            commands::relay_contacts::relay_team_inspect_link,
            commands::relay_contacts::relay_contact_forget_binding,
            commands::relay_contacts::relay_team_invite,
            commands::relay_contacts::relay_connect_contact,
            commands::relay_pages::relay_page_publish,
            commands::relay_pages::relay_page_republish,
            commands::relay_pages::relay_page_unpublish,
            commands::relay_pages::relay_pages,
            // Usage
            commands::usage::get_claude_code_usage,
            commands::usage::get_session_usage,
            commands::usage::get_account_usage,
            commands::usage::prefetch_codex_rate_limits,
            commands::usage::open_usage_settings,
            commands::usage::open_release_notes,
            // Auth
            commands::auth::get_claude_auth_status,
            commands::claude_accounts::list_claude_accounts,
            commands::claude_accounts::create_claude_account,
            commands::claude_accounts::rename_claude_account,
            commands::claude_accounts::delete_claude_account,
            commands::claude_accounts::get_repository_claude_accounts,
            commands::claude_accounts::set_repository_claude_accounts,
            commands::claude_accounts::get_workspace_claude_account,
            commands::claude_accounts::set_workspace_claude_account,
            commands::auth::claude_auth_login,
            commands::auth::submit_claude_auth_code,
            commands::auth::cancel_claude_auth_login,
            // SCM Plugins
            commands::scm::list_scm_providers,
            commands::scm::get_scm_provider,
            commands::repo_web::get_repo_web_url,
            commands::scm::set_scm_provider,
            commands::scm::load_scm_detail,
            commands::scm::scm_create_pr,
            commands::scm::scm_merge_pr,
            commands::scm::scm_refresh,
            commands::scm::list_repo_open_issues,
            commands::scm::list_repo_open_pull_requests,
            commands::scm::refresh_repo_scm_lists,
            commands::scm::create_workspace_scm_link,
            // Env-provider diagnostic UI
            commands::env::get_env_sources,
            commands::env::get_env_target_worktree,
            commands::env::prepare_workspace_environment,
            commands::env::reload_env,
            commands::env::set_env_provider_enabled,
            commands::env::list_env_provider_disabled,
            commands::env::run_env_trust,
            commands::env::get_host_env_flags,
            commands::env::list_shell_env,
            commands::env::set_shell_env_denylist,
            commands::env::set_shell_env_disabled,
            commands::env::reload_shell_env,
            // Claudette Lua plugins (SCM + env-provider) settings surface
            commands::plugins_runtime::list_claudette_plugins,
            commands::plugins_runtime::set_claudette_plugin_enabled,
            commands::plugins_runtime::set_claudette_plugin_setting,
            commands::plugins_runtime::set_claudette_plugin_repo_setting,
            commands::plugins_runtime::get_claudette_plugin_repo_settings,
            commands::plugins_runtime::reseed_bundled_plugins,
            // Built-in Claudette plugins (Rust-implemented agent surfaces)
            commands::plugins_runtime::list_builtin_claudette_plugins,
            commands::plugins_runtime::set_builtin_claudette_plugin_enabled,
            // Language-grammar plugins (TextMate grammars for chat/diff/editor)
            commands::grammars::list_language_grammars,
            commands::grammars::read_language_grammar,
            // Community registry — discover/install/uninstall third-party
            // themes/plugins/grammars from utensils/claudette-community.
            commands::community::community_registry_fetch,
            commands::community::community_install,
            commands::community::community_uninstall,
            commands::community::community_list_installed,
            commands::community::community_pending_reconsent,
            commands::community::community_grant_capabilities,
            // Voice providers
            commands::voice::voice_list_providers,
            commands::voice::voice_set_selected_provider,
            commands::voice::voice_set_provider_enabled,
            commands::voice::voice_prepare_provider,
            commands::voice::voice_remove_provider_model,
            commands::voice::voice_start_recording,
            commands::voice::voice_stop_and_transcribe,
            commands::voice::voice_cancel_recording,
            // Local server
            commands::remote::start_local_server,
            commands::remote::stop_local_server,
            commands::remote::reset_local_server_pairing,
            commands::remote::get_local_server_status,
            commands::share::list_local_server_devices,
            commands::share::set_local_server_device_role,
            commands::share::revoke_local_server_device,
            commands::share::set_local_server_pairing_role,
            doc_protocol::documents_availability,
            commands::documents::documents_search,
            commands::documents::documents_count,
            commands::documents::documents_facets,
            commands::documents::documents_decisions,
            commands::documents::documents_get,
            commands::documents::documents_get_version,
            commands::documents::documents_versions,
            commands::documents::documents_diff,
            commands::documents::documents_restore,
            commands::documents::documents_set_pinned,
            commands::documents::documents_set_archived,
            commands::documents::documents_update_meta,
            commands::documents::documents_accept,
            commands::documents::documents_export_file_name,
            commands::documents::documents_export_html,
            commands::documents::documents_open_in_browser,
            // Claudette Chat (app-level configuration & orchestration assistant)
            commands::app_chat::app_chat_get_state,
            commands::app_chat::app_chat_send_message,
            commands::app_chat::app_chat_stop,
            commands::app_chat::app_chat_reset,
            commands::app_chat::app_chat_submit_answer,
            commands::app_chat::app_chat_accept_factory_proposal,
            commands::app_chat::app_chat_dismiss_factory_proposal,
            // Debug (dev builds only — cfg-gated in commands/debug.rs)
            #[cfg(debug_assertions)]
            commands::debug::debug_eval_js,
            #[cfg(debug_assertions)]
            commands::debug::debug_eval_result,
            #[cfg(debug_assertions)]
            doc_protocol::debug_put_document,
        ]);

    builder
        .build(tauri::generate_context!())
        .expect("error while building Claudette")
        .run(shutdown_runtime_handler);
}

/// One-shot migration from the legacy global trust toggles
/// (`plugin:env-direnv:setting:auto_allow`,
/// `plugin:env-mise:setting:auto_trust`) to the current per-repo
/// trust model.
///
/// Idempotent. Subsequent startups find the source keys gone and
/// skip the branch — no "ran" marker is needed because the source-
/// key absence IS the marker. Migration semantics:
///
/// - Old key value is JSON-encoded (bool). We migrate ONLY when the
///   value is the literal string `"true"` — anything else (false,
///   absent, malformed) means the user wasn't actively opted in, so
///   the new "ask once per repo" default is the correct behavior
///   for them.
/// - For mise, every repository in the database gets
///   `repo:{id}:plugin:env-mise:setting:repo_trust = "\"allow\""`.
///   Repos created after the migration get the default ask flow.
/// - For direnv, the broad legacy `auto_allow` key is deleted without
///   writing `repo_trust`. Direnv trust is now content-aware and can
///   only auto-allow `.envrc` bodies whose SHA-256 digest was approved
///   through the current trust prompt.
/// - The legacy key is deleted regardless of value, so a future
///   debug session doesn't see ghost settings that have no effect.
fn migrate_legacy_env_provider_trust(db: &claudette::db::Database) {
    let migrations = [
        ("plugin:env-direnv:setting:auto_allow", "env-direnv"),
        ("plugin:env-mise:setting:auto_trust", "env-mise"),
    ];
    for (legacy_key, plugin_name) in migrations {
        let stored = match db.get_app_setting(legacy_key) {
            Ok(Some(value)) => value,
            _ => continue,
        };
        let opted_in = stored.trim() == "true";
        if opted_in && plugin_name == "env-mise" {
            match db.list_repositories() {
                Ok(repos) => {
                    for repo in repos {
                        let new_key =
                            format!("repo:{}:plugin:{}:setting:repo_trust", repo.id, plugin_name);
                        let _ = db.set_app_setting(&new_key, "\"allow\"");
                    }
                    tracing::info!(
                        target: "claudette::migration",
                        plugin = plugin_name,
                        "migrated legacy global trust toggle to per-repo repo_trust=allow"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        target: "claudette::migration",
                        plugin = plugin_name,
                        error = %err,
                        "could not list repositories to migrate trust setting"
                    );
                    // Bail without deleting the legacy key — better to
                    // retry next startup than to silently lose the
                    // user's opt-in state.
                    continue;
                }
            }
        }
        let _ = db.delete_app_setting(legacy_key);
    }
}

/// `RunEvent::Exit` is the last hook before the Tauri runtime tears down,
/// so anything Claudette spawned that we haven't already reaped will
/// re-parent to PID 1 (Unix) or be left running detached on the desktop
/// session (Windows) if we don't kill it here.
///
/// We treat PTY shells and persistent Claude CLI agents the same way: each
/// is a "root" whose entire descendant tree must die. `cargo-watch` and
/// similar tools deliberately put their grandchildren into a fresh
/// session/PG, so signaling the root's process group leaves them behind —
/// the subtree walk in `subprocess_cleanup` is the reliable path on both
/// platforms (Unix walks `ps`, Windows shells out to `taskkill /T`).
fn cleanup_subprocesses_on_exit(app_state: &state::AppState) {
    let mut roots: Vec<i32> = Vec::new();

    if let Ok(ptys) = app_state.ptys.try_read() {
        for handle in ptys.values() {
            if let Ok(child) = handle.child.lock()
                && let Some(pid) = child.process_id()
            {
                roots.push(pid as i32);
            }
        }
    }

    if let Ok(agents) = app_state.agents.try_read() {
        for ag in agents.values() {
            let pids = commands::chat::background_stop::agent_pids(ag);
            roots.extend(pids.into_iter().map(|pid| pid as i32));
        }
    }

    if let Ok(app_chat) = app_state.app_chat.try_read() {
        if let Some(sess) = &app_chat.persistent_session {
            roots.push(sess.pid() as i32);
        } else if let Some(pid) = app_chat.active_pid {
            roots.push(pid as i32);
        }
    }

    subprocess_cleanup::kill_processes_with_descendants(&roots, 500);
}

fn shutdown_runtime_handler(_app: &tauri::AppHandle, _event: tauri::RunEvent) {
    match _event {
        // Show the window when the dock icon is clicked (macOS reopen).
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            if let Some(window) = _app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
            // Navigate to session needing attention, if any.
            tray::navigate_to_attention(_app);
        }
        // Kill the embedded server process (if we spawned one) before
        // the tokio runtime tears down. Using synchronous POSIX kill
        // ensures the child is dead before our process exits, preventing
        // the "Address already in use" error on next launch.
        tauri::RunEvent::Exit => {
            let app_state = _app.state::<state::AppState>();
            state::APP_SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::SeqCst);
            commands::workflow::shut_down();

            // Tell relayed guests the session ended before their
            // terminals are killed below.
            #[cfg(feature = "server")]
            relay_host::stop_on_exit(_app);

            // Kill all spawned children (PTY shells + Claude CLI agent
            // subprocesses) before our process dies, otherwise they
            // re-parent to launchd / the Windows desktop and survive —
            // the user has to hunt them down with `ps` / Task Manager.
            // Each root's full descendant tree is walked via
            // `subprocess_cleanup` and signaled in parallel, which
            // catches grandchildren detached into a fresh session/PG
            // (e.g. cargo-watch's nxv serve) that a plain PG signal —
            // or a bare TerminateProcess on Windows — would miss.
            cleanup_subprocesses_on_exit(&app_state);

            // try_write avoids blocking if another thread holds the lock
            // during shutdown — in that case Drop will still fire.
            // Dropping `srv` triggers LocalServerState::drop, which stops
            // the in-process share server and its mDNS advertisement.
            if let Ok(mut guard) = app_state.local_server.try_write()
                && let Some(srv) = guard.take()
            {
                drop(srv);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    use super::MACOS_CLOSE_WINDOW_ACCELERATOR;
    use super::migrate_legacy_env_provider_trust;
    use super::normalize_dev_data_dir;
    #[cfg(target_os = "macos")]
    use super::release_tag_for;
    use claudette::db::Database;
    use claudette::model::Repository;
    use std::path::Path;
    use tempfile::tempdir;

    /// Build a fresh DB at `<dir>/claudette.sqlite` with `repos` rows
    /// for each entry in `repo_ids`. Returns the open Database. The
    /// migration only reads `repos.id`; the rest of the columns are
    /// filled with throwaway placeholders so we don't have to touch
    /// other crates' fixture builders.
    fn db_with_repos(dir: &Path, repo_ids: &[&str]) -> Database {
        let db_path = dir.join("claudette.sqlite");
        let db = Database::open(&db_path).expect("open db");
        for id in repo_ids {
            let repo = Repository {
                id: (*id).to_string(),
                name: format!("repo-{id}"),
                path: dir
                    .join(format!("repo-{id}"))
                    .to_string_lossy()
                    .into_owned(),
                path_slug: format!("repo-{id}"),
                icon: None,
                created_at: "2026-05-01T00:00:00Z".into(),
                setup_script: None,
                custom_instructions: None,
                sort_order: 0,
                branch_rename_preferences: None,
                setup_script_auto_run: false,
                archive_script: None,
                archive_script_auto_run: false,
                base_branch: None,
                default_remote: None,
                required_inputs: None,
                path_valid: true,
            };
            db.insert_repository(&repo).expect("insert repo");
        }
        db
    }

    /// `auto_allow = true` no longer migrates to broad direnv repo trust.
    /// Direnv approvals are content-aware and require an approved
    /// `.envrc` digest, so the legacy key is only deleted.
    #[test]
    fn migrate_auto_allow_deletes_legacy_key_without_broad_direnv_trust() {
        let dir = tempdir().unwrap();
        let db = db_with_repos(dir.path(), &["alpha", "beta", "gamma"]);
        // Legacy global toggle, opted in.
        db.set_app_setting("plugin:env-direnv:setting:auto_allow", "true")
            .unwrap();

        migrate_legacy_env_provider_trust(&db);

        for repo_id in ["alpha", "beta", "gamma"] {
            let key = format!("repo:{repo_id}:plugin:env-direnv:setting:repo_trust");
            assert_eq!(
                db.get_app_setting(&key).unwrap(),
                None,
                "direnv must not get broad repo_trust after migration"
            );
        }
        // Legacy key is gone — re-running migration is a no-op.
        assert_eq!(
            db.get_app_setting("plugin:env-direnv:setting:auto_allow")
                .unwrap(),
            None,
            "legacy global key must be deleted on successful migration"
        );
    }

    /// `auto_trust = true` (mise) still migrates to repo_trust because
    /// mise keeps the broad per-repo trust model.
    #[test]
    fn migrate_auto_trust_writes_repo_trust_for_mise() {
        let dir = tempdir().unwrap();
        let db = db_with_repos(dir.path(), &["one"]);
        db.set_app_setting("plugin:env-mise:setting:auto_trust", "true")
            .unwrap();

        migrate_legacy_env_provider_trust(&db);

        assert_eq!(
            db.get_app_setting("repo:one:plugin:env-mise:setting:repo_trust")
                .unwrap(),
            Some("\"allow\"".into()),
        );
        assert_eq!(
            db.get_app_setting("plugin:env-mise:setting:auto_trust")
                .unwrap(),
            None,
        );
    }

    /// `auto_allow = false` (and any non-"true" value) MUST NOT migrate
    /// trust to any repo — the user wasn't opted in. The legacy key is
    /// still deleted so it doesn't linger as a dead setting in
    /// app_settings, but no `repo_trust` entries are written.
    #[test]
    fn migrate_skips_when_legacy_value_is_false() {
        let dir = tempdir().unwrap();
        let db = db_with_repos(dir.path(), &["alpha"]);
        db.set_app_setting("plugin:env-direnv:setting:auto_allow", "false")
            .unwrap();

        migrate_legacy_env_provider_trust(&db);

        // No per-repo trust key written — the user opted OUT.
        assert_eq!(
            db.get_app_setting("repo:alpha:plugin:env-direnv:setting:repo_trust")
                .unwrap(),
            None,
            "false legacy value must NOT propagate as per-repo allow"
        );
        // Legacy key cleaned up.
        assert_eq!(
            db.get_app_setting("plugin:env-direnv:setting:auto_allow")
                .unwrap(),
            None,
        );
    }

    /// The migration helper must be cross-platform. A regression
    /// caught by Codex review during 32a17b58: inserting the function
    /// near a `#[cfg(unix)]` attribute can accidentally swallow that
    /// cfg, leaving the migration Unix-only and the gated function
    /// unconditional — exactly the inverse of what we want, and
    /// invisible until Windows CI runs. Asserting `fn(&Database)`
    /// resolves on every target keeps the migration callable in
    /// release builds for all supported platforms.
    #[test]
    fn migrate_helper_resolves_unconditionally() {
        // If the helper ever gains a `#[cfg(unix)]` (or any other
        // platform gate) by accident, this line fails to compile on
        // the gated-out platform's CI. Taking a function pointer is
        // sufficient — we don't need to call it.
        let _: fn(&Database) = migrate_legacy_env_provider_trust;
    }

    #[test]
    fn normalize_dev_data_dir_handles_spelling_variants() {
        let dir = tempdir().unwrap();
        let data = dir.path().join("sandbox").join("data");
        std::fs::create_dir_all(&data).unwrap();

        let spelled = data.join("..").join("data").join(".");

        assert_eq!(
            normalize_dev_data_dir(&spelled),
            normalize_dev_data_dir(&data)
        );
    }

    /// Peer detection gates the orphaned-workflow sweep, so a wrong
    /// "no peers" answer now costs a database mutation against rows another
    /// live instance may still own — not just a missing warning.
    ///
    /// Unix-only: `is_pid_alive` is a stub returning `false` on Windows,
    /// where `scripts/dev.sh` writes no discovery files anyway. PID 1 is the
    /// fixture's "alive but not us" peer — always present, and `kill(1, 0)`
    /// reports EPERM rather than ESRCH for an unprivileged caller, which
    /// `is_pid_alive` correctly reads as alive.
    #[cfg(unix)]
    mod peer_instances {
        use super::super::peer_instances_in;
        use std::path::Path;
        use tempfile::tempdir;

        const ALIVE_NOT_US: u32 = 1;

        fn write_peer(dir: &Path, name: &str, contents: &str) {
            std::fs::write(dir.join(name), contents).unwrap();
        }

        /// A discovery file for a live peer sharing our data directory.
        fn peer_json(pid: u32, data_dir: &Path) -> String {
            format!(
                r#"{{"pid":{pid},"cwd":"/tmp/peer","claudette_data_dir":"{}"}}"#,
                data_dir.display()
            )
        }

        #[test]
        fn reports_a_live_peer_sharing_our_data_dir() {
            let discovery = tempdir().unwrap();
            let data = tempdir().unwrap();
            let db_path = data.path().join("claudette.db");
            write_peer(
                discovery.path(),
                "peer.json",
                &peer_json(ALIVE_NOT_US, data.path()),
            );

            let peers = peer_instances_in(discovery.path(), &db_path, None);
            assert_eq!(peers.len(), 1);
            assert_eq!(peers[0].pid, ALIVE_NOT_US);
        }

        /// The isolation `scripts/dev.sh` provides: a peer pointed at its own
        /// data dir shares no database with us, so it must not suppress the
        /// sweep.
        #[test]
        fn ignores_a_peer_with_a_different_data_dir() {
            let discovery = tempdir().unwrap();
            let ours = tempdir().unwrap();
            let theirs = tempdir().unwrap();
            let db_path = ours.path().join("claudette.db");
            write_peer(
                discovery.path(),
                "peer.json",
                &peer_json(ALIVE_NOT_US, theirs.path()),
            );

            assert!(peer_instances_in(discovery.path(), &db_path, None).is_empty());
        }

        /// Legacy discovery files predate `claudette_data_dir` and shared the
        /// default database by construction, so an absent field counts as a
        /// peer rather than as isolation.
        #[test]
        fn treats_a_peer_without_a_data_dir_as_sharing() {
            let discovery = tempdir().unwrap();
            let data = tempdir().unwrap();
            let db_path = data.path().join("claudette.db");
            write_peer(
                discovery.path(),
                "legacy.json",
                &format!(r#"{{"pid":{ALIVE_NOT_US},"cwd":"/tmp/peer"}}"#),
            );

            assert_eq!(peer_instances_in(discovery.path(), &db_path, None).len(), 1);
        }

        /// Our own discovery file is always present once `dev.sh` launched
        /// us. Counting it would make every dev run skip its own sweep.
        #[test]
        fn ignores_our_own_discovery_file() {
            let discovery = tempdir().unwrap();
            let data = tempdir().unwrap();
            let db_path = data.path().join("claudette.db");
            write_peer(
                discovery.path(),
                "self.json",
                &peer_json(std::process::id(), data.path()),
            );

            assert!(peer_instances_in(discovery.path(), &db_path, None).is_empty());
        }

        /// The launcher shell outlives the app it execs and its PID is what
        /// the discovery file records, so it is always present and always
        /// shares our data dir. Counting it made every `dev.sh` run skip its
        /// own sweep — the bug the data-dir key alone could not fix, because
        /// the launcher legitimately points at the same database we do.
        #[test]
        fn ignores_the_dev_launcher_that_started_us() {
            let discovery = tempdir().unwrap();
            let data = tempdir().unwrap();
            let db_path = data.path().join("claudette.db");
            write_peer(
                discovery.path(),
                "launcher.json",
                &peer_json(ALIVE_NOT_US, data.path()),
            );

            assert!(
                peer_instances_in(discovery.path(), &db_path, Some(ALIVE_NOT_US)).is_empty(),
                "our own launcher is not a peer"
            );
            // Same file, no launcher PID exported: still a peer. Guards
            // against the exclusion being unconditional.
            assert_eq!(peer_instances_in(discovery.path(), &db_path, None).len(), 1);
        }

        /// The producer/consumer contract this whole gate rests on.
        ///
        /// `claudette_data_dir` was read here long before `scripts/dev.sh`
        /// wrote it, so every peer read as "shares our database" and the
        /// sweep never ran under a dev launch. The fixture below is the exact
        /// JSON shape the launcher now emits, so the two cannot drift apart
        /// again without this failing.
        #[test]
        fn parses_the_discovery_file_scripts_dev_sh_actually_writes() {
            let discovery = tempdir().unwrap();
            let ours = tempdir().unwrap();
            let theirs = tempdir().unwrap();
            let db_path = ours.path().join("claudette.db");
            let launcher_shape = |data_dir: &Path| {
                format!(
                    r#"{{"pid":{ALIVE_NOT_US},"debug_port":19432,"vite_port":14253,"cwd":"/repo","branch":"main","started_at":1750000000,"claudette_data_dir":"{}"}}"#,
                    data_dir.display()
                )
            };

            write_peer(discovery.path(), "peer.json", &launcher_shape(ours.path()));
            assert_eq!(
                peer_instances_in(discovery.path(), &db_path, None).len(),
                1,
                "a peer on our database must be reported"
            );

            write_peer(
                discovery.path(),
                "peer.json",
                &launcher_shape(theirs.path()),
            );
            assert!(
                peer_instances_in(discovery.path(), &db_path, None).is_empty(),
                "a `--new` sandbox peer shares no database and must not gate the sweep"
            );
        }

        #[test]
        fn ignores_non_json_and_unparseable_files() {
            let discovery = tempdir().unwrap();
            let data = tempdir().unwrap();
            let db_path = data.path().join("claudette.db");
            write_peer(discovery.path(), "notes.txt", "not a discovery file");
            write_peer(discovery.path(), "broken.json", "{ this is not json");
            write_peer(discovery.path(), "no-pid.json", r#"{"cwd":"/tmp/peer"}"#);

            assert!(peer_instances_in(discovery.path(), &db_path, None).is_empty());
        }

        /// The common case by far — no dev launcher has ever run, so the
        /// directory does not exist and the sweep must proceed.
        #[test]
        fn reports_no_peers_when_the_directory_is_missing() {
            let data = tempdir().unwrap();
            let db_path = data.path().join("claudette.db");

            assert!(
                peer_instances_in(Path::new("/nonexistent/claudette-dev"), &db_path, None)
                    .is_empty()
            );
        }
    }

    /// Migration is idempotent: a second run after a successful first
    /// run is a no-op (the source key is already gone). Pins this so
    /// a future "always run on every startup" regression won't double-
    /// write or corrupt the per-repo state.
    #[test]
    fn migrate_is_idempotent() {
        let dir = tempdir().unwrap();
        let db = db_with_repos(dir.path(), &["alpha"]);
        db.set_app_setting("plugin:env-direnv:setting:auto_allow", "true")
            .unwrap();

        migrate_legacy_env_provider_trust(&db);
        // After first run: legacy key gone.

        // Manually clear a would-be migrated value so we can prove the
        // second run doesn't rewrite it (it shouldn't even try —
        // source key is missing).
        db.delete_app_setting("repo:alpha:plugin:env-direnv:setting:repo_trust")
            .unwrap();

        migrate_legacy_env_provider_trust(&db);

        // Second run: no rewrite, since the source key is gone.
        assert_eq!(
            db.get_app_setting("repo:alpha:plugin:env-direnv:setting:repo_trust")
                .unwrap(),
            None,
            "second migration run must not rewrite cleared trust state"
        );
    }

    // Regression: the native macOS "Close Window" menu item must NOT bind
    // `Cmd+W`. If it does, macOS catches the key at the OS level before
    // xterm gets a chance to run its custom key-event handler, and the
    // terminal's `Cmd+W = close pane` shortcut silently becomes a hide-
    // window action. See `MACOS_CLOSE_WINDOW_ACCELERATOR` for the
    // rationale.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_close_window_accelerator_does_not_shadow_terminal_close() {
        let invalid_forms = [
            "CmdOrCtrl+W",
            "Cmd+W",
            "CommandOrControl+W",
            "Command+W",
            "Ctrl+W",
            "Meta+W",
        ];
        for bad in invalid_forms {
            assert_ne!(
                MACOS_CLOSE_WINDOW_ACCELERATOR, bad,
                "close-window must not bind {bad} — that shadows the terminal's Cmd+W = close pane"
            );
        }
        // Positive assertion: we expect the iTerm2 / Safari / Chrome
        // convention so users' muscle memory carries over.
        assert_eq!(MACOS_CLOSE_WINDOW_ACCELERATOR, "CmdOrCtrl+Shift+W");
    }

    // Nightly builds stamp `CARGO_PKG_VERSION` as
    // `<x.y.z>-dev.<n>.g<sha>` (see `.github/workflows/nightly.yml`) but
    // publish to the rolling `nightly` GitHub tag, not a per-build tag.
    // The Help → "What's New" link must route those to `nightly` instead
    // of building a `releases/tag/v<dev-version>` URL that 404s.
    #[cfg(target_os = "macos")]
    #[test]
    fn release_tag_for_routes_nightly_to_rolling_tag() {
        assert_eq!(release_tag_for("0.25.0-dev.40.g34ce71e"), "nightly");
        assert_eq!(release_tag_for("0.24.0"), "v0.24.0");
        assert_eq!(release_tag_for("1.0.0-rc.1"), "v1.0.0-rc.1");
    }
}
