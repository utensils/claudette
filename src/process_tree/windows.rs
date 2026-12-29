//! Windows process listing via a Toolhelp32 snapshot. argv is not read.

use std::io;
use std::mem;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

use super::ProcessInfo;

/// Every process in one snapshot: pid, ppid and exe name. Start times are
/// looked up lazily with [`start_time_ms`].
pub(super) fn list_all() -> io::Result<Vec<ProcessInfo>> {
    // SAFETY: plain FFI; the handle is closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut out = Vec::new();
    // SAFETY: PROCESSENTRY32W is plain old data; dwSize set as required.
    let mut entry: PROCESSENTRY32W = unsafe { mem::zeroed() };
    entry.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `snap` is a valid snapshot handle and `entry` is initialised.
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while ok {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        out.push(ProcessInfo {
            pid: entry.th32ProcessID,
            ppid: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            argv: Vec::new(),
            started_at_ms: None,
        });
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    // SAFETY: `snap` came from CreateToolhelp32Snapshot.
    unsafe { CloseHandle(snap) };
    Ok(out)
}

/// Exe name of one process, as in [`list_all`]. `Ok(None)` when it is not
/// running.
pub(super) fn process_name(pid: u32) -> io::Result<Option<String>> {
    // SAFETY: plain FFI; a null handle means failure, else closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(None);
        }
        return listed_name(pid);
    }
    // A process that somebody still has a handle to can be opened after its
    // end. The snapshot does not have it any more.
    let exited = times(handle).is_some_and(|(_, exited)| exited != 0);
    let path = if exited { None } else { image_path(handle) };
    // SAFETY: `handle` came from OpenProcess.
    unsafe { CloseHandle(handle) };
    match path {
        _ if exited => Ok(None),
        Some(path) => Ok(path.rsplit('\\').next().map(str::to_string)),
        None => listed_name(pid),
    }
}

/// For the few processes that may not be opened: the snapshot has their names.
fn listed_name(pid: u32) -> io::Result<Option<String>> {
    let listed = list_all()?.into_iter().find(|p| p.pid == pid);
    Ok(listed.map(|p| p.name))
}

fn image_path(handle: HANDLE) -> Option<String> {
    // The longest path Windows has.
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    // SAFETY: `handle` is valid, and `buf` holds `len` writable u16s.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
    } != 0;
    ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

/// Creation time of `pid` in epoch ms, or `None` if it exited or is
/// protected.
pub(super) fn start_time_ms(pid: u32) -> Option<u64> {
    // SAFETY: plain FFI; a null handle means failure, else closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let times = times(handle);
    // SAFETY: `handle` came from OpenProcess.
    unsafe { CloseHandle(handle) };
    // FILETIME counts 100 ns intervals since 1601-01-01.
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let (created, _) = times?;
    created.checked_sub(EPOCH_DIFF_100NS).map(|t| t / 10_000)
}

/// When the process was created and when it exited (0 while it runs), as
/// FILETIME ticks.
fn times(handle: HANDLE) -> Option<(u64, u64)> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `handle` is valid; the four out-pointers are writable.
    let ok =
        unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    ok.then(|| (ticks(created), ticks(exited)))
}
