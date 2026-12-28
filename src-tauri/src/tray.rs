use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

use claudette::db::Database;
use claudette::i18n::{Locale, t, t_args};
use claudette::model::WorkspaceStatus;

use crate::state::{AppState, AttentionKind};

/// Notification event types for per-event sound selection.
pub enum NotificationEvent {
    Ask,
    Plan,
    Finished,
    Error,
    SessionStart,
}

impl NotificationEvent {
    fn setting_key(&self) -> &'static str {
        match self {
            Self::Ask => "notification_sound_ask",
            Self::Plan => "notification_sound_plan",
            Self::Finished => "notification_sound_finished",
            Self::Error => "notification_sound_error",
            Self::SessionStart => "notification_sound_session_start",
        }
    }

    fn cesp_event_name(&self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Plan => "plan",
            Self::Finished => "finished",
            Self::Error => "error",
            Self::SessionStart => "session_start",
        }
    }
}

impl From<AttentionKind> for NotificationEvent {
    fn from(kind: AttentionKind) -> Self {
        match kind {
            AttentionKind::Ask => Self::Ask,
            AttentionKind::Plan => Self::Plan,
        }
    }
}

fn resolve_notification_sound_with<F>(mut get_setting: F, event: NotificationEvent) -> String
where
    F: FnMut(&str) -> Option<String>,
{
    get_setting(event.setting_key())
        .or_else(|| get_setting("notification_sound"))
        .or_else(|| match get_setting("audio_notifications") {
            Some(v) if v == "false" => Some("None".to_string()),
            _ => None,
        })
        .unwrap_or_else(|| "Default".to_string())
}

/// Resolve the notification sound for a given event.
///
/// Fallback: per-event key -> global `notification_sound` -> legacy `audio_notifications` -> "Default"
pub fn resolve_notification_sound(db: &Database, event: NotificationEvent) -> String {
    resolve_notification_sound_with(|key| db.get_app_setting(key).ok().flatten(), event)
}

pub struct ResolvedSound {
    pub sound: String,
    pub volume: f64,
}

/// Read muted/volume/source settings from the DB, play a CESP sound if that
/// source is active (via the shared playback state), or return the system
/// sound name. Callers only need to handle the system-sound path.
pub fn resolve_notification(
    db: &Database,
    cesp_playback: &std::sync::Mutex<claudette::cesp::SoundPlaybackState>,
    event: NotificationEvent,
) -> ResolvedSound {
    let db_get = |key: &str| db.get_app_setting(key).ok().flatten();

    let muted = db_get("cesp_muted").is_some_and(|v| v == "true");
    let volume: f64 = db_get("cesp_volume")
        .and_then(|v| v.parse().ok())
        .filter(|v: &f64| v.is_finite())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);

    let sound = if muted || volume <= 0.0 {
        "None".to_string()
    } else if db_get("sound_source").as_deref() == Some("openpeon") {
        if let Ok(mut playback) = cesp_playback.lock() {
            claudette::cesp::play_cesp_sound_for_event_with_state(
                event.cesp_event_name(),
                &mut playback,
                &db_get,
            );
        }
        "None".to_string()
    } else {
        resolve_notification_sound(db, event)
    };

    ResolvedSound { sound, volume }
}

// Tray icons. We deliberately render the same critter silhouette for every
// agent state — Running and NeedsAttention used to layer accent dots/halos
// over the shape, but the badging produced visible rendering glitches under
// macOS template mode (alpha-only) and never added much signal anyway: the
// menu text, tooltip, and native notification already convey state.
//
// On macOS the builder passes the Auto icon with `is_template=true` so the
// OS tints to the menu-bar color. Linux and Windows render as-is.
static ICON_IDLE: &[u8] = include_bytes!("../../assets/tray-idle.png");
static ICON_IDLE_LIGHT: &[u8] = include_bytes!("../../assets/tray-idle-light.png");
static ICON_IDLE_DARK: &[u8] = include_bytes!("../../assets/tray-idle-dark.png");
static ICON_IDLE_COLOR: &[u8] = include_bytes!("../../assets/tray-idle-color.png");

/// Tray icon state — determines which icon variant and tooltip to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayState {
    Idle,
    Running(usize),
    NeedsAttention(usize),
}

/// User-selectable tray icon style. Controls both the icon bytes shown
/// and whether `is_template` is set for macOS tinting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayIconStyle {
    /// Platform-sensible default. macOS uses the template icon (the OS
    /// tints it black/white to match the menu bar). Linux and Windows
    /// default to the color variant because the baseline black shape
    /// is nearly invisible on dark GNOME/KDE panels and Windows 11's
    /// dark taskbar. Users can always override this with Light, Dark,
    /// or Color below.
    Auto,
    /// Always render as a white shape; macOS does not tint it.
    Light,
    /// Always render as a black shape; macOS does not tint it.
    Dark,
    /// Render in the logo's brand coral (#e07850).
    Color,
}

impl TrayIconStyle {
    /// Parse the DB string value into a style, falling back to Auto.
    fn from_setting(v: Option<&str>) -> Self {
        match v {
            Some("light") => Self::Light,
            Some("dark") => Self::Dark,
            Some("color") => Self::Color,
            _ => Self::Auto,
        }
    }

    /// Return (icon_bytes, is_template) for the current style. `is_template`
    /// is only true for Auto on macOS — for the explicit variants the user
    /// has picked a concrete color and macOS must NOT tint it.
    ///
    /// State (Idle/Running/NeedsAttention) is intentionally ignored at the
    /// icon level — see the module-level comment on the ICON_* statics.
    /// `_state` is kept in the signature so the rebuild path can pass the
    /// computed state without callers having to special-case the unused arg.
    fn icon_for(self, _state: TrayState) -> (&'static [u8], bool) {
        match self {
            Self::Auto => {
                // The baseline black-on-transparent shape is unreadable on
                // dark panels, so Auto delegates to the color variant on
                // Linux (dark GNOME/KDE panels) and Windows (dark taskbar
                // on Win11). macOS keeps the original shape and flags it
                // as a template — the OS tints it black or white to match
                // the menu bar's effective color, which is the
                // platform-idiomatic look.
                if cfg!(any(target_os = "linux", target_os = "windows")) {
                    return Self::Color.icon_for(_state);
                }
                (ICON_IDLE, cfg!(target_os = "macos"))
            }
            Self::Light => (ICON_IDLE_LIGHT, false),
            Self::Dark => (ICON_IDLE_DARK, false),
            Self::Color => (ICON_IDLE_COLOR, false),
        }
    }
}

