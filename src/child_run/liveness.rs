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

#[cfg(windows)]
pub fn pid_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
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
        return false;
    }
    let mut code: u32 = 0;
    // SAFETY: handle is a valid process handle; code is a writable u32.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: handle is non-null and owned here.
    unsafe {
        CloseHandle(handle);
    }
    ok != 0 && code as i32 == STILL_ACTIVE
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
}
