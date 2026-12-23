#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Claudette desktop shell built on egui/eframe.
//!
//! Talks to the `claudette` core crate and its SQLite database.

mod app;
mod args;
mod backend;
mod chat_state;
mod claude_models;
mod cleanup;
#[cfg(test)]
mod contract_tests;
mod debug_dialogs;
mod debug_documents;
mod debug_editor;
mod debug_factory;
mod debug_os;
mod debug_remote;
mod debug_review;
mod debug_scheduler;
mod debug_server;
mod debug_wheel;
mod debug_workspace;
mod diff_ahead;
mod doc_refs;
mod documents_state;
mod early;
mod editor;
mod env_state;
mod escape;
mod explorer;
mod factory_state;
mod file_links;
mod file_tree;
mod format;
mod frame_pacing;
mod fuzzy;
mod guards;
mod i18n;
mod keymap;
mod log_filter;
mod macos_chrome;
mod mcp_follow;
mod os;
mod plan_replies;
mod prefetch;
mod project;
mod remote_state;
mod repaint;
mod repo_ops;
mod responsive;
mod review_state;
mod same_frame;
mod scheduler_state;
mod scm_state;
mod scroll_input;
mod setup_state;
mod state;
mod state_send;
mod tasks;
mod terminal;
mod theme;
mod ui;
mod unread;
mod view_state;
mod views;
mod webview;
mod window_state;
mod workspace_cache;
mod workspace_ops;
mod workspace_refresh;
mod workspace_tabs;

/// `--agent-mcp` / `--agent-hook`: the stdio children an agent spawns back
/// into this binary (the Claudette MCP server and the Claude hook relay).
/// They talk to the parent over the per-session bridge socket. Claude Code
/// also starts its teammates through this binary (`os::teammate`).
fn run_child_mode() -> Option<i32> {
    let argv: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mode = ["--agent-mcp", "--agent-hook"]
        .into_iter()
        .find(|m| argv.iter().any(|a| a == m))
        .or_else(|| os::teammate::is_teammate_launch(&argv).then_some("--agent-id"))?;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .try_init();
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("claudette-egui {mode}: {e}");
            return Some(1);
        }
    };
    let result = rt.block_on(async {
        if mode == "--agent-mcp" {
            claudette::agent_mcp::server::run_stdio().await
        } else if mode == "--agent-id" {
            os::teammate::run_from_args(argv)
                .await
                .map_err(std::io::Error::other)
        } else {
            claudette::agent_mcp::hook::run_stdin().await
        }
    });
    Some(match result {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!(error = %e, "{mode} child exited with error");
            1
        }
    })
}