/// Read the current user-selected tray icon style from an already-open DB.
/// `rebuild_tray` runs on every agent state change, so threading the DB
/// handle through (instead of re-opening the SQLite file per call) matters
/// in aggregate.
fn icon_style_from_db(db: &Database) -> TrayIconStyle {
    TrayIconStyle::from_setting(
        db.get_app_setting("tray_icon_style")
            .ok()
            .flatten()
            .as_deref(),
    )
}

fn locale_from_db(db: &Database) -> Locale {
    Locale::from_db_value(db.get_app_setting("language").ok().flatten().as_deref())
}

/// Mint a fresh tray id. Each invocation yields a distinct string so
/// re-registration after a disable/enable cycle doesn't collide with the
/// previous tray's DBus path on Linux (see the setup_tray comment).
fn mint_tray_id(state: &AppState) -> String {
    let seq = state
        .next_tray_seq
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("claudette-tray-{seq}")
}

/// Create and register the system tray icon.
/// Returns early (no-op) if the `tray_enabled` setting is `"false"`.
pub fn setup_tray(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();

    // Open the app_settings DB once and reuse it for every read below.
    // On a fresh install the file might not exist yet, in which case the
    // default behavior (tray enabled, Auto style) applies — just like
    // before this refactor.
    let db = Database::open(&state.db_path).ok();

    // Check tray_enabled setting — default to enabled.
    if let Some(ref db) = db
        && let Ok(Some(val)) = db.get_app_setting("tray_enabled")
        && val == "false"
    {
        return Ok(());
    }

    // Don't create a second tray if one already exists.
    if let Ok(guard) = state.tray_handle.lock()
        && guard.is_some()
    {
        return Ok(());
    }

    let asking = asking_workspaces(db.as_ref());
    let menu = match &db {
        Some(db) => build_tray_menu_with_db(app, db, &asking)?,
        None => build_tray_menu(app)?,
    };
    // Use the user's selected style for the initial icon. rebuild_tray will
    // re-read it on every state change so runtime preference changes take
    // effect without a restart.
    let style = match &db {
        Some(db) => icon_style_from_db(db),
        None => TrayIconStyle::Auto,
    };
    let (icon_bytes, is_template) = style.icon_for(TrayState::Idle);
    let icon = Image::from_bytes(icon_bytes).map_err(|e| e.to_string())?;

    // Each tray instance gets a unique id. On Linux, libayatana-appindicator
    // exports DBus objects derived from the id, and the previous tray's
    // DBus path releases asynchronously on the GLib main loop. Reusing a
    // fixed id like "claudette-tray" collides on toggle off->on so the
    // new tray fails to register and silently vanishes. A monotonic
    // suffix sidesteps the collision entirely.
    let tray_id = mint_tray_id(&state);

    // Initial idle tooltip in the user's language. The tray spawns in
    // the Idle state (matching the icon chosen above), so use the same
    // "All idle" string `rebuild_tray` will produce on the first agent
    // state change — otherwise the very first hover after launch shows
    // a less informative tooltip than every subsequent hover.
    let initial_locale = match &db {
        Some(db) => locale_from_db(db),
        None => Locale::En,
    };
    let initial_tooltip = t(initial_locale, "tooltip_all_idle");

    let tray = TrayIconBuilder::with_id(&tray_id)
        .icon(icon)
        .icon_as_template(is_template)
        .tooltip(&initial_tooltip)
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if let Some(ws_id) = id.strip_prefix("ws:") {
                // Bring window to front and select the workspace.
                show_and_focus(app);
                let _ = app.emit("tray-select-workspace", ws_id.to_string());
                // Authoritatively clear attention for this workspace's sessions
                // — the user clicked the badge, so the badge should go away
                // regardless of any frontend cache state. Spawn so we wait
                // out any in-flight stream task holding the agents write lock
                // (try_write under contention would silently no-op, leaving
                // the badge stuck). The rebuild runs only when something
                // actually changed so we don't churn the icon on benign clicks.
                let handle = app.clone();
                let ws_id = ws_id.to_string();
                tauri::async_runtime::spawn(async move {
                    let cleared = {
                        let app_state = handle.state::<AppState>();
                        let mut agents = app_state.agents.write().await;
                        clear_workspace_attention_in(&mut agents, &ws_id)
                    };
                    if cleared > 0 {
                        rebuild_tray(&handle);
                    }
                });
            } else if id == "open-settings" {
                show_and_focus(app);
                let _ = app.emit("open-settings", ());
            } else if id == "show" {
                show_and_focus(app);
                navigate_to_attention(app);
            } else if id == "quit" {
                let state = app.state::<AppState>();
                let running = state
                    .agents
                    .try_read()
                    .map_or(true, |a| has_running_agents(&a));
                if running {
                    let handle = app.clone();
                    // Resolve locale and translated strings synchronously
                    // on the menu-event thread — capturing them before
                    // the spawn pins the language to the moment the user
                    // clicked Quit, even if the setting changes mid-flight.
                    let locale = Database::open(&handle.state::<AppState>().db_path)
                        .ok()
                        .map(|db| locale_from_db(&db))
                        .unwrap_or(Locale::En);
                    let title = t(locale, "quit_title");
                    let message = t(locale, "quit_message");
                    let confirm = t(locale, "quit_confirm");
                    let cancel = t(locale, "quit_cancel");
                    tauri::async_runtime::spawn(async move {
                        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
                        let confirmed = handle
                            .dialog()
                            .message(message)
                            .title(title)
                            .buttons(MessageDialogButtons::OkCancelCustom(confirm, cancel))
                            .blocking_show();
                        if confirmed {
                            handle.exit(0);
                        }
                    });
                } else {
                    app.exit(0);
                }
            }
        })
        .build(app)
        .map_err(|e| e.to_string())?;

    if let Ok(mut guard) = state.tray_handle.lock() {
        *guard = Some(tray);
    }
    // A bot may have asked before the app was closed. The tray starts as idle.
    if !asking.is_empty() {
        rebuild_tray(app);
    }

    Ok(())
}

