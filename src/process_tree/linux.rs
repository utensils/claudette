//! Linux process listing via `/proc`.

use std::fs;
use std::io;

use super::ProcessInfo;

/// Every process in `/proc`: pid, ppid, `comm` and start time. argv is
/// left empty; [`read_argv`] fills it for the processes that matter.
pub(super) fn list_all() -> io::Result<Vec<ProcessInfo>> {
    list(|_| true)
}

/// [`list_all`] without processes that ended and were not waited for yet.
pub(super) fn list_running() -> io::Result<Vec<ProcessInfo>> {
    list(|stat| !has_ended(stat))
}

/// Field 3 of `/proc/<pid>/stat`: a zombie, or dead.
fn has_ended(stat: &str) -> bool {
    let after_comm = stat.rfind(')').and_then(|at| stat.get(at + 1..));
    after_comm.is_some_and(|rest| rest.trim_start().starts_with(['Z', 'X', 'x']))
}

fn list(wanted: impl Fn(&str) -> bool) -> io::Result<Vec<ProcessInfo>> {
    let clock = Clock::read();
    let mut out = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        // Exited between readdir and read: skip.
        let Ok(stat) = read_stat(pid) else {
            continue;
        };
        if wanted(&stat)
            && let Some(info) = parse_stat(pid, &stat, clock)
        {
            out.push(info);
        }
    }
    Ok(out)
}

/// Start time of one process, read from `/proc/<pid>/stat` with the same
/// arithmetic as [`list_all`].
pub(super) fn start_time_ms(pid: u32) -> Option<u64> {
    let stat = read_stat(pid).ok()?;
    parse_stat(pid, &stat, Clock::read())?.started_at_ms
}

/// `comm` of one process. `Ok(None)` when it is not running.
pub(super) fn process_name(pid: u32) -> io::Result<Option<String>> {
    match read_stat(pid) {
        Ok(stat) => match parse_stat(pid, &stat, Clock::read()) {
            Some(info) => Ok(Some(info.name)),
            None => Err(io::ErrorKind::InvalidData.into()),
        },
        // ESRCH: it exited between the open and the read.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The boot and the clock tick in it at which the process started. Unlike
/// [`start_time_ms`] this does not change with the wall clock, which `btime`
/// follows.
pub(super) fn start_id(pid: u32) -> Option<String> {
    let boot = boot_id()?;
    let stat = read_stat(pid).ok()?;
    let ticks = start_ticks(&stat)?;
    Some(format!("{boot}-{ticks}"))
}

pub(super) fn boot_id() -> Option<String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().to_string())
}

/// `/proc/<pid>/stat`. The name in it is cut to 15 bytes, which can be in the
/// middle of a character.
fn read_stat(pid: u32) -> io::Result<String> {
    fs::read(format!("/proc/{pid}/stat")).map(|raw| String::from_utf8_lossy(&raw).into_owned())
}

/// Field 22 of `/proc/<pid>/stat`.
fn start_ticks(stat: &str) -> Option<u64> {
    let after_comm = stat.get(stat.rfind(')')? + 1..)?;
    after_comm.split_whitespace().nth(19)?.parse().ok()
}

/// `/proc/<pid>/cmdline` split on NUL; empty when unreadable.
pub(super) fn read_argv(pid: u32) -> Vec<String> {
    let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return Vec::new();
    };
    let raw = raw.strip_suffix(&[0]).unwrap_or(&raw);
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

/// What turns a `starttime` (clock ticks since boot) into epoch ms.
#[derive(Clone, Copy)]
struct Clock {
    boot_ms: Option<u64>,
    ticks_per_sec: u64,
}

impl Clock {
    fn read() -> Self {
        let boot_ms = fs::read_to_string("/proc/stat").ok().and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("btime "))
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|secs| secs * 1000)
        });
        // SAFETY: sysconf has no preconditions.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Self {
            boot_ms,
            ticks_per_sec: if hz > 0 { hz as u64 } else { 100 },
        }
    }
}

/// Parse `/proc/<pid>/stat`. `comm` sits in parentheses and may itself
/// contain `)` or spaces, so split at the last `)`.
fn parse_stat(pid: u32, stat: &str, clock: Clock) -> Option<ProcessInfo> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat.get(open + 1..close)?.to_string();
    // Fields after comm start at field 3 (state); ppid is 4, starttime 22.
    let fields: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    let ppid = fields.get(1)?.parse::<u32>().ok()?;
    let started_at_ms = fields
        .get(19)
        .and_then(|t| t.parse::<u64>().ok())
        .and_then(|ticks| Some(clock.boot_ms? + ticks * 1000 / clock.ticks_per_sec));
    Some(ProcessInfo {
        pid,
        ppid,
        name,
        argv: Vec::new(),
        started_at_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_awkward_comm() {
        let clock = Clock {
            boot_ms: Some(1_000_000),
            ticks_per_sec: 100,
        };
        let stat =
            "4242 (we ird) name) S 77 4242 77 0 -1 4194560 100 0 0 0 1 0 0 0 20 0 1 0 250 1000 10";
        let p = parse_stat(4242, stat, clock).unwrap();
        assert_eq!(p.name, "we ird) name");
        assert_eq!(p.ppid, 77);
        assert_eq!(start_ticks(stat), Some(250));
        assert_eq!(p.started_at_ms, Some(1_000_000 + 2_500));
    }

    #[test]
    fn an_ended_process_is_told_by_its_state_not_its_name() {
        assert!(has_ended("4242 (sh) Z 1 4242"));
        assert!(!has_ended("4242 (sh) Z) S 1 4242"));
        assert!(!has_ended("4242 (Z) R 1 4242"));
    }

    #[test]
    fn missing_btime_means_unknown_start() {
        let clock = Clock {
            boot_ms: None,
            ticks_per_sec: 100,
        };
        let stat = "1 (init) S 0 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0";
        assert_eq!(parse_stat(1, stat, clock).unwrap().started_at_ms, None);
    }

    #[test]
    fn rejects_garbage() {
        let clock = Clock::read();
        assert!(parse_stat(1, "", clock).is_none());
        assert!(parse_stat(1, "1 (x) S notanumber", clock).is_none());
    }
}