fn main() -> eframe::Result<()> {
    if let Some(code) = run_child_mode() {
        std::process::exit(code);
    }
    // `--boot-rollback-helper`: restore the previous install (`os::boot_probation`).
    let argv: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(result) = os::boot_probation::run_helper_from_args(&argv) {
        if let Err(e) = result {
            eprintln!("boot rollback helper failed: {e}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    let launched = std::time::Instant::now();
    let args = args::from_env();
    // Snapshot the launch env and apply the override before any thread starts.
    // Lossy: non-UTF8 entries must not crash launch.
    let snapshot = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    claudette::env::set_launch_env_snapshot(snapshot);
    // A data-dir override makes this an isolated instance: its CLI socket is
    // advertised only inside that directory (`os::ipc`).
    let isolated = args.data_dir.is_some()
        || std::env::var_os("CLAUDETTE_DATA_DIR").is_some_and(|v| !v.is_empty());
    if let Some(dir) = &args.data_dir {
        // SAFETY: single-threaded at this point; no other thread reads the env yet.
        unsafe { std::env::set_var("CLAUDETTE_DATA_DIR", dir) };
    }

    let data_dir = claudette::path::data_dir();
    let db_path = data_dir.join("claudette.db");
    // Data-only instances must never rotate or prune logs in the regular profile.
    if isolated
        && ["CLAUDETTE_HOME", "CLAUDETTE_LOG_DIR"]
            .iter()
            .all(|key| std::env::var(key).unwrap_or_default().is_empty())
    {
        // SAFETY: still single-threaded, before the log writer starts.
        unsafe { std::env::set_var("CLAUDETTE_LOG_DIR", data_dir.join("logs")) };
    }
    // Dropping the guard flushes pending records after the event loop exits.
    let _log_handle = log_filter::init(&db_path);
    let looks = early::Looks::start();
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        tracing::error!("cannot create data dir {}: {e}", data_dir.display());
    }
    os::boot_probation::start_monitor(&data_dir);
    // Before any background automation starts: one instance per data dir
    // runs the scheduler, factories, SCM polling and the startup sweeps.
    let no_background = args.no_background
        || os::background::env_flag(std::env::var_os("CLAUDETTE_EGUI_NO_BACKGROUND").as_deref());
    // Do not take or hold `.claudette-desktop.lock` when `--no-background` is
    // explicitly set, so benchmark/capture runs never block a normal instance.
    let lock = if no_background {
        None
    } else {
        Some(os::data_lock::acquire(&data_dir))
    };
    // Installed Tauri versions take no lock file: a live owner of the shared CLI
    // discovery file is another desktop app on the default data dir.
    let peer = if isolated || no_background {
        None
    } else {
        os::ipc::live_owner(&os::ipc::shared_info_path())
    };
    let blocked = match &lock {
        None => Some(os::background::Blocked::Flag),
        Some(res) => os::background::decide(false, res, peer),
    };
    match (&lock, &blocked) {
        (_, None) => {}
        (_, Some(os::background::Blocked::Flag)) => {
            tracing::info!(target: "claudette::egui", "background automation disabled (--no-background)");
        }
        (Some(Err(e)), Some(_)) => {
            tracing::error!(target: "claudette::egui", "{e}; background automation disabled");
        }
        (Some(Ok(_)), Some(b)) => {
            tracing::error!(target: "claudette::egui", reason = ?b, "background automation disabled");
        }
        (None, Some(_)) => {}
    }
    os::background::set(blocked.clone());
    // Hold the lock (and advertise ourselves to peer instances)
    // ONLY when this instance actually owns background automation. Drop it
    // immediately if blocked (e.g. `Blocked::PeerDesktop`).
    if blocked.is_none()
        && let Some(Ok(lock)) = lock
    {
        tracing::info!(target: "claudette::egui", "data dir lock: {}", lock.path().display());
        static LOCK: std::sync::OnceLock<os::data_lock::DataDirLock> = std::sync::OnceLock::new();
        let _ = LOCK.set(lock);
        os::data_lock::advertise_peer_discovery(&data_dir);
    }
    let os_options = os::OsOptions {
        ipc: !args.no_ipc,
        isolated,
        data_dir: data_dir.clone(),
    };
    tracing::info!("database: {}", db_path.display());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Claudette")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([720.0, 480.0]);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    // Before anything reads a setting an earlier release wrote.
    backend::launch_migrations::run(&db_path);
    early::read(db_path.clone());
    let restored = window_state::load(&db_path);
    if restored == window_state::Start::First {
        viewport = viewport.with_maximized(true);
    }
    if let window_state::Start::Restored(r) = restored {
        let b = r.bounds;
        viewport = viewport
            .with_position([b.x as f32, b.y as f32])
            .with_inner_size([b.width as f32, b.height as f32])
            .with_maximized(r.maximized);
    }
    #[cfg(target_os = "macos")]
    {
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }

    let options = eframe::NativeOptions {
        viewport,
        // A restored window goes back where it was.
        centered: !matches!(restored, window_state::Start::Restored(_)),
        // `theme/script_fonts.rs` finds faces for the characters shown.
        system_font_fallback: false,
        ..Default::default()
    };
    eframe::run_native(
        "Claudette",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::ClaudetteApp::new(
                cc,
                looks,
                db_path,
                debug_server::configured_port(args.debug_port),
                launched,
                os_options,
            )?))
        }),
    )
}

/// Claudette's window / Dock / taskbar icon.
///
/// Inside a macOS `.app` bundle that ships `Contents/Resources/icon.icns`,
/// macOS already gives the Dock and Cmd-Tab switcher the crisp multi-res
/// bundle icon, so we leave `viewport.icon` unset rather than overwriting it.
/// Bare macOS binaries, Linux, and Windows decode the bundled 256px PNG.
fn app_icon() -> Option<egui::IconData> {
    #[cfg(target_os = "macos")]
    if has_bundle_icon() {
        return None;
    }
    decode_app_icon(include_bytes!("../assets/packaging/128x128@2x.png"))
}

#[cfg(target_os = "macos")]
fn has_bundle_icon() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(contents) = exe
        .parent()
        .filter(|p| p.file_name().is_some_and(|n| n == "MacOS"))
        .and_then(|p| p.parent())
        .filter(|p| p.file_name().is_some_and(|n| n == "Contents"))
    else {
        return false;
    };
    contents.join("Resources").join("icon.icns").is_file()
}

fn decode_app_icon(bytes: &[u8]) -> Option<egui::IconData> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => raw
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        _ => return None,
    };
    Some(egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    #[test]
    fn bundled_app_icon_decodes_to_claudette_rgba() {
        let icon = decode_app_icon(include_bytes!("../assets/packaging/128x128@2x.png"))
            .expect("bundled Claudette icon PNG decodes");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