/// Rebuild the tray menu and update the icon to reflect current state.
/// No-op if the tray is not active.
pub fn rebuild_tray(app: &AppHandle) {
    let state = app.state::<AppState>();
    let tray = {
        let Ok(guard) = state.tray_handle.lock() else {
            return;
        };
        match guard.as_ref() {
            Some(t) => t.clone(),
            None => return,
        }
    };

    // Open the settings DB once per rebuild and pass it through to the
    // menu builder and the style lookup. `rebuild_tray` is called on every
    // agent state change, so an extra DB open per call adds up. If the
    // open fails, fall back to the DB-less path (menu won't reflect
    // current repos/workspaces, but the rest continues to work).
    let db = Database::open(&state.db_path).ok();

    let asking = asking_workspaces(db.as_ref());
    let menu = match &db {
        Some(db) => build_tray_menu_with_db(app, db, &asking),
        None => build_tray_menu(app),
    };
    let Ok(menu) = menu else {
        return;
    };
    let _ = tray.set_menu(Some(menu));

    let tray_state = compute_tray_state(state.inner(), db.as_ref(), &asking);
    *shown_asking() = asking;
    // Re-read the user's icon-style preference each rebuild so runtime
    // changes (via the settings panel) propagate without an app restart.
    let style = match &db {
        Some(db) => icon_style_from_db(db),
        None => TrayIconStyle::Auto,
    };
    let (icon_bytes, is_template) = style.icon_for(tray_state);
    if let Ok(icon) = Image::from_bytes(icon_bytes) {
        let _ = tray.set_icon(Some(icon));
        let _ = tray.set_icon_as_template(is_template);
    }

    let locale = match &db {
        Some(db) => locale_from_db(db),
        None => Locale::En,
    };
    let tooltip = match &tray_state {
        TrayState::Idle => t(locale, "tooltip_all_idle"),
        TrayState::Running(n) => {
            let key = if *n == 1 {
                "tooltip_running_one"
            } else {
                "tooltip_running_other"
            };
            t_args(locale, key, &[("count", &n.to_string())])
        }
        TrayState::NeedsAttention(n) => {
            let key = if *n == 1 {
                "tooltip_needs_input_one"
            } else {
                "tooltip_needs_input_other"
            };
            t_args(locale, key, &[("count", &n.to_string())])
        }
    };
    let _ = tray.set_tooltip(Some(&tooltip));
}

/// The workspaces where a bot's card asks the owner. Read once per rebuild.
fn asking_workspaces(db: Option<&Database>) -> Vec<String> {
    let asking = db.map(|db| db.workspaces_asking_owner());
    asking.and_then(Result::ok).unwrap_or_default()
}

/// What [`asking_workspaces`] was when the tray was last drawn.
fn shown_asking() -> std::sync::MutexGuard<'static, Vec<String>> {
    static SHOWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A run of bots changed. Redraws the tray only if a workspace began or
/// stopped asking the owner: runs change often.
pub(crate) fn workflow_run_changed(app: &AppHandle, db: &Database) {
    if asking_changed(&shown_asking(), db) {
        rebuild_tray(app);
    }
}

/// `false` as well when it cannot be read.
fn asking_changed(shown: &[String], db: &Database) -> bool {
    db.workspaces_asking_owner().is_ok_and(|now| now != shown)
}

/// Called when an agent starts waiting for user input.
/// Updates the tray icon and sends a native notification.
pub fn notify_attention(app: &AppHandle, workspace_id: &str, kind: AttentionKind) {
    rebuild_tray(app);

    let state = app.state::<AppState>();
    let db = match Database::open(&state.db_path) {
        Ok(db) => db,
        Err(_) => return,
    };

    // Look up workspace for notification body and env vars.
    let ws = db
        .list_workspaces()
        .ok()
        .and_then(|wss| wss.into_iter().find(|w| w.id == workspace_id));
    let locale = locale_from_db(&db);
    let ws_name = ws
        .as_ref()
        .map(|w| w.name.clone())
        .unwrap_or_else(|| t(locale, "notification_unknown_workspace"));

    let app_state = app.state::<AppState>();
    let resolved =
        resolve_notification(&db, &app_state.cesp_playback, NotificationEvent::from(kind));

    let title = t(locale, "notification_title");
    let body = t_args(locale, "notification_body", &[("ws_name", &ws_name)]);

    send_notification(
        app,
        workspace_id,
        &title,
        &body,
        &resolved.sound,
        resolved.volume,
    );

    // Run user-configured notification command (if set).
    // Build a best-effort WorkspaceEnv even when the workspace lookup fails
    // so notification commands still fire (with partial context).
    if let Ok(Some(cmd)) = db.get_app_setting("notification_command")
        && !cmd.is_empty()
    {
        let ws_env = if let Some(ref ws) = ws {
            let repo = db
                .list_repositories()
                .ok()
                .and_then(|rs| rs.into_iter().find(|r| r.id == ws.repository_id));
            let repo_path = repo.as_ref().map(|r| r.path.as_str()).unwrap_or("");
            let default_branch = repo
                .as_ref()
                .and_then(|r| r.base_branch.clone())
                .unwrap_or_else(|| "main".into());
            claudette::env::WorkspaceEnv::from_workspace(ws, repo_path, default_branch)
        } else {
            claudette::env::WorkspaceEnv {
                workspace_name: ws_name.clone(),
                workspace_id: workspace_id.to_string(),
                workspace_path: String::new(),
                root_path: String::new(),
                default_branch: "main".into(),
                branch_name: String::new(),
                session_vars: Vec::new(),
            }
        };
        if let Some(mut command) =
            crate::commands::settings::build_notification_command(&cmd, &ws_env)
            && let Ok(child) = command.spawn()
        {
            crate::commands::settings::spawn_and_reap(child);
        }
    }
}

