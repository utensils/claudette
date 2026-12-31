//! macOS process listing via libproc and `sysctl(KERN_PROCARGS2)`.

use std::ffi::CStr;
use std::io;
use std::mem;

use super::ProcessInfo;
use super::procargs::parse_procargs2;

/// Every process this user can see: pid, ppid, name and start time. argv
/// is left empty; [`read_argv`] fills it for the processes that matter.
pub(super) fn list_all() -> io::Result<Vec<ProcessInfo>> {
    let pids = list_pids()?;
    Ok(pids.into_iter().filter_map(bsd_info).collect())
}

/// Start time of one process, from the same `proc_pidinfo` record as
/// [`list_all`].
pub(super) fn start_time_ms(pid: u32) -> Option<u64> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    bsd_info(pid)?.started_at_ms
}

/// Every process that runs, of every user and also setuid ones, which
/// `proc_pidinfo` does not describe. Not one that ended and was not waited for.
pub(super) fn list_running() -> io::Result<Vec<ProcessInfo>> {
    let raw = kinfo(libc::KERN_PROC_ALL, 0)?;
    Ok(raw.as_chunks().0.iter().filter_map(running).collect())
}

/// Start time of one process of [`list_running`]. For a process that
/// [`start_time_ms`] can read, the same.
pub(super) fn running_start_ms(pid: u32) -> Option<u64> {
    let raw = kinfo(libc::KERN_PROC_PID, libc::c_int::try_from(pid).ok()?).ok()?;
    let info = raw.as_chunks().0.iter().find_map(running)?;
    info.started_at_ms.filter(|_| info.pid == pid)
}

/// Another one for each start of the machine.
pub(super) fn boot_id() -> Option<String> {
    let mut buf = [0u8; 64];
    let mut size = buf.len();
    // SAFETY: `buf` has `size` writable bytes, and the name ends with NUL.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    let id = CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok()?;
    (rc == 0 && !id.is_empty()).then(|| id.to_string())
}

// `struct kinfo_proc` of `<sys/sysctl.h>`, which libc does not have: its size,
// and where the fields used here are. The same on arm64 and x86_64.
const KINFO_SIZE: usize = 648;
const START_SECONDS: usize = 0;
const START_MICROS: usize = 8;
const STATE: usize = 36;
const PID: usize = 40;
const NAME: std::ops::Range<usize> = 243..260;
const PARENT: usize = 560;

/// `None` for a process that ended.
fn running(raw: &[u8; KINFO_SIZE]) -> Option<ProcessInfo> {
    let number = |at: usize| Some(i32::from_ne_bytes(raw.get(at..at + 4)?.try_into().ok()?));
    if u32::from(*raw.get(STATE)?) == libc::SZOMB {
        return None;
    }
    let seconds = raw.get(START_SECONDS..START_SECONDS + 8)?.try_into();
    let seconds = u64::try_from(i64::from_ne_bytes(seconds.ok()?)).ok()?;
    let micros = u64::try_from(number(START_MICROS)?).ok()?;
    let name = raw.get(NAME)?.split(|b| *b == 0).next()?;
    Some(ProcessInfo {
        pid: u32::try_from(number(PID)?).ok()?,
        ppid: u32::try_from(number(PARENT)?).ok()?,
        name: String::from_utf8_lossy(name).into_owned(),
        argv: Vec::new(),
        started_at_ms: (seconds > 0).then_some(seconds * 1000 + micros / 1000),
    })
}

/// The `kinfo_proc`s of a `KERN_PROC` query, one after the other.
fn kinfo(query: libc::c_int, arg: libc::c_int) -> io::Result<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, query, arg];
    let mut read = |buf: *mut libc::c_void, size: &mut usize| {
        // SAFETY: `buf` is null, which asks for the size, or has `size`
        // writable bytes; the kernel stores the real length in `size`.
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf,
                size,
                std::ptr::null_mut(),
                0,
            )
        };
        match rc {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    };
    // More processes than room, when many began since the size was asked for.
    for _ in 0..5 {
        let mut size = 0;
        read(std::ptr::null_mut(), &mut size)?;
        size += 64 * KINFO_SIZE;
        let mut buf = vec![0u8; size];
        match read(buf.as_mut_ptr().cast(), &mut size) {
            Ok(()) => {
                buf.truncate(size);
                return Ok(buf);
            }
            Err(e) if e.raw_os_error() == Some(libc::ENOMEM) => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::OutOfMemory.into())
}

/// Name of one process. `Ok(None)` when it is not running, or not this user's
/// to inspect, as in [`list_all`].
pub(super) fn process_name(pid: u32) -> io::Result<Option<String>> {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return Ok(None);
    };
    if let Some(info) = bsd_info(pid) {
        return Ok(Some(info.name));
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH | libc::EPERM) => Ok(None),
        _ => Err(error),
    }
}

fn list_pids() -> io::Result<Vec<libc::pid_t>> {
    // SAFETY: a null buffer asks only for the current count.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return Err(io::Error::last_os_error());
    }
    // Headroom for processes spawned between the two calls.
    let cap = n as usize + 64;
    let mut pids: Vec<libc::pid_t> = vec![0; cap];
    let bytes = (cap * mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: `pids` holds `bytes` bytes of writable pid_t storage.
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    pids.truncate((n as usize).min(cap));
    pids.retain(|&p| p > 0);
    Ok(pids)
}

fn bsd_info(pid: libc::pid_t) -> Option<ProcessInfo> {
    // SAFETY: proc_bsdinfo is plain old data; all-zero is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is `size` bytes of writable storage.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    // Exited, or not ours to inspect.
    if got != size {
        return None;
    }
    let name = c_chars(&info.pbi_name)
        .filter(|s| !s.is_empty())
        .or_else(|| c_chars(&info.pbi_comm))
        .unwrap_or_default();
    let started_at_ms = (info.pbi_start_tvsec > 0)
        .then(|| info.pbi_start_tvsec * 1000 + info.pbi_start_tvusec / 1000);
    Some(ProcessInfo {
        pid: info.pbi_pid,
        ppid: info.pbi_ppid,
        name,
        argv: Vec::new(),
        started_at_ms,
    })
}

fn c_chars(chars: &[libc::c_char]) -> Option<String> {
    // SAFETY: c_char and u8 have the same size and alignment.
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(chars.as_ptr().cast(), chars.len()) };
    CStr::from_bytes_until_nul(bytes)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
}

/// argv for `pid`, or empty when the kernel refuses (other user, zombie,
/// exited). Never includes the environment block.
pub(super) fn read_argv(pid: u32) -> Vec<String> {
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return Vec::new();
    };
    let Some(max) = arg_max() else {
        return Vec::new();
    };
    let mut buf = vec![0u8; max];
    let mut size = buf.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: `buf` has `size` writable bytes; the kernel writes at most
    // that many and stores the real length back into `size`.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Vec::new();
    }
    buf.truncate(size.min(buf.len()));
    parse_procargs2(&buf)
}

fn arg_max() -> Option<usize> {
    let mut max: libc::c_int = 0;
    let mut size = mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: `max` is a writable c_int and `size` says so.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            (&mut max as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && max > 0).then_some(max as usize)
}
