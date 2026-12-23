//! A Windows Job Object that owns a process and everything it starts.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, OpenThread, PROCESS_SET_QUOTA,
    PROCESS_TERMINATE, ResumeThread, THREAD_SUSPEND_RESUME,
};

/// Creation flags for a process that joins a job before it runs: without a
/// console window, and not running until [`resume`].
pub const SUSPENDED: u32 = CREATE_NO_WINDOW | CREATE_SUSPENDED;

/// Let a process run that was started [`SUSPENDED`]. It has one thread.
pub fn resume(pid: u32) -> bool {
    // SAFETY: plain FFI; the handle is closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return false;
    }
    // SAFETY: plain old data; dwSize set as required.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
    let mut resumed = false;
    // SAFETY: `snap` is a valid snapshot handle and `entry` is initialised.
    let mut more = unsafe { Thread32First(snap, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: plain FFI; a null handle means failure, else closed.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if !thread.is_null() {
                // SAFETY: `thread` is valid and closed exactly once.
                unsafe {
                    resumed |= ResumeThread(thread) != u32::MAX;
                    CloseHandle(thread);
                }
            }
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snap, &mut entry) } != 0;
    }
    // SAFETY: `snap` came from CreateToolhelp32Snapshot.
    unsafe { CloseHandle(snap) };
    resumed
}

/// An owned job handle, closed on drop.
pub struct JobObject(HANDLE);

// SAFETY: a job handle is a process-wide kernel object reference with no
// thread affinity; the calls made through it are thread-safe.
unsafe impl Send for JobObject {}
unsafe impl Sync for JobObject {}

impl JobObject {
    /// A kill-on-close job containing process `pid`; `None` when any step
    /// fails (the caller then falls back to killing only the shell).
    pub fn with_process(pid: u32) -> Option<Self> {
        // SAFETY: null attributes/name are documented as valid.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return None;
        }
        // Owned from here, so every early return closes the handle.
        let job = Self(raw);
        // SAFETY: all-zero is a valid value for this plain-data struct.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a live struct of exactly the size passed.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        // SAFETY: plain OpenProcess; a null result is handled below.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if process.is_null() {
            return None;
        }
        // SAFETY: both handles are valid; the process handle is closed
        // right after, as the job keeps its own reference.
        let assigned = unsafe { AssignProcessToJobObject(job.0, process) };
        // SAFETY: `process` was opened above and is closed exactly once.
        unsafe { CloseHandle(process) };
        (assigned != 0).then_some(job)
    }

    /// Kill every process in the job.
    pub fn terminate(&self) {
        // SAFETY: `self.0` is a valid job handle for the object's life.
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        // SAFETY: the handle is owned and closed exactly once; closing the
        // last handle kills any remaining members (KILL_ON_JOB_CLOSE).
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;

    #[test]
    fn a_suspended_process_runs_only_in_its_job() {
        let mut cmd = crate::process::std_command("cmd");
        cmd.args(["/C", "exit", "7"]).creation_flags(SUSPENDED);
        let mut child = cmd.spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none(), "it ran");
        let _job = JobObject::with_process(child.id()).expect("a job");
        assert!(resume(child.id()));
        assert_eq!(child.wait().unwrap().code(), Some(7));
    }
}
