//! Attention and turn-complete notifications: the OS banner, the configured
//! sound and the user's `notification_command`.
//!
//! Planning is pure ([`plan`], unit-tested); [`execute`] runs the plan on a
//! short-lived thread so the UI never waits on a child process.
//!
//! Privacy-prompt contract: nothing here runs at launch. The packaged macOS
//! app posts through [`super::toast`]; otherwise the banner goes through
//! `osascript` / `notify-send` / PowerShell child processes and the
//! macOS / Linux sound through `afplay` / `paplay`, so this process never
//! touches CoreAudio or the microphone. The notification permission prompt
//! comes with the first banner of the packaged app.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use claudette::model::{Repository, Workspace};
pub use claudette::ops::NotificationEvent as Kind;

/// What to do for one notification.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Where a click on the banner goes.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub workspace_id: Option<String>,
    pub banner: Option<Banner>,
    pub sound: Sound,
    /// The user's shell command and the workspace env it runs with.
    pub command: Option<(String, claudette::env::WorkspaceEnv)>,
    /// The command's base branch is a guess: git is still being asked.
    pub guessed: Option<Guessed>,
}

/// The repository whose base branch is not known yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Guessed {
    repo_id: String,
    path: String,
}

impl Guessed {
    /// Put the real one into `env`. Blocks until git answers, or for `limit`:
    /// then the guess stays.
    fn settle(
        &self,
        db_path: &std::path::Path,
        env: &mut claudette::env::WorkspaceEnv,
        limit: Duration,
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let Ok(rt) = rt else { return };
        let db = claudette::db::Database::open(db_path).ok();
        let id = Some(self.repo_id.as_str());
        let base = crate::backend::repo_ops::base_branch(db.as_ref(), id, &self.path);
        let base = rt.block_on(async { tokio::time::timeout(limit, base).await });
        if let Ok(Some(base)) = base {
            env.default_branch = base;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Banner {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Sound {
    None,
    /// A system sound by name (`Default`, `Glass`, …) at `volume` (0–1).
    System {
        name: String,
        volume: f64,
    },
    /// The OpenPeon (CESP) pack plays it, keyed by event name.
    Cesp {
        event: &'static str,
    },
}

fn setting_key(k: Kind) -> &'static str {
    match k {
        Kind::Ask => "notification_sound_ask",
        Kind::Plan => "notification_sound_plan",
        Kind::Finished => "notification_sound_finished",
        Kind::Error => "notification_sound_error",
        Kind::SessionStart => "notification_sound_session_start",
    }
}

fn cesp_event(k: Kind) -> &'static str {
    match k {
        Kind::Ask => "ask",
        Kind::Plan => "plan",
        Kind::Finished => "finished",
        Kind::Error => "error",
        Kind::SessionStart => "session_start",
    }
}

/// `resolve_notification_sound`: per-event key → `notification_sound` →
/// legacy `audio_notifications = false` → `Default`.
pub fn system_sound(settings: &HashMap<String, String>, k: Kind) -> String {
    let get = |key: &str| settings.get(key).filter(|v| !v.is_empty()).cloned();
    get(setting_key(k))
        .or_else(|| get("notification_sound"))
        .or_else(|| (get("audio_notifications").as_deref() == Some("false")).then(|| "None".into()))
        .unwrap_or_else(|| "Default".into())
}

/// `resolve_notification`: muted / volume / source.
pub fn resolve_sound(settings: &HashMap<String, String>, k: Kind) -> Sound {
    let get = |key: &str| settings.get(key).map(String::as_str);
    let muted = get("cesp_muted") == Some("true");
    let volume = get("cesp_volume")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    if muted || volume <= 0.0 {
        return Sound::None;
    }
    if get("sound_source") == Some("openpeon") {
        return Sound::Cesp {
            event: cesp_event(k),
        };
    }
    match system_sound(settings, k) {
        n if n == "None" => Sound::None,
        name => Sound::System { name, volume },
    }
}

/// The env a notification command sees (`WorkspaceEnv::from_workspace`, or
/// the partial fallback `notify_attention` builds when the row is gone).
pub fn workspace_env(
    workspace_id: &str,
    ws: Option<&Workspace>,
    repo: Option<&Repository>,
    base_branch: Option<&str>,
) -> claudette::env::WorkspaceEnv {
    match ws {
        Some(ws) => {
            let default_branch = repo
                .and_then(|r| r.base_branch.clone())
                // Empty while it is looked up.
                .or_else(|| base_branch.filter(|b| !b.is_empty()).map(str::to_string))
                .unwrap_or_else(|| "main".into());
            claudette::env::WorkspaceEnv::from_workspace(
                ws,
                repo.map(|r| r.path.as_str()).unwrap_or(""),
                default_branch,
            )
        }
        None => claudette::env::WorkspaceEnv {
            workspace_name: String::new(),
            workspace_id: workspace_id.to_string(),
            workspace_path: String::new(),
            root_path: String::new(),
            default_branch: "main".into(),
            branch_name: String::new(),
            session_vars: Vec::new(),
        },
    }
}

/// Inputs for one notification.
pub struct Trigger<'a> {
    pub kind: Kind,
    pub workspace_id: Option<&'a str>,
    pub workspace: Option<&'a Workspace>,
    pub repo: Option<&'a Repository>,
    pub base_branch: Option<&'a str>,
    /// Git is still being asked for base branches that are not stored.
    pub asking: bool,
    /// The Claudette window has keyboard focus (banners only fire when not).
    pub focused: bool,
}

/// Decide the banner, sound and command for a trigger.
pub fn plan(settings: &HashMap<String, String>, tr: &Trigger) -> Plan {
    let locale =
        claudette::i18n::Locale::from_db_value(settings.get("language").map(String::as_str));
    let ws_name = tr
        .workspace
        .map(|w| w.name.clone())
        .unwrap_or_else(|| claudette::i18n::t(locale, "notification_unknown_workspace"));
    let banner = (!tr.focused)
        .then(|| match tr.kind {
            Kind::Ask | Kind::Plan => Some(Banner {
                title: claudette::i18n::t(locale, "notification_title"),
                body: claudette::i18n::t_args(
                    locale,
                    "notification_body",
                    &[("ws_name", &ws_name)],
                ),
            }),
            Kind::Finished => Some(Banner {
                title: "Claudette".into(),
                body: format!(
                    "{ws_name}: {}",
                    crate::i18n::t("settings", "notifications_sound_finished_label")
                ),
            }),
            Kind::Error => Some(Banner {
                title: "Claudette".into(),
                body: format!(
                    "{ws_name}: {}",
                    crate::i18n::t("settings", "notifications_sound_error_label")
                ),
            }),
            Kind::SessionStart => None,
        })
        .flatten();
    // Session-start is sound-only. Completion
    // commands need the workspace row (`fire_completion_notification`);
    // attention commands fall back to a partial env (`notify_attention`).
    let command = settings
        .get("notification_command")
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .and_then(|cmd| {
            let id = tr.workspace_id?;
            match tr.kind {
                Kind::SessionStart => None,
                Kind::Finished | Kind::Error if tr.workspace.is_none() => None,
                _ => Some((
                    cmd.to_string(),
                    workspace_env(id, tr.workspace, tr.repo, tr.base_branch),
                )),
            }
        });
    let guessed = tr
        .repo
        .filter(|r| tr.asking && r.base_branch.is_none() && tr.workspace.is_some())
        .filter(|r| command.is_some() && !crate::backend::remote::ids::is_remote(&r.id))
        .map(|r| Guessed {
            repo_id: r.id.clone(),
            path: r.path.clone(),
        });
    Plan {
        guessed,
        workspace_id: tr.workspace_id.map(str::to_string),
        banner,
        sound: resolve_sound(settings, tr.kind),
        command,
    }
}

// ------------------------------------------------------------- commands

/// `build_notification_command` (shared with the Settings Test button).
pub use crate::backend::settings::workspace::sounds::build_notification_command;
use crate::backend::settings::workspace::sounds::play_notification_sound;

/// The OS banner as a child process. Text travels as argv, never spliced
/// into a script.
pub fn banner_command(b: &Banner) -> Option<std::process::Command> {
    #[cfg(target_os = "macos")]
    {
        let mut c = claudette::process::std_command("osascript");
        c.args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e",
            "end run",
            "--",
            &b.title,
            &b.body,
        ]);
        Some(c)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut c = claudette::process::std_command("notify-send");
        c.args(["--app-name=Claudette", "--", &b.title, &b.body]);
        Some(c)
    }
    #[cfg(windows)]
    {
        // A WinRT toast through PowerShell's registered AppUserModelID. The
        // strings arrive as environment variables, so no quoting is needed.
        const SCRIPT: &str = "$ErrorActionPreference='Stop';\
[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]>$null;\
$t=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02);\
$n=$t.GetElementsByTagName('text');\
$n.Item(0).AppendChild($t.CreateTextNode($env:CLAUDETTE_TOAST_TITLE))>$null;\
$n.Item(1).AppendChild($t.CreateTextNode($env:CLAUDETTE_TOAST_BODY))>$null;\
$id='{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe';\
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($id).Show([Windows.UI.Notifications.ToastNotification]::new($t))";
        let mut c = claudette::process::std_command("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("CLAUDETTE_TOAST_TITLE", &b.title)
            .env("CLAUDETTE_TOAST_BODY", &b.body);
        Some(c)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = b;
        None
    }
}