/// Remove the tray icon (called when user disables the setting).
/// Must dispatch to the main thread — macOS requires NSStatusItem
/// removal on the main run loop.
pub fn destroy_tray(app: &AppHandle) {
    let state = app.state::<AppState>();
    // Read the id off the current handle before dropping it so the
    // subsequent remove_tray_by_id call matches the actual registered
    // tray. IDs are now unique per creation (see setup_tray).
    let tray_id: Option<String> = state
        .tray_handle
        .lock()
        .ok()
        .and_then(|mut g| g.take().map(|t| t.id().as_ref().to_string()));

    if let Some(id) = tray_id {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let _ = handle.remove_tray_by_id(&id);
        });
    }
}

/// Determine the overall tray state from all agent sessions.
fn compute_tray_state(state: &AppState, db: Option<&Database>, asking: &[String]) -> TrayState {
    let agents = match state.agents.try_read() {
        Ok(guard) => guard,
        Err(_) if asking.is_empty() => return TrayState::Idle,
        Err(_) => return TrayState::NeedsAttention(asking.len()),
    };
    compute_tray_state_from_agents_with(&agents, asking, |session_id| {
        db.is_some_and(|db| {
            crate::commands::factory::notifications::should_suppress_tray_attention(db, session_id)
        })
    })
}

/// Check whether any agent is actively running (has a PID).
/// Used by the quit confirmation guard — testable without AppState.
pub fn has_running_agents(
    agents: &std::collections::HashMap<String, crate::state::AgentSessionState>,
) -> bool {
    agents.values().any(|s| s.active_pid.is_some())
}

/// Authoritatively clear `needs_attention` / `attention_kind` for every
/// session in `agents` belonging to `workspace_id`. Returns the number of
/// sessions whose flags actually changed.
///
/// This is the "click on the tray badge → make it go away" primitive. It
/// runs server-side, so the badge clears even when the frontend cache has
/// drifted out of sync with the backend (which is the failure mode users
/// hit when the menu shows "Needs Input" but no question card is on screen).
pub(crate) fn clear_workspace_attention_in(
    agents: &mut std::collections::HashMap<String, crate::state::AgentSessionState>,
    workspace_id: &str,
) -> usize {
    let mut cleared = 0;
    for session in agents.values_mut() {
        if session.workspace_id == workspace_id && session.needs_attention {
            session.reset_attention();
            cleared += 1;
        }
    }
    cleared
}

/// Pure logic for tray state — testable without AppState.
#[cfg(test)]
fn compute_tray_state_from_agents(
    agents: &std::collections::HashMap<String, crate::state::AgentSessionState>,
) -> TrayState {
    compute_tray_state_from_agents_with(agents, &[], |_| false)
}

/// Pure logic for tray state with a predicate identifying sessions whose
/// `needs_attention` is handled quietly (e.g. factory subagents managed by
/// the lead), and the workspaces where a bot's card asks the owner.
fn compute_tray_state_from_agents_with(
    agents: &std::collections::HashMap<String, crate::state::AgentSessionState>,
    asking: &[String],
    is_quiet_attention: impl Fn(&str) -> bool,
) -> TrayState {
    // Count sessions needing attention regardless of active_pid — the CLI
    // exits immediately after emitting AskUserQuestion/ExitPlanMode, so
    // the process is already gone while the user still needs to respond.
    let attention_count = agents
        .iter()
        .filter(|(session_id, s)| s.needs_attention && !is_quiet_attention(session_id))
        .count()
        + asking.len();
    if attention_count > 0 {
        return TrayState::NeedsAttention(attention_count);
    }

    let running_count = agents.values().filter(|s| s.active_pid.is_some()).count();
    if running_count > 0 {
        return TrayState::Running(running_count);
    }

    TrayState::Idle
}

/// Build a menu listing workspaces grouped by repository. Opens its own
/// DB connection — prefer `build_tray_menu_with_db` when the caller
/// already has a `Database` open so we don't pay the file-open twice.
fn build_tray_menu(app: &AppHandle) -> Result<Menu<tauri::Wry>, String> {
    let state = app.state::<AppState>();
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    build_tray_menu_with_db(app, &db, &asking_workspaces(Some(&db)))
}

