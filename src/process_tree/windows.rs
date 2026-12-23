//! Windows process listing via a Toolhelp32 snapshot. argv is not read.

use std::io;
use std::mem;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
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

/// Whether the process has ended, though someone's handle keeps its pid.
pub(super) fn exited(pid: u32) -> bool {
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain FFI; a null handle means failure, else closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = STILL_ACTIVE;
    // SAFETY: `handle` is valid and `code` is writable.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
    // SAFETY: `handle` came from OpenProcess.
    unsafe { CloseHandle(handle) };
    ok && code != STILL_ACTIVE
}

/// Creation time of `pid` in epoch ms, or `None` if it exited or is
/// protected.
pub(super) fn start_time_ms(pid: u32) -> Option<u64> {
    // SAFETY: plain FFI; a null handle means failure, else closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `handle` is valid; the four out-pointers are writable.
    let ok =
        unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
    // SAFETY: `handle` came from OpenProcess.
    unsafe { CloseHandle(handle) };
    if !ok {
        return None;
    }
    // FILETIME counts 100 ns intervals since 1601-01-01.
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    ticks.checked_sub(EPOCH_DIFF_100NS).map(|t| t / 10_000)
}

/// Memory that nobody else can use because of `pid`, in bytes.
pub(super) fn memory(pid: u32) -> u64 {
    // SAFETY: plain FFI; a null handle means failure, else closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return 0;
    }
    // SAFETY: plain old data; all-zero is a valid value.
    let mut all: PROCESS_MEMORY_COUNTERS = unsafe { mem::zeroed() };
    let size = mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `handle` is valid and `all` holds `size` writable bytes.
    let ok = unsafe { K32GetProcessMemoryInfo(handle, &mut all, size) } != 0;
    // SAFETY: `handle` came from OpenProcess.
    unsafe { CloseHandle(handle) };
    if ok { all.PagefileUsage as u64 } else { 0 }
}