/// CESP pack rotation state, shared across notifications.
fn cesp_state() -> &'static Mutex<claudette::cesp::SoundPlaybackState> {
    static S: std::sync::OnceLock<Mutex<claudette::cesp::SoundPlaybackState>> =
        std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(claudette::cesp::SoundPlaybackState::new()))
}

/// Longest a notification helper (banner command, user command) may run.
const HELPER_TIMEOUT: Duration = Duration::from_secs(10);
/// Most notification workers alive at once; extras are dropped.
const MAX_IN_FLIGHT: usize = 4;
const POLL: Duration = Duration::from_millis(50);

/// Counting limiter for notification worker threads.
struct Slots {
    in_flight: AtomicUsize,
    max: usize,
}

/// One held slot, released on drop.
struct Slot<'a>(&'a Slots);

impl Slots {
    const fn new(max: usize) -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            max,
        }
    }

    // `fetch_update` is `try_update` from Rust 1.99; the devshell's 1.97
    // has only the old name.
    #[allow(deprecated)]
    fn try_acquire(&self) -> Option<Slot<'_>> {
        self.in_flight
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.max).then_some(n + 1)
            })
            .ok()
            .map(|_| Slot(self))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

static SLOTS: Slots = Slots::new(MAX_IN_FLIGHT);