/// Build the tray menu using an already-open DB. This is the hot path —
/// `rebuild_tray` runs on every agent state change, so avoid re-opening
/// the SQLite file per call.
fn build_tray_menu_with_db(
    app: &AppHandle,
    db: &Database,
    asking: &[String],
) -> Result<Menu<tauri::Wry>, String> {
    let state = app.state::<AppState>();
    let repos = db.list_repositories().map_err(|e| e.to_string())?;
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let locale = locale_from_db(db);

    // Use try_read() to avoid panicking inside the tokio runtime.
    // If the lock is contended, all agents show as idle (harmless — next rebuild corrects it).
    let empty = std::collections::HashMap::new();
    let agents_guard = state.agents.try_read();
    let agents = match &agents_guard {
        Ok(guard) => &**guard,
        Err(_) => &empty,
    };

    // Group active workspaces by repo, preserving the user's repo sort order.
    // Iterate repos first (sorted by sort_order, name from DB), then attach
    // matching workspaces — this guarantees the tray matches the sidebar.
    let mut by_repo: Vec<(String, String, Vec<_>)> = Vec::new();
    for repo in &repos {
        let repo_ws: Vec<_> = workspaces
            .iter()
            .filter(|ws| ws.repository_id == repo.id && ws.status == WorkspaceStatus::Active)
            .collect();
        if !repo_ws.is_empty() {
            by_repo.push((repo.name.clone(), repo.id.clone(), repo_ws));
        }
    }

    // Build menu items.
    let mut items: Vec<Box<dyn tauri::menu::IsMenuItem<tauri::Wry>>> = Vec::new();

    for (repo_name, repo_id, ws_list) in &by_repo {
        // Repo name as a disabled header.
        let header = MenuItem::with_id(
            app,
            format!("repo:{repo_id}"),
            repo_name,
            false,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?;
        items.push(Box::new(header));

        for ws in ws_list {
            // Aggregate across all sessions in this workspace.
            let ws_sessions: Vec<_> = agents
                .iter()
                .filter(|(_, s)| s.workspace_id == ws.id)
                .collect();
            let is_running = ws_sessions.iter().any(|(_, s)| s.active_pid.is_some());
            let needs_input_session = ws_sessions.iter().find(|(session_id, s)| {
                s.needs_attention
                    && !crate::commands::factory::notifications::should_suppress_tray_attention(
                        db, session_id,
                    )
            });
            let needs_input = needs_input_session.is_some() || asking.contains(&ws.id);
            let attention_kind = needs_input_session.and_then(|(_, s)| s.attention_kind);
            let status = if needs_input {
                match attention_kind {
                    Some(crate::state::AttentionKind::Plan) => t(locale, "status_needs_input_plan"),
                    _ => t(locale, "status_needs_input"),
                }
            } else if is_running {
                t(locale, "status_running")
            } else {
                t(locale, "status_idle")
            };
            let label = format!("  {}  {}", ws.name, status);
            let item = MenuItem::with_id(app, format!("ws:{}", ws.id), &label, true, None::<&str>)
                .map_err(|e| e.to_string())?;
            items.push(Box::new(item));
        }
    }

    // Separator + Show + Quit.
    let sep = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    items.push(Box::new(sep));

    let settings = MenuItem::with_id(
        app,
        "open-settings",
        t(locale, "menu_settings"),
        true,
        None::<&str>,
    )
    .map_err(|e| e.to_string())?;
    items.push(Box::new(settings));

    let show = MenuItem::with_id(app, "show", t(locale, "menu_show"), true, None::<&str>)
        .map_err(|e| e.to_string())?;
    items.push(Box::new(show));

    let sep2 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    items.push(Box::new(sep2));

    let quit = MenuItem::with_id(app, "quit", t(locale, "menu_quit"), true, None::<&str>)
        .map_err(|e| e.to_string())?;
    items.push(Box::new(quit));

    // Convert to references for Menu::with_items.
    let item_refs: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> =
        items.iter().map(|b| b.as_ref()).collect();

    Menu::with_items(app, &item_refs).map_err(|e| e.to_string())
}

pub(crate) fn send_notification(
    app: &AppHandle,
    workspace_id: &str,
    title: &str,
    body: &str,
    sound: &str,
    #[cfg_attr(target_os = "macos", allow(unused))] volume: f64,
) {
    // macOS: post via UNUserNotificationCenter. Non-blocking; the OS
    // owns the toast lifecycle and plays the sound out-of-process. Click
    // routing is preserved by stashing workspace_id in userInfo —
    // delegate callbacks emit `tray-select-workspace`. See issue #736
    // for the thread-leak this replaces.
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        crate::notification_macos::send(workspace_id, title, body, sound);
    }

    // Non-macOS: tauri-plugin-notification (fire-and-forget) for the
    // toast, plus play_notification_sound for the configured sound.
    #[cfg(not(target_os = "macos"))]
    {
        let _ = workspace_id;
        use tauri_plugin_notification::NotificationExt;
        let _ = app.notification().builder().title(title).body(body).show();
        if sound != "None" {
            crate::commands::settings::play_notification_sound(sound.to_string(), Some(volume));
        }
    }
}

