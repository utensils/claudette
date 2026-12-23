//! Whether this instance runs background automation: the scheduler loop,
//! the factory supervisor, SCM polling, remote auto-connect, the startup
//! sweeps (orphaned child runs, workflow activities, worktree trash) and OS
//! notifications.
//!
//! Decided once in `main` before the backend starts, from `--no-background`
//! / `CLAUDETTE_EGUI_NO_BACKGROUND` and the data-dir lock (`os::data_lock`).
//! Until then (unit tests) it reads as enabled.

use std::sync::OnceLock;

/// Why automation is off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// `--no-background` or `CLAUDETTE_EGUI_NO_BACKGROUND=1` (benchmarks,
    /// visual captures).
    Flag,
    /// Another instance holds `<data_dir>/.claudette-desktop.lock`.
    LockHeld,
    /// Another desktop app advertises itself live in the shared CLI
    /// discovery file for the default data dir.
    PeerDesktop(u32),
    /// The lock could not be taken (I/O error): fail safe.
    LockError(String),
}

static POLICY: OnceLock<Option<Blocked>> = OnceLock::new();

/// Record the decision (first call wins).
pub fn set(blocked: Option<Blocked>) {
    let _ = POLICY.set(blocked);
}

/// Background automation may run.
pub fn enabled() -> bool {
    blocked().is_none()
}

/// Why it is off, if it is.
pub fn blocked() -> Option<&'static Blocked> {
    POLICY.get().and_then(Option::as_ref)
}

/// `CLAUDETTE_EGUI_NO_BACKGROUND`: any value but empty, `0`, `false`, `no`
/// or `off` turns automation off.
pub fn env_flag(value: Option<&std::ffi::OsStr>) -> bool {
    let Some(v) = value else { return false };
    let v = v.to_string_lossy();
    let v = v.trim();
    !(v.is_empty()
        || v == "0"
        || v.eq_ignore_ascii_case("false")
        || v.eq_ignore_ascii_case("no")
        || v.eq_ignore_ascii_case("off"))
}

/// Decide the policy from the flag and the lock outcome. `peer`: the live
/// pid in the shared discovery file when this instance uses the default
/// data dir (installed Tauri versions do not take the lock file).
pub fn decide(
    no_background: bool,
    lock: &Result<super::data_lock::DataDirLock, super::data_lock::LockError>,
    peer: Option<u32>,
) -> Option<Blocked> {
    use super::data_lock::LockError;
    if no_background {
        return Some(Blocked::Flag);
    }
    match lock {
        Err(LockError::Held) => Some(Blocked::LockHeld),
        Err(LockError::Io(e)) => Some(Blocked::LockError(e.to_string())),
        Ok(_) => peer.map(Blocked::PeerDesktop),
    }
}

/// The banner text for a lock conflict (`None` for the deliberate flag).
pub fn banner_text(b: &Blocked) -> Option<String> {
    match b {
        Blocked::Flag => None,
        Blocked::LockHeld => Some(
            "Another Claudette window is already using this data directory. Background \
             automation (schedules, factories, PR polling, remote reconnects, notifications) \
             is off in this window. Quit the other instance and relaunch to turn it back on."
                .into(),
        ),
        Blocked::PeerDesktop(pid) => Some(format!(
            "Another Claudette app (pid {pid}) is running on this data directory. Background \
             automation (schedules, factories, PR polling, remote reconnects, notifications) \
             is off in this window. Quit the other app and relaunch to turn it back on."
        )),
        Blocked::LockError(e) => Some(format!(
            "Could not lock the data directory ({e}). Background automation is off in this \
             window so it cannot run against another instance's database."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::data_lock::{self, LockError};
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn env_flag_truthiness() {
        assert!(!env_flag(None));
        for off in ["", "0", "false", "No", "OFF", " "] {
            assert!(!env_flag(Some(OsStr::new(off))), "{off:?}");
        }
        for on in ["1", "true", "yes", "on"] {
            assert!(env_flag(Some(OsStr::new(on))), "{on:?}");
        }
    }

    #[test]
    fn decide_prefers_the_flag_then_the_lock_then_a_peer() {
        let dir = tempfile::tempdir().unwrap();
        let held = data_lock::acquire(dir.path());
        assert!(held.is_ok());
        assert_eq!(decide(true, &held, None), Some(Blocked::Flag));
        assert_eq!(decide(false, &held, None), None);
        assert_eq!(decide(false, &held, Some(7)), Some(Blocked::PeerDesktop(7)));
        let second = data_lock::acquire(dir.path());
        assert!(matches!(second, Err(LockError::Held)));
        assert_eq!(decide(false, &second, None), Some(Blocked::LockHeld));
        let io = Err(LockError::Io(std::io::Error::other("boom")));
        assert!(matches!(
            decide(false, &io, None),
            Some(Blocked::LockError(_))
        ));
    }

    #[test]
    fn only_conflicts_show_a_banner() {
        assert!(banner_text(&Blocked::Flag).is_none());
        assert!(banner_text(&Blocked::LockHeld).is_some());
        assert!(banner_text(&Blocked::PeerDesktop(3)).unwrap().contains('3'));
        assert!(banner_text(&Blocked::LockError("x".into())).is_some());
    }

    #[test]
    fn unset_policy_reads_enabled() {
        // Tests never call `set`, so every gate stays open.
        assert!(enabled());
    }
}
