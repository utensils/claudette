//! Installing a staged update: the shared flow (confirm, wait until idle,
//! prepare, restart) over `macos` (bundle swap) or `package` (`.deb` on
//! Linux, the NSIS setup on Windows, as `tauri-plugin-updater` installs).

use super::{Phase, ToastKind, UpdaterAction, UpdaterCmd, manifest, stage, verify};
use crate::os::boot_probation::{self, BootProbation, InstallKind, ProbationStatus};
use crate::state::{Action, AppState};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(test, not(target_os = "macos")))]
pub(crate) mod package;

#[cfg(target_os = "macos")]
pub use macos::Prepared;
#[cfg(target_os = "macos")]
pub(super) use macos::prepare;
#[cfg(target_os = "macos")]
pub(crate) use macos::restart;
#[cfg(not(target_os = "macos"))]
pub use package::Prepared;
#[cfg(not(target_os = "macos"))]
pub(crate) use package::restart;
#[cfg(not(target_os = "macos"))]
pub(super) use package::{apply, prepare};

/// What `restart` needs once the app has shut down.
#[cfg(target_os = "macos")]
pub type Restart = BootProbation;
#[cfg(not(target_os = "macos"))]
pub type Restart = package::Restart;

const BACKUP_PREFIX: &str = ".claudette-previous-";
const BUILD: &str = env!("CARGO_PKG_VERSION");
const INSTALL_STEP: &str = if cfg!(target_os = "macos") {
    "back up this app"
} else if cfg!(windows) {
    "run its installer"
} else {
    "install the package (your system asks for your password)"
};

/// Whether this copy of the app can replace itself. Elsewhere (a tarball, an
/// AUR or source build) an update stops at verified.
pub(crate) fn supported() -> bool {
    #[cfg(target_os = "macos")]
    return true;
    #[cfg(not(target_os = "macos"))]
    return package::supported_here();
}

/// Only a native manifest entry for this architecture can offer installation.
/// A cached record never supplies its own signature.
pub(crate) fn eligible(st: &stage::StagedUpdate) -> bool {
    #[cfg(target_os = "macos")]
    return macos::eligible(st);
    #[cfg(not(target_os = "macos"))]
    return supported() && package::Package::host().is_some_and(|p| package::eligible(st, p));
}

/// This release is for this platform and newer than the running build.
fn compatible(st: &stage::StagedUpdate) -> bool {
    manifest::current_candidates().contains(&st.platform_key)
        && !st.signature.is_empty()
        && matches!((manifest::Version::parse(&st.version),manifest::Version::parse(BUILD)),
            (Some(next),Some(now)) if next>now)
}

fn real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Only the private backup created by this installation is disposable.
/// The sentinel can also belong to a different installer. Never follow a
/// path from it outside this profile or remove neighbours of Previous.app.
pub(crate) fn clean_previous(data: &Path, record: &BootProbation) {
    let Some(copy) = record.backup_path.as_deref() else {
        return;
    };
    let Some(dir) = copy.parent() else { return };
    let Ok(root) = fs::canonicalize(data) else {
        return;
    };
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let marker = dir.join(".claudette-egui");
    let copy_name = match record.install_kind {
        InstallKind::MacApp => "Previous.app",
        InstallKind::WindowsInstallDir => "Previous",
        _ => return,
    };
    if dir.parent() != Some(root.as_path())
        || !name
            .strip_prefix(BACKUP_PREFIX)
            .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        || copy != dir.join(copy_name)
        || record.created_at.is_empty()
        || !real_dir(dir)
        || !real_dir(copy)
        || !marker
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 128)
        || fs::read_to_string(&marker).ok().as_ref() != Some(&record.created_at)
    {
        return;
    }
    if fs::remove_dir_all(copy).is_ok() {
        let _ = fs::remove_file(marker);
        let _ = fs::remove_dir(dir);
    }
}

fn idle(s: &AppState, when_idle: bool) -> bool {
    crate::remote_state::local_turns(s) == 0
        && !s.docs.values().any(|d| d.is_dirty())
        && s.voice.controller.session().is_none()
        && s.voice.model.progress.is_none()
        && !s
            .terminals
            .panes
            .values()
            .any(|p| !p.exited && !p.read_only() && (when_idle || p.running.is_some()))
        && !s.remote.host.running
        // Another machine's shell cannot tell whether a command is running.
        && !s.terminals.panes.values().any(|p| p.remote() && !p.exited)
        && !s.guards.quit_confirmed
}

fn ensure_idle(s: &mut AppState) -> bool {
    if idle(s, false) {
        return true;
    }
    s.toasts.push(
        ToastKind::Info,
        "Save edits, stop sharing and finish running tasks before updating, or choose When Idle.",
    );
    false
}

pub(super) fn confirm(s: &mut AppState, when_idle: bool) {
    if !when_idle && !ensure_idle(s) {
        return;
    }
    let (Phase::Staged(st) | Phase::Waiting(st)) = &s.updater.phase else {
        return;
    };
    if !eligible(st) {
        return;
    }
    let (title, body, button) = if when_idle {
        (
            "Restart automatically when idle?",
            format!(
                "Claudette will verify and install version {} when work finishes, edits are saved, sharing stops and all terminals are closed. Cancel the queued update in Settings before then.",
                st.version
            ),
            "Install when idle",
        )
    } else {
        (
            "Install update and restart?",
            format!(
                "Claudette will verify version {}, {INSTALL_STEP}, close terminal sessions and restart. Save work in your terminals first.",
                st.version
            ),
            "Install and restart",
        )
    };
    s.confirm = Some(crate::ui::modal::Confirm {
        title: title.into(),
        body,
        confirm: button.into(),
        danger: false,
        action: Action::Updater(UpdaterAction::InstallConfirmed {
            version: st.version.clone(),
            when_idle,
        }),
    });
}