pub(crate) fn show_and_focus(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Emit a workspace selection event for the first session needing attention,
/// or else the workspace where a bot's card has asked the owner longest.
pub fn navigate_to_attention(app: &AppHandle) {
    let state = app.state::<AppState>();
    let db = Database::open(&state.db_path).ok();
    let asking = asking_workspaces(db.as_ref());
    let target = match state.agents.try_read() {
        Ok(agents) => attention_target(&agents, &asking, |session_id| {
            db.as_ref().is_some_and(|db| {
                crate::commands::factory::notifications::should_suppress_tray_attention(
                    db, session_id,
                )
            })
        }),
        Err(_) => asking.first().cloned(),
    };
    if let Some(workspace_id) = target {
        let _ = app.emit("tray-select-workspace", workspace_id);
    }
}

/// The workspace [`navigate_to_attention`] goes to.
fn attention_target(
    agents: &std::collections::HashMap<String, crate::state::AgentSessionState>,
    asking: &[String],
    is_quiet_attention: impl Fn(&str) -> bool,
) -> Option<String> {
    agents
        .iter()
        .find(|(session_id, s)| s.needs_attention && !is_quiet_attention(session_id))
        .map(|(_, session)| session.workspace_id.clone())
        .or_else(|| asking.first().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AgentSessionState;
    use std::collections::HashMap;

    fn session(pid: Option<u32>, attention: bool) -> AgentSessionState {
        session_in("ws1", pid, attention)
    }

    /// A bot's card that asks the owner needs attention though no agent does,
    /// and Show goes to it once no agent asks.
    #[test]
    fn a_bots_card_that_asks_needs_attention() {
        let asking = ["asks-1".to_string(), "asks-2".to_string()];
        let mut agents = HashMap::from([("s1".to_string(), session(Some(1), false))]);
        let state = |agents: &_, asking: &[String]| {
            compute_tray_state_from_agents_with(agents, asking, |sid| sid == "quiet")
        };
        assert_eq!(state(&agents, &[]), TrayState::Running(1));
        assert_eq!(state(&agents, &asking), TrayState::NeedsAttention(2));
        let target =
            |agents: &_, asking: &[String]| attention_target(agents, asking, |sid| sid == "quiet");
        assert_eq!(target(&agents, &[]), None);
        agents.insert("quiet".into(), session_in("q", None, true));
        assert_eq!(target(&agents, &asking).as_deref(), Some("asks-1"));
        agents.insert("s2".into(), session_in("ws2", None, true));
        assert_eq!(state(&agents, &asking), TrayState::NeedsAttention(3));
        assert_eq!(target(&agents, &asking).as_deref(), Some("ws2"));
    }

    /// Answering the card draws the tray again, other changes of a run do not.
    #[test]
    fn the_tray_is_drawn_again_only_when_what_asks_changed() {
        let db = Database::open_in_memory().unwrap();
        assert!(!asking_changed(&[], &db));
        assert!(asking_changed(&["answered".into()], &db));
    }

    fn session_in(workspace_id: &str, pid: Option<u32>, attention: bool) -> AgentSessionState {
        AgentSessionState {
            workspace_id: workspace_id.to_string(),
            session_id: "test".to_string(),
            turn_count: 1,
            active_pid: pid,
            custom_instructions: None,
            needs_attention: attention,
            attention_kind: if attention {
                Some(crate::state::AttentionKind::Ask)
            } else {
                None
            },
            attention_notification_sent: attention,
            persistent_session: None,
            claude_remote_control: crate::state::ClaudeRemoteControlStatus::disabled(),
            claude_remote_control_monitor_pid: None,
            local_user_message_uuids: Default::default(),
            mcp_config_dirty: false,
            session_plan_mode: false,
            session_allowed_tools: Vec::new(),
            session_fast_mode: false,
            session_disable_1m_context: false,
            session_backend_hash: String::new(),
            session_additional_dirs: Vec::new(),
            pending_permissions: HashMap::new(),
            running_background_tasks: Default::default(),
            background_wake_active: false,
            teardown: Default::default(),
            background_task_output_paths: std::collections::HashMap::new(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    }

    #[test]
    fn test_tray_state_idle_when_no_agents() {
        let agents = HashMap::new();
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::Idle
        ));
    }

    #[test]
    fn test_tray_state_idle_when_all_stopped() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(None, false));
        agents.insert("ws2".to_string(), session(None, false));
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::Idle
        ));
    }

    #[test]
    fn test_tray_state_running_when_agent_has_pid() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(Some(1234), false));
        agents.insert("ws2".to_string(), session(None, false));
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::Running(1)
        ));
    }

    #[test]
    fn test_tray_state_running_counts_multiple() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(Some(1234), false));
        agents.insert("ws2".to_string(), session(Some(5678), false));
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::Running(2)
        ));
    }

    #[test]
    fn test_tray_state_attention_takes_priority_over_running() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(Some(1234), true)); // running + attention
        agents.insert("ws2".to_string(), session(Some(5678), false)); // running only
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::NeedsAttention(1)
        ));
    }

    #[test]
    fn test_tray_state_attention_persists_after_process_exit() {
        let mut agents = HashMap::new();
        // CLI exits immediately after AskUserQuestion — needs_attention stays true
        // even with no active_pid. Tray should still show attention state.
        agents.insert("ws1".to_string(), session(None, true));
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::NeedsAttention(1)
        ));
    }

    #[test]
    fn test_tray_state_attention_counts_all_needing_input() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(Some(1234), true)); // running + attention
        agents.insert("ws2".to_string(), session(Some(5678), true)); // running + attention
        agents.insert("ws3".to_string(), session(None, true)); // exited but still waiting
        assert!(matches!(
            compute_tray_state_from_agents(&agents),
            TrayState::NeedsAttention(3)
        ));
    }

    #[test]
    fn test_tray_state_ignores_quiet_factory_subagent_attention() {
        let mut agents = HashMap::new();
        agents.insert("subagent-1".to_string(), session(Some(1234), true));
        agents.insert("standalone-1".to_string(), session(Some(5678), false));

        // When subagent-1 is quiet, tray stays Running (not NeedsAttention).
        assert_eq!(
            compute_tray_state_from_agents_with(&agents, &[], |sid| sid == "subagent-1"),
            TrayState::Running(2)
        );

        // If subagent-1 exited while waiting quietly and nothing else runs, tray is Idle.
        agents.insert("subagent-1".to_string(), session(None, true));
        agents.remove("standalone-1");
        assert_eq!(
            compute_tray_state_from_agents_with(&agents, &[], |sid| sid == "subagent-1"),
            TrayState::Idle
        );

        // If a non-quiet session (e.g. lead or standalone) needs attention, tray flips to NeedsAttention(1).
        agents.insert("lead-1".to_string(), session(None, true));
        assert_eq!(
            compute_tray_state_from_agents_with(&agents, &[], |sid| sid == "subagent-1"),
            TrayState::NeedsAttention(1)
        );
    }

    // --- clear_workspace_attention_in tests ---
    // Regression guard: when the user clicks the tray's "Needs Input" item
    // for a workspace, the badge must clear server-side regardless of any
    // frontend cache state. Earlier the click only cleared sessions whose
    // *frontend* cache showed `needs_attention=true`, which let the menu
    // get stuck on "Needs Input" whenever the cache and the Rust agents
    // map drifted apart (e.g. after an answer was submitted via a path
    // that didn't refresh `sessionsByWorkspace`).

    #[test]
    fn clear_workspace_attention_clears_all_matching_sessions() {
        let mut agents = HashMap::new();
        agents.insert("s1".to_string(), session_in("ws1", Some(1), true));
        agents.insert("s2".to_string(), session_in("ws1", None, true));
        agents.insert("s3".to_string(), session_in("ws2", Some(2), true));

        let cleared = clear_workspace_attention_in(&mut agents, "ws1");

        assert_eq!(cleared, 2, "both ws1 sessions should be cleared");
        assert!(!agents["s1"].needs_attention);
        assert!(agents["s1"].attention_kind.is_none());
        assert!(!agents["s1"].attention_notification_sent);
        assert!(!agents["s2"].needs_attention);
        assert!(agents["s2"].attention_kind.is_none());
        // The other workspace's session must be untouched — clearing one
        // workspace's badge can't reach across into another.
        assert!(agents["s3"].needs_attention);
        assert!(agents["s3"].attention_kind.is_some());
        assert!(agents["s3"].attention_notification_sent);
    }

    #[test]
    fn clear_workspace_attention_returns_zero_when_nothing_to_clear() {
        let mut agents = HashMap::new();
        agents.insert("s1".to_string(), session_in("ws1", Some(1), false));
        agents.insert("s2".to_string(), session_in("ws2", None, true));

        // No ws1 session has needs_attention=true; no-op.
        let cleared = clear_workspace_attention_in(&mut agents, "ws1");
        assert_eq!(cleared, 0);
        assert!(agents["s2"].needs_attention, "ws2 must remain untouched");
    }

    #[test]
    fn clear_workspace_attention_handles_missing_workspace() {
        // Clicking a tray entry whose workspace has no live agent sessions
        // (e.g. just spawned, never produced an attention) must not panic
        // or wrongly mutate other workspaces.
        let mut agents = HashMap::new();
        agents.insert("s1".to_string(), session_in("ws1", Some(1), true));

        let cleared = clear_workspace_attention_in(&mut agents, "ws-missing");
        assert_eq!(cleared, 0);
        assert!(
            agents["s1"].needs_attention,
            "untouched workspace stays set"
        );
    }

    // --- Quit guard tests (has_running_agents) ---
    // These validate the logic used by both the macOS Cmd+Q custom menu
    // handler and the tray "Quit" menu item on all platforms.

    #[test]
    fn test_has_running_agents_empty() {
        let agents = HashMap::new();
        assert!(!has_running_agents(&agents));
    }

    #[test]
    fn test_has_running_agents_all_idle() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(None, false));
        agents.insert("ws2".to_string(), session(None, true)); // attention but no pid
        assert!(!has_running_agents(&agents));
    }

    #[test]
    fn test_has_running_agents_one_running() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(Some(1234), false));
        agents.insert("ws2".to_string(), session(None, false));
        assert!(has_running_agents(&agents));
    }

    #[test]
    fn test_has_running_agents_ignores_background_task_without_active_pid() {
        let mut agents = HashMap::new();
        let mut s = session(None, false);
        s.running_background_tasks.insert("task_1".to_string());
        agents.insert("ws1".to_string(), s);
        assert!(!has_running_agents(&agents));
    }

    #[test]
    fn test_has_running_agents_multiple_running() {
        let mut agents = HashMap::new();
        agents.insert("ws1".to_string(), session(Some(1234), false));
        agents.insert("ws2".to_string(), session(Some(5678), true));
        assert!(has_running_agents(&agents));
    }

    // --- TrayIconStyle tests ---

    #[test]
    fn style_from_setting_parses_known_values() {
        assert_eq!(
            TrayIconStyle::from_setting(Some("light")),
            TrayIconStyle::Light
        );
        assert_eq!(
            TrayIconStyle::from_setting(Some("dark")),
            TrayIconStyle::Dark
        );
        assert_eq!(
            TrayIconStyle::from_setting(Some("color")),
            TrayIconStyle::Color
        );
        assert_eq!(
            TrayIconStyle::from_setting(Some("auto")),
            TrayIconStyle::Auto
        );
    }

    #[test]
    fn style_from_setting_defaults_to_auto_for_missing_or_unknown() {
        assert_eq!(TrayIconStyle::from_setting(None), TrayIconStyle::Auto);
        assert_eq!(TrayIconStyle::from_setting(Some("")), TrayIconStyle::Auto);
        assert_eq!(
            TrayIconStyle::from_setting(Some("rainbow")),
            TrayIconStyle::Auto
        );
    }

    #[test]
    fn auto_uses_template_on_macos_only() {
        // The (bytes, is_template) contract: Auto style is the only one that
        // sets is_template=true, and only when compiled for macOS. Linux and
        // Windows are never template — both delegate to Color (visibility on
        // dark panels / taskbars), and Color is never a template.
        let (_, tpl) = TrayIconStyle::Auto.icon_for(TrayState::Idle);
        assert_eq!(tpl, cfg!(target_os = "macos"));
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn auto_delegates_to_color_on_linux_and_windows() {
        // The baseline black shape is invisible on dark Linux panels and
        // on Win11's dark taskbar. Auto must route to the Color variant so
        // unconfigured users get a visible icon out of the box on either.
        for state in [
            TrayState::Idle,
            TrayState::Running(1),
            TrayState::NeedsAttention(1),
        ] {
            let (auto_bytes, auto_tpl) = TrayIconStyle::Auto.icon_for(state);
            let (color_bytes, color_tpl) = TrayIconStyle::Color.icon_for(state);
            assert_eq!(
                auto_bytes.as_ptr(),
                color_bytes.as_ptr(),
                "Auto on Linux/Windows must use the same PNG payload as Color for {state:?}"
            );
            assert_eq!(auto_tpl, color_tpl);
            assert!(!auto_tpl, "Auto on Linux/Windows must not be a template");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn auto_uses_baseline_shape_on_macos() {
        // On macOS, Auto uses the baseline black-on-transparent shape (loaded
        // from the unsuffixed filename) and sets is_template=true so the OS
        // tints it to the menu-bar's effective color.
        let (auto_bytes, _) = TrayIconStyle::Auto.icon_for(TrayState::Idle);
        assert_eq!(
            auto_bytes.as_ptr(),
            ICON_IDLE.as_ptr(),
            "Auto on macOS must point at the baseline ICON_IDLE payload"
        );
    }

    #[test]
    fn explicit_styles_never_set_template() {
        // Light/Dark/Color encode a concrete color chosen by the user —
        // macOS must NOT tint them, regardless of platform.
        for style in [
            TrayIconStyle::Light,
            TrayIconStyle::Dark,
            TrayIconStyle::Color,
        ] {
            for state in [
                TrayState::Idle,
                TrayState::Running(1),
                TrayState::NeedsAttention(1),
            ] {
                let (_, tpl) = style.icon_for(state);
                assert!(
                    !tpl,
                    "style {style:?} + state {state:?} should not be template"
                );
            }
        }
    }

    // --- Tray ID minting ---
    // These guard the fix for the Linux DBus re-registration bug: each
    // setup_tray must produce a fresh id so libayatana-appindicator's
    // asynchronous DBus unregistration of the previous tray can't block
    // the new tray from claiming its path.

    fn fresh_state() -> AppState {
        // Lightweight AppState for unit tests — the db path and worktree
        // dir aren't exercised here, only next_tray_seq.
        let plugins = claudette::plugin_runtime::PluginRegistry::discover(std::path::Path::new(
            "/nonexistent",
        ));
        AppState::new(
            std::path::PathBuf::from(":memory:"),
            std::path::PathBuf::from("/tmp"),
            plugins,
        )
    }

    #[test]
    fn mint_tray_id_produces_unique_sequential_ids() {
        let state = fresh_state();
        let a = mint_tray_id(&state);
        let b = mint_tray_id(&state);
        let c = mint_tray_id(&state);
        assert_ne!(
            a, b,
            "successive ids must differ (Linux DBus path collision)"
        );
        assert_ne!(b, c);
        assert_ne!(a, c);
    }

    #[test]
    fn mint_tray_id_uses_claudette_tray_prefix() {
        // The id appears in DBus paths and user-facing logs. Keeping the
        // recognizable `claudette-tray` prefix makes it easy to grep for
        // while still varying the suffix.
        let state = fresh_state();
        let id = mint_tray_id(&state);
        assert!(
            id.starts_with("claudette-tray-"),
            "expected claudette-tray-* prefix, got {id:?}"
        );
        // The suffix must be parseable as a u64 so it can't accidentally
        // become something that breaks DBus name rules.
        let suffix = id.trim_start_matches("claudette-tray-");
        suffix
            .parse::<u64>()
            .unwrap_or_else(|_| panic!("tray id suffix must be numeric: {id:?}"));
    }

    #[test]
    fn mint_tray_id_starts_from_one_on_fresh_state() {
        // Matches the AppState::new initialization. A zero starting value
        // would be surprising in logs; keep the baseline at 1.
        let state = fresh_state();
        assert_eq!(mint_tray_id(&state), "claudette-tray-1");
    }

    #[test]
    fn icon_is_state_independent_within_each_style() {
        // The badge overlay produced rendering glitches under macOS template
        // mode (alpha halos around the accent dot), so all three states now
        // share the idle PNG within a given style. State signal lives in the
        // menu text + tooltip + native notification — re-introducing the
        // badge here without first solving the template-mode rendering
        // would regress the look users complained about.
        for style in [
            TrayIconStyle::Auto,
            TrayIconStyle::Light,
            TrayIconStyle::Dark,
            TrayIconStyle::Color,
        ] {
            let (idle, _) = style.icon_for(TrayState::Idle);
            let (running, _) = style.icon_for(TrayState::Running(1));
            let (attention, _) = style.icon_for(TrayState::NeedsAttention(1));
            assert_eq!(idle, running, "{style:?}: Running must reuse the idle PNG");
            assert_eq!(
                idle, attention,
                "{style:?}: NeedsAttention must reuse the idle PNG"
            );
        }
    }

    #[test]
    fn dark_variant_is_actually_dark() {
        // A user picking "Dark" explicitly expects a black monochrome tray,
        // not the baseline / Color shape — otherwise the setting is a lie.
        // On Linux, Auto delegates to Color; still must differ from Dark.
        let (dark, _) = TrayIconStyle::Dark.icon_for(TrayState::Idle);
        let (auto, _) = TrayIconStyle::Auto.icon_for(TrayState::Idle);
        assert_ne!(
            dark, auto,
            "Dark must not be byte-identical to the baseline/Auto payload"
        );
    }

    #[test]
    fn each_style_state_combo_returns_distinct_bytes() {
        // Ping that the include_bytes! asset map isn't collapsed — every
        // style+state combination should resolve to a non-empty payload,
        // and the Light vs Color variants at the same state should be
        // visibly distinct PNGs. (Dark is also distinct from Auto/Color
        // per the dedicated `dark_variant_is_actually_dark` test.)
        let mut seen: Vec<(TrayIconStyle, TrayState, &'static [u8])> = Vec::new();
        for style in [
            TrayIconStyle::Auto,
            TrayIconStyle::Light,
            TrayIconStyle::Dark,
            TrayIconStyle::Color,
        ] {
            for state in [
                TrayState::Idle,
                TrayState::Running(1),
                TrayState::NeedsAttention(1),
            ] {
                let (bytes, _) = style.icon_for(state);
                // Non-empty payload is a smoke check against include_bytes! failure.
                assert!(!bytes.is_empty(), "{style:?}/{state:?} has empty bytes");
                seen.push((style, state, bytes));
            }
        }
        // Any two entries for the same `state` but different non-Auto/non-Dark
        // styles should refer to visibly different payloads.
        let idle: Vec<_> = seen
            .iter()
            .filter(|(_, s, _)| matches!(s, TrayState::Idle))
            .collect();
        let light_bytes = idle
            .iter()
            .find(|(s, _, _)| *s == TrayIconStyle::Light)
            .unwrap()
            .2;
        let color_bytes = idle
            .iter()
            .find(|(s, _, _)| *s == TrayIconStyle::Color)
            .unwrap()
            .2;
        assert_ne!(
            light_bytes.as_ptr(),
            color_bytes.as_ptr(),
            "light and color idle icons must be distinct PNGs"
        );
    }

    #[test]
    fn resolve_sound_uses_per_event_override() {
        let settings = HashMap::from([
            ("notification_sound_ask".to_string(), "Bell".to_string()),
            ("notification_sound".to_string(), "Chime".to_string()),
            ("audio_notifications".to_string(), "false".to_string()),
        ]);
        let resolved = resolve_notification_sound_with(
            |key| settings.get(key).cloned(),
            NotificationEvent::Ask,
        );
        assert_eq!(resolved, "Bell");
    }

    #[test]
    fn resolve_sound_falls_back_to_global() {
        let settings = HashMap::from([("notification_sound".to_string(), "Chime".to_string())]);
        let resolved = resolve_notification_sound_with(
            |key| settings.get(key).cloned(),
            NotificationEvent::Plan,
        );
        assert_eq!(resolved, "Chime");
    }

    #[test]
    fn resolve_sound_legacy_audio_false_means_none() {
        let settings = HashMap::from([("audio_notifications".to_string(), "false".to_string())]);
        let resolved = resolve_notification_sound_with(
            |key| settings.get(key).cloned(),
            NotificationEvent::Finished,
        );
        assert_eq!(resolved, "None");
    }

    #[test]
    fn resolve_sound_defaults_when_no_settings() {
        let settings = HashMap::<String, String>::new();
        let resolved = resolve_notification_sound_with(
            |key| settings.get(key).cloned(),
            NotificationEvent::Finished,
        );
        assert_eq!(resolved, "Default");
    }
}
