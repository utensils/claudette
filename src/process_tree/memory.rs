//! How much memory processes hold, and how much there is.

use super::ProcessInfo;

/// What the computer has, in bytes.
pub fn total() -> Option<u64> {
    #[cfg(unix)]
    {
        // SAFETY: `sysconf` has no preconditions.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        let (pages, size) = (u64::try_from(pages).ok()?, u64::try_from(size).ok()?);
        Some(pages * size).filter(|n| *n > 0)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: plain old data; its size is set as required.
        let mut all: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        all.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `all` is writable.
        (unsafe { GlobalMemoryStatusEx(&mut all) } != 0).then_some(all.ullTotalPhys)
    }
    #[cfg(not(any(unix, windows)))]
    None
}

/// What each of `roots` holds together with everything it started, in bytes.
/// Lists all processes once.
pub fn of_trees(roots: &[u32]) -> Vec<u64> {
    #[cfg(target_os = "linux")]
    let all = super::linux::list_all();
    #[cfg(target_os = "macos")]
    let all = super::macos::list_all();
    #[cfg(windows)]
    let all = super::windows::list_all();
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let all: std::io::Result<Vec<ProcessInfo>> = Ok(Vec::new());
    let all: Vec<ProcessInfo> = all.unwrap_or_default();
    #[cfg(windows)]
    let started_at = {
        let mut cache = std::collections::HashMap::<u32, Option<u64>>::new();
        move |p: &ProcessInfo| {
            *cache
                .entry(p.pid)
                .or_insert_with(|| super::windows::start_time_ms(p.pid))
        }
    };
    #[cfg(not(windows))]
    let mut started_at = |p: &ProcessInfo| p.started_at_ms;
    roots
        .iter()
        .map(|root| {
            let below = super::walk(*root, &all, None, &mut started_at);
            let below = below.iter().map(|p| of(p.pid));
            of(*root) + below.sum::<u64>()
        })
        .collect()
}

/// What one process holds; 0 when that cannot be read.
fn of(pid: u32) -> u64 {
    #[cfg(target_os = "linux")]
    {
        let read = || {
            let all = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
            let pages: u64 = all.split_whitespace().nth(1)?.parse().ok()?;
            // SAFETY: `sysconf` has no preconditions.
            let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            Some(pages * u64::try_from(size).ok()?)
        };
        read().unwrap_or(0)
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: plain old data; all-zero is a valid value.
        let mut info: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is what this flavour writes.
        let got = unsafe {
            libc::proc_pid_rusage(
                pid as libc::c_int,
                libc::RUSAGE_INFO_V0,
                (&raw mut info).cast(),
            )
        };
        // Counts what is compressed, too.
        if got == 0 { info.ri_phys_footprint } else { 0 }
    }
    #[cfg(windows)]
    {
        super::windows::memory(pid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = pid;
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_and_what_it_started_are_counted_together() {
        let total = total().unwrap();
        let me = std::process::id();
        let alone = of(me);
        assert!((1 << 20..total).contains(&alone), "{alone} of {total}");
        #[cfg(unix)]
        {
            let mut child = crate::process::std_command("sleep")
                .arg("60")
                .spawn()
                .unwrap();
            let theirs = of_trees(&[child.id()])[0];
            let all = of_trees(&[me, child.id()]);
            let _ = child.kill();
            let _ = child.wait();
            assert!(theirs > 0 && all[1] > 0);
            assert!(all[0] > theirs, "{all:?} {theirs}");
        }
        assert_eq!(of_trees(&[0])[0], 0);
    }
}