/// Run a helper to completion, killing and reaping it after `timeout`.
/// Returns true when it exited on its own in time.
fn run_bounded(mut c: std::process::Command, timeout: Duration) -> bool {
    use std::process::Stdio;
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match c.spawn() {
        Ok(child) => child,
        Err(e) => {
            tracing::debug!(target: "claudette::egui", error = %e, "notification helper failed");
            return false;
        }
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            Ok(None) => break,
            Err(_) => break,
        }
    }
    tracing::warn!(target: "claudette::egui", "notification helper timed out; killing it");
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Run a plan off the UI thread.
pub fn execute(mut plan: Plan, settings: &HashMap<String, String>) {
    // The packaged macOS app posts its own clickable banner; audio still plays
    // through `afplay` below so custom system sounds, volume, and denied-banner
    // states behave identically everywhere.
    #[cfg(target_os = "macos")]
    if let Some(banner) = &plan.banner
        && super::toast::post(plan.workspace_id.as_deref(), banner, &plan.sound)
    {
        plan.banner = None;
    }
    // The settings a CESP pack reads, copied for the worker thread.
    let cesp: HashMap<String, String> = settings
        .iter()
        .filter(|(k, _)| *k == "sound_source" || k.starts_with("cesp_"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let Some(slot) = SLOTS.try_acquire() else {
        tracing::warn!(
            target: "claudette::egui",
            "dropping notification: {MAX_IN_FLIGHT} already in flight"
        );
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("claudette-notify".into())
        .spawn(move || {
            let _slot = slot;
            if let Some(b) = &plan.banner
                && let Some(c) = banner_command(b)
            {
                run_bounded(c, HELPER_TIMEOUT);
            }
            match &plan.sound {
                Sound::None => {}
                Sound::System { name, volume } => play_notification_sound(name, Some(*volume)),
                Sound::Cesp { event } => {
                    if let Ok(mut st) = cesp_state().lock() {
                        let get = |k: &str| cesp.get(k).cloned();
                        claudette::cesp::play_cesp_sound_for_event_with_state(event, &mut st, &get);
                    }
                }
            }
            if let Some(guessed) = &plan.guessed
                && let Some((_, env)) = &mut plan.command
            {
                let db_path = claudette::path::data_dir().join("claudette.db");
                guessed.settle(&db_path, env, HELPER_TIMEOUT);
            }
            if let Some((cmd, env)) = &plan.command
                && let Some(c) = build_notification_command(cmd, env)
            {
                run_bounded(c, HELPER_TIMEOUT);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(target: "claudette::egui", error = %e, "notification thread failed");
    }
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
