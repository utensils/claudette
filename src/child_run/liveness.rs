//! Read-only process liveness probe used to mark abandoned child runs `lost`.
//! It never sends a signal (`kill(pid, 0)` only checks permission and
//! existence) and never opens a handle with more than query rights.

/// Whether `pid` names a live process. Callers must reject `pid == 0` and
/// values above `i32::MAX` before relying on this: on Unix those address a
/// process group, which reads as alive forever.
#[cfg(unix)]
pub fn pid_is_alive(pid: u32) -> bool {
    let Ok(raw) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    // SAFETY: signal 0 performs only the existence/permission check.
    let r = unsafe { libc::kill(raw, 0) };
    if r == 0 {
        return true;
    }
    // EPERM: the process exists but belongs to someone else.
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// `ERROR_INVALID_PARAMETER`: what `OpenProcess` reports for a pid that
/// names no process.
#[cfg_attr(not(windows), allow(dead_code))]
const WIN_ERROR_INVALID_PARAMETER: u32 = 87;

/// Classify an `OpenProcess` failure. Only "no such process" means dead;
/// access denied (another user's or a protected process) and anything
/// indeterminate count as alive, so a live run is never marked `lost`.
#[cfg_attr(not(windows), allow(dead_code))]
fn win_alive_after_open_failure(last_error: u32) -> bool {
    last_error != WIN_ERROR_INVALID_PARAMETER
}

/// Classify the exit-code query on an opened process: `None` when the query
/// itself failed (indeterminate, so alive).
#[cfg_attr(not(windows), allow(dead_code))]
fn win_alive_from_exit_code(exit_code: Option<u32>) -> bool {
    const STILL_ACTIVE: u32 = 259;
    exit_code.is_none_or(|code| code == STILL_ACTIVE)
}

#[cfg(windows)]
pub fn pid_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess returns a valid handle or NULL; a non-null handle
    // is always closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        // SAFETY: reads the calling thread's last-error value.
        return win_alive_after_open_failure(unsafe { GetLastError() });
    }
    let mut code: u32 = 0;
    // SAFETY: handle is a valid process handle; code is a writable u32.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: handle is non-null and owned here.
    unsafe {
        CloseHandle(handle);
    }
    win_alive_from_exit_code((ok != 0).then_some(code))
}

#[cfg(not(any(unix, windows)))]
pub fn pid_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_run_liveness_sees_self_and_rejects_group_pids() {
        assert!(pid_is_alive(std::process::id()));
        assert!(!pid_is_alive(0));
        #[cfg(unix)]
        assert!(!pid_is_alive(u32::MAX));
    }

    #[test]
    fn child_run_windows_liveness_treats_denied_or_unknown_as_alive() {
        const ERROR_ACCESS_DENIED: u32 = 5;
        // Only "no such process" is dead.
        assert!(!win_alive_after_open_failure(WIN_ERROR_INVALID_PARAMETER));
        assert!(win_alive_after_open_failure(ERROR_ACCESS_DENIED));
        assert!(win_alive_after_open_failure(0));
        // Exit-code query: still running, failed query → alive; exited → dead.
        assert!(win_alive_from_exit_code(Some(259)));
        assert!(win_alive_from_exit_code(None));
        assert!(!win_alive_from_exit_code(Some(0)));
        assert!(!win_alive_from_exit_code(Some(1)));
    }
}