/// The banner's "Install Now" / "When Idle": one click, no second prompt.
/// A release not staged yet is downloaded and verified first.
pub(super) fn now(s: &mut AppState, when_idle: bool) {
    if !when_idle && !ensure_idle(s) {
        return;
    }
    match &s.updater.phase {
        Phase::Staged(_) | Phase::Waiting(_) => {
            s.updater.intent = Some(when_idle);
            carry_on(s);
        }
        Phase::Available(o) if o.stageable => {
            s.updater.intent = Some(when_idle);
            super::apply(s, UpdaterAction::Download);
        }
        _ => {}
    }
}

/// Take a one-click install on from the phase it has reached.
pub(super) fn carry_on(s: &mut AppState) {
    let Some(when_idle) = s.updater.intent else {
        return;
    };
    match &s.updater.phase {
        Phase::Staged(st) | Phase::Waiting(st) => {
            let version = st.version.clone();
            s.updater.intent = None;
            // An ineligible install keeps the staged banner and its copy.
            begin(s, &version, when_idle);
        }
        Phase::Available(o) if o.stageable => super::apply(s, UpdaterAction::Download),
        Phase::Checking | Phase::Downloading { .. } | Phase::Failed { .. } => {}
        _ => s.updater.intent = None,
    }
}

pub(super) fn cancel(s: &mut AppState) {
    if let Phase::Waiting(st) = &s.updater.phase {
        s.updater.phase = Phase::Staged(st.clone());
    }
}

pub(super) fn begin(s: &mut AppState, version: &str, when_idle: bool) {
    if !when_idle && !ensure_idle(s) {
        return;
    }
    let (Phase::Staged(st) | Phase::Waiting(st)) = &s.updater.phase else {
        return;
    };
    if !eligible(st) || st.version != version {
        return;
    }
    s.updater.dismissed = false;
    if when_idle {
        s.updater.phase = Phase::Waiting(st.clone());
        run_waiting(s);
    } else {
        let cmd = UpdaterCmd::Prepare(st.clone());
        s.updater.phase = Phase::Preparing { when_idle };
        s.send(crate::backend::Command::Updater(cmd));
    }
}

/// Wait for explicit terminal closure. A PTY with no known foreground
/// command may still have background jobs, an editor or unsent input.
pub(super) fn run_waiting(s: &mut AppState) {
    let Phase::Waiting(st) = &s.updater.phase else {
        return;
    };
    if s.updater
        .channel
        .as_deref()
        .is_some_and(|a| a != super::channel(s))
    {
        cancel(s);
        return;
    }
    if !s.hydrated || s.confirm.is_some() || !idle(s, true) {
        return;
    }
    let cmd = UpdaterCmd::Prepare(st.clone());
    s.updater.phase = Phase::Preparing { when_idle: true };
    s.send(crate::backend::Command::Updater(cmd));
}

pub(super) fn finish(s: &mut AppState, result: Result<std::sync::Arc<Prepared>, String>) {
    let Phase::Preparing { when_idle } = s.updater.phase else {
        return;
    };
    if s.updater.restart.is_some() {
        return;
    }
    let result = result.and_then(|ready| {
        if !idle(s, when_idle)
            || s.confirm.is_some()
            || s.updater
                .channel
                .as_deref()
                .is_some_and(|a| a != super::channel(s))
        {
            return Err(
                "Activity or the update channel changed. Check for updates again when ready."
                    .into(),
            );
        }
        std::sync::Arc::try_unwrap(ready)
            .map_err(|_| "An update is already being processed.".into())
    });
    match result {
        // Swapping the bundle is one rename; a package or installer step
        // can sit on a password prompt, so it goes to the worker.
        #[cfg(target_os = "macos")]
        Ok(ready) => applied(s, ready.activate()),
        #[cfg(not(target_os = "macos"))]
        Ok(ready) => s.send(crate::backend::Command::Updater(UpdaterCmd::Apply(
            std::sync::Arc::new(ready),
        ))),
        Err(error) => failed(s, error),
    }
}

/// The new build is in place (or its installer is ready): quit into it.
pub(super) fn applied(s: &mut AppState, result: Result<Restart, String>) {
    match result {
        Ok(restart) => {
            // A turn started while a password prompt was up is not cut off.
            #[cfg(not(target_os = "macos"))]
            if !idle(s, false) && restart.installed() {
                s.updater.phase = Phase::Idle;
                s.toasts.push(
                    ToastKind::Info,
                    "Update installed. It starts the next time you open Claudette.",
                );
                return;
            }
            s.updater.restart = Some(Box::new(restart));
            s.act(Action::Os(crate::os::OsAction::QuitConfirmed));
        }
        Err(error) => failed(s, error),
    }
}

fn failed(s: &mut AppState, error: String) {
    s.updater.dismissed = false;
    s.updater.phase = Phase::Failed {
        error,
        download: true,
    };
}
