//! Read the descendants of a process, cross-platform, and recognise agent
//! CLIs (Claude Code, Codex, Antigravity, ...) among them.
//!
//! Used to show what an agent's shell commands have spawned (for example a
//! `make review` that runs `claude -p` and `codex exec`) while a chat has
//! running work. Snapshots are read on demand and never persisted.
//!
//! Each OS lists every process once (pid, ppid, name, start time) and the
//! shared walker in this file picks out the subtree. argv is then read only
//! for the selected processes, since it is the expensive part.
//!
//! - Linux: `/proc/<pid>/stat` and `/proc/<pid>/cmdline`.
//! - macOS: `proc_listallpids` + `proc_pidinfo(PROC_PIDTBSDINFO)`, argv via
//!   `sysctl(KERN_PROCARGS2)`.
//! - Windows: a Toolhelp32 snapshot; start time via `GetProcessTimes`;
//!   argv is left empty (reading another process's command line needs PEB
//!   access, which is not worth it for display).
//! - Anything else: `Ok(vec![])`.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::Serialize;

mod classify;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod procargs;
#[cfg(windows)]
mod windows;

pub use classify::classify_argv;

/// Most processes [`descendants`] returns.
pub const MAX_PROCESSES: usize = 256;
/// Deepest level below the root [`descendants`] walks (children are depth 1).
pub const MAX_DEPTH: usize = 16;

/// One process in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    /// Executable name as the OS reports it (Linux `comm` is truncated to
    /// 15 bytes; Windows includes `.exe`).
    pub name: String,
    /// Full argv including argv\[0\]. Empty when the OS would not give it
    /// (permissions, process exited mid-read, or Windows).
    pub argv: Vec<String>,
    /// Process start time in milliseconds since the Unix epoch, when known.
    pub started_at_ms: Option<u64>,
}

/// Agent CLIs [`classify_agent`] recognises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCli {
    Claude,
    Codex,
    Antigravity,
    Gemini,
    CursorAgent,
    Copilot,
}

/// Which agent CLI, if any, `p` is. Tries the OS-reported name first, then
/// argv\[0\] (the Claude Code native binary's file name is its version, so
/// only argv\[0\] says `claude`).
pub fn classify_agent(p: &ProcessInfo) -> Option<AgentCli> {
    let rest = p.argv.get(1..).unwrap_or(&[]);
    classify_argv(&p.name, rest)
        .or_else(|| p.argv.first().and_then(|argv0| classify_argv(argv0, rest)))
}

/// Every descendant of `root_pid` (the root itself excluded), breadth
/// first, at most [`MAX_PROCESSES`] entries and [`MAX_DEPTH`] levels.
///
/// Processes that exit mid-scan are skipped. A child that started before
/// its claimed parent is not followed (the parent pid was reused), where
/// start times are known. Returns `Ok(vec![])` when the root is not running
/// or the OS is unsupported; `Err` only when the process list itself could
/// not be read.
pub fn descendants(root_pid: u32) -> std::io::Result<Vec<ProcessInfo>> {
    if root_pid == 0 {
        return Ok(Vec::new());
    }
    #[cfg(target_os = "linux")]
    {
        let all = linux::list_all()?;
        let mut picked = walk(root_pid, &all, |p| p.started_at_ms);
        for p in &mut picked {
            p.argv = linux::read_argv(p.pid);
        }
        Ok(picked)
    }
    #[cfg(target_os = "macos")]
    {
        let all = macos::list_all()?;
        let mut picked = walk(root_pid, &all, |p| p.started_at_ms);
        for p in &mut picked {
            p.argv = macos::read_argv(p.pid);
        }
        Ok(picked)
    }
    #[cfg(windows)]
    {
        let all = windows::list_all()?;
        let mut cache: HashMap<u32, Option<u64>> = HashMap::new();
        let picked = walk(root_pid, &all, |p| {
            *cache
                .entry(p.pid)
                .or_insert_with(|| windows::start_time_ms(p.pid))
        });
        Ok(picked)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Ok(Vec::new())
    }
}

/// The arguments of a running process, as in [`ProcessInfo::argv`].
pub fn argv(pid: u32) -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        linux::read_argv(pid)
    }
    #[cfg(target_os = "macos")]
    {
        macos::read_argv(pid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        Vec::new()
    }
}

/// The process `pid`, if it runs and this process started it: its name, and
/// what [`start_id`] says. So never another one that has the pid now.
pub fn own_child(pid: u32) -> std::io::Result<Option<(String, String)>> {
    let before = start_id(pid);
    let child = running()?
        .into_iter()
        .find(|p| p.pid == pid && p.ppid == std::process::id());
    let after = start_id(pid).filter(|id| Some(id) == before.as_ref());
    Ok(child.map(|p| p.name).zip(after))
}

/// The executable name of a running process, as in [`ProcessInfo::name`].
/// `Ok(None)` when no such process is running, or it is one that
/// [`descendants`] would not see either, such as another user's on macOS.
/// `Err` when it could not be found out, or on an unsupported OS. Asks only
/// about this process, so it is cheap.
pub fn process_name(pid: u32) -> std::io::Result<Option<String>> {
    if pid == 0 {
        return Ok(None);
    }
    #[cfg(target_os = "linux")]
    {
        linux::process_name(pid)
    }
    #[cfg(target_os = "macos")]
    {
        macos::process_name(pid)
    }
    #[cfg(windows)]
    {
        windows::process_name(pid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// What tells a process from every other one that has or had its pid, or
/// `None` when that cannot be read. Always the same for one process, also when
/// the clock of the machine is set, which moves [`start_time_ms`] on Linux.
/// Only good for a comparison.
pub fn start_id(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::start_id(pid)
    }
    // Also for a setuid program, which `start_time_ms` cannot read.
    #[cfg(target_os = "macos")]
    {
        macos::running_start_ms(pid).map(|ms| ms.to_string())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        start_time_ms(pid).map(|ms| ms.to_string())
    }
}

/// Which start of the machine this is: another value after each one. `None`
/// when it cannot be read, and on Windows.
pub fn boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::boot_id()
    }
    #[cfg(target_os = "macos")]
    {
        macos::boot_id()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Start time of one process in milliseconds since the Unix epoch, or
/// `None` when it is not running, not inspectable, or the OS is
/// unsupported. Comparable with [`ProcessInfo::started_at_ms`] from
/// [`descendants`]: the same pid with a different start time is a different
/// process (the pid was reused).
pub fn start_time_ms(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        linux::start_time_ms(pid)
    }
    #[cfg(target_os = "macos")]
    {
        macos::start_time_ms(pid)
    }
    #[cfg(windows)]
    {
        windows::start_time_ms(pid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

/// Every process running now, without argv. One that ended and that nobody
/// waited for yet is left out. Unlike [`descendants`] it has those of other
/// users on macOS too, and is `Err` on an unsupported OS: an empty answer would
/// say that nothing runs.
pub fn running() -> std::io::Result<Vec<ProcessInfo>> {
    #[cfg(target_os = "linux")]
    {
        linux::list_running()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list_running()
    }
    #[cfg(windows)]
    {
        windows::list_all()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// Those of `roots` that are in `all`, and their descendants in it, found as
/// [`descendants`] does and with its limits for each root.
pub fn with_descendants(all: &[ProcessInfo], roots: &[u32]) -> HashSet<u32> {
    let mut found = HashSet::new();
    for &root in roots {
        // What is below one that was found is already found too.
        if all.iter().any(|p| p.pid == root) && found.insert(root) {
            let below = walk(root, all, |p| {
                p.started_at_ms.or_else(|| start_time_ms(p.pid))
            });
            found.extend(below.iter().map(|p| p.pid));
        }
    }
    found
}

/// The session a process is in: the pid of the process that began it. That pid
/// is not given to another process while the session has a member. `None` when
/// the process is gone, and always on Windows, which has nothing like it.
pub fn session_of(pid: u32) -> Option<u32> {
    #[cfg(unix)]
    {
        let pid = libc::pid_t::try_from(pid).ok().filter(|p| *p > 0)?;
        // SAFETY: getsid only reads, and takes any pid.
        u32::try_from(unsafe { libc::getsid(pid) }).ok()
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// Select the subtree under `root_pid` from a full process list. `start_of`
/// supplies a process's start time (lazily, so Windows only opens the
/// processes it visits). Returned entries carry `started_at_ms` from
/// `start_of`.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    allow(dead_code)
)]
fn walk(
    root_pid: u32,
    all: &[ProcessInfo],
    mut start_of: impl FnMut(&ProcessInfo) -> Option<u64>,
) -> Vec<ProcessInfo> {
    let Some(root) = all.iter().find(|p| p.pid == root_pid) else {
        return Vec::new();
    };
    let mut children: HashMap<u32, Vec<&ProcessInfo>> = HashMap::new();
    for p in all {
        // pid 0 / self-parented entries (Windows idle, macOS kernel_task)
        // would otherwise loop.
        if p.pid != 0 && p.pid != p.ppid {
            children.entry(p.ppid).or_default().push(p);
        }
    }

    let mut out = Vec::new();
    let mut seen: HashSet<u32> = HashSet::from([root_pid]);
    let mut queue: VecDeque<(&ProcessInfo, Option<u64>, usize)> = VecDeque::new();
    let root_start = start_of(root);
    queue.push_back((root, root_start, 0));

    while let Some((parent, parent_start, depth)) = queue.pop_front() {
        if depth >= MAX_DEPTH {
            continue;
        }
        let Some(kids) = children.get(&parent.pid) else {
            continue;
        };
        for &kid in kids {
            if out.len() >= MAX_PROCESSES {
                return out;
            }
            if !seen.insert(kid.pid) {
                continue;
            }
            let kid_start = start_of(kid);
            if let (Some(k), Some(p)) = (kid_start, parent_start)
                && k < p
            {
                // The kid's real parent exited and its pid now belongs to
                // a newer process. Not ours.
                continue;
            }
            let mut info = kid.clone();
            info.started_at_ms = kid_start;
            out.push(info);
            queue.push_back((kid, kid_start, depth + 1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, start: Option<u64>) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            name: format!("p{pid}"),
            argv: Vec::new(),
            started_at_ms: start,
        }
    }

    fn pids(v: &[ProcessInfo]) -> Vec<u32> {
        v.iter().map(|p| p.pid).collect()
    }

    #[test]
    fn walk_excludes_root_and_unrelated() {
        let all = vec![
            p(1, 0, Some(0)),
            p(10, 1, Some(10)),
            p(11, 10, Some(11)),
            p(12, 11, Some(12)),
            p(20, 1, Some(20)),
        ];
        assert_eq!(pids(&walk(10, &all, |p| p.started_at_ms)), vec![11, 12]);
    }

    #[test]
    fn walk_missing_root_is_empty() {
        let all = vec![p(11, 10, None)];
        assert!(walk(10, &all, |p| p.started_at_ms).is_empty());
    }

    #[test]
    fn walk_skips_child_older_than_parent() {
        // 10 started at 100; 11 claims ppid 10 but started at 50, so its
        // real parent was an earlier process with the same pid.
        let all = vec![
            p(10, 1, Some(100)),
            p(11, 10, Some(50)),
            p(12, 11, Some(60)),
        ];
        assert!(walk(10, &all, |p| p.started_at_ms).is_empty());
    }

    #[test]
    fn walk_follows_child_when_start_unknown_or_equal() {
        let all = vec![p(10, 1, Some(100)), p(11, 10, None), p(12, 10, Some(100))];
        assert_eq!(pids(&walk(10, &all, |p| p.started_at_ms)), vec![11, 12]);
    }

    #[test]
    fn running_agrees_with_descendants_on_an_ordinary_process() {
        let own = std::process::id();
        let all = running().unwrap();
        let me = all.iter().find(|p| p.pid == own).unwrap();
        assert_eq!(me.started_at_ms, start_time_ms(own));
        assert!(me.ppid > 0 && !me.name.is_empty());
        assert_eq!(start_id(own), start_id(own));
        assert!(start_id(own).is_some());
        #[cfg(target_os = "macos")]
        assert_eq!(start_id(own), start_time_ms(own).map(|ms| ms.to_string()));
        #[cfg(unix)]
        assert!(boot_id().is_some() && boot_id() == boot_id());
    }

    #[test]
    fn with_descendants_takes_each_root_that_runs_with_all_below_it() {
        let all = vec![
            p(10, 1, Some(10)),
            p(11, 10, Some(11)),
            p(12, 11, Some(12)),
            p(20, 1, Some(20)),
            p(30, 1, Some(30)),
            // Older than its parent: that one has a reused pid.
            p(31, 30, Some(5)),
        ];
        let found = with_descendants(&all, &[11, 10, 30, 99]);
        assert_eq!(found, HashSet::from([10, 11, 12, 30]));
    }

    #[test]
    fn walk_survives_ppid_cycle() {
        // 11 and 12 claim each other; no start times to break the tie.
        let all = vec![
            p(10, 1, None),
            p(11, 12, None),
            p(12, 11, None),
            p(13, 10, None),
        ];
        assert_eq!(pids(&walk(10, &all, |p| p.started_at_ms)), vec![13]);
        let all = vec![p(10, 12, None), p(11, 10, None), p(12, 11, None)];
        assert_eq!(pids(&walk(10, &all, |p| p.started_at_ms)), vec![11, 12]);
    }

    #[test]
    fn walk_ignores_self_parented() {
        let all = vec![p(10, 10, None), p(11, 10, None)];
        assert_eq!(pids(&walk(10, &all, |p| p.started_at_ms)), vec![11]);
    }

    #[test]
    fn walk_caps_depth() {
        let all: Vec<_> = (100..140).map(|pid| p(pid, pid - 1, None)).collect();
        let got = walk(100, &all, |p| p.started_at_ms);
        assert_eq!(got.len(), MAX_DEPTH);
        assert_eq!(got.last().unwrap().pid, 100 + MAX_DEPTH as u32);
    }

    #[test]
    fn walk_caps_count() {
        let mut all = vec![p(1, 0, None)];
        all.extend((2..1000).map(|pid| p(pid, 1, None)));
        assert_eq!(walk(1, &all, |p| p.started_at_ms).len(), MAX_PROCESSES);
    }

    #[test]
    fn walk_records_lazy_start_time() {
        let all = vec![p(10, 1, None), p(11, 10, None)];
        let got = walk(10, &all, |p| Some(u64::from(p.pid) * 1000));
        assert_eq!(got[0].started_at_ms, Some(11_000));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn start_time_matches_descendants_and_is_none_once_gone() {
        let mut child = crate::process::std_command("sh")
            .args(["-c", "sleep 30 & wait"])
            .spawn()
            .expect("spawn sh");
        let root = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let sleep = loop {
            let found = descendants(root).expect("descendants");
            if let Some(s) = found.into_iter().find(|p| p.name == "sleep") {
                break s;
            }
            assert!(std::time::Instant::now() < deadline, "no sleep child");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(sleep.started_at_ms.is_some());
        assert_eq!(start_time_ms(sleep.pid), sleep.started_at_ms);
        assert!(start_time_ms(root).is_some());
        unsafe { libc::kill(sleep.pid as libc::pid_t, libc::SIGKILL) };
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(start_time_ms(root), None);
        assert_eq!(start_time_ms(0), None);
    }

    /// The same answer as the whole list gives, without reading it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn one_process_is_looked_up_without_the_others() {
        #[cfg(target_os = "linux")]
        use linux as os;
        #[cfg(target_os = "macos")]
        use macos as os;

        let mut child = crate::process::std_command("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        // Until the exec it has this process's name.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while process_name(pid).unwrap().as_deref() != Some("sleep") {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let me = std::process::id();
        for pid in [pid, me] {
            let all = os::list_all().unwrap();
            let listed = all.into_iter().find(|p| p.pid == pid).unwrap();
            assert_eq!(process_name(pid).unwrap(), Some(listed.name));
        }
        assert!(start_id(pid).is_some());
        assert_eq!(start_id(pid), start_id(pid));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(process_name(pid).unwrap(), None);
        assert_eq!(start_id(pid), None);
        assert_eq!(process_name(0).unwrap(), None);

        for source in [
            include_str!("process_tree/linux.rs"),
            include_str!("process_tree/macos.rs"),
        ] {
            let lookup = &source[source.find("fn process_name(").unwrap()..];
            let lookup = &lookup[..lookup.find("\n}\n").unwrap()];
            assert!(!lookup.contains("list_"), "{lookup}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn one_process_is_looked_up_by_itself() {
        let me = std::process::id();
        let all = windows::list_all().unwrap();
        let listed = all.into_iter().find(|p| p.pid == me).unwrap();
        assert_eq!(process_name(me).unwrap(), Some(listed.name));
        assert!(start_id(me).is_some());
        let mut child = crate::process::std_command("cmd")
            .args(["/C", "exit"])
            .spawn()
            .unwrap();
        child.wait().unwrap();
        // The handle in `child` keeps the exited process known to Windows.
        assert_eq!(process_name(child.id()).unwrap(), None);
    }

    #[test]
    fn root_zero_is_empty() {
        assert!(descendants(0).unwrap().is_empty());
    }

    #[test]
    fn classify_agent_uses_argv0_when_name_is_opaque() {
        let info = ProcessInfo {
            pid: 5,
            ppid: 1,
            name: "2.1.3".into(),
            argv: vec!["claude".into(), "-p".into(), "hi".into()],
            started_at_ms: None,
        };
        assert_eq!(classify_agent(&info), Some(AgentCli::Claude));
    }

    #[test]
    fn classify_agent_name_only() {
        let info = ProcessInfo {
            pid: 5,
            ppid: 1,
            name: "codex.exe".into(),
            argv: Vec::new(),
            started_at_ms: None,
        };
        assert_eq!(classify_agent(&info), Some(AgentCli::Codex));
    }

    #[test]
    fn agent_cli_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&AgentCli::CursorAgent).unwrap(),
            "\"cursor_agent\""
        );
    }

    /// Spawns `sh -c` with a nested shell and a background sleep and checks
    /// the chain root -> inner sh -> sleep plus root -> sleep. The trailing
    /// `wait` stops the shell from exec-ing its last command in place.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn descendants_of_live_shell() {
        use std::time::{Duration, Instant};

        let mut child = crate::process::std_command("sh")
            .args(["-c", "sh -c 'sleep 30; :' & sleep 30; wait"])
            .spawn()
            .expect("spawn sh");
        let root = child.id();

        let deadline = Instant::now() + Duration::from_secs(10);
        let found = loop {
            let found = descendants(root).expect("descendants");
            let sleeps = found.iter().filter(|p| p.name == "sleep").count();
            if sleeps == 2 || Instant::now() > deadline {
                break found;
            }
            std::thread::sleep(Duration::from_millis(50));
        };

        // Kill everything we started, by PID, before asserting.
        for p in &found {
            unsafe { libc::kill(p.pid as libc::pid_t, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();

        let sleeps: Vec<_> = found.iter().filter(|p| p.name == "sleep").collect();
        assert_eq!(sleeps.len(), 2, "found: {found:?}");
        let inner: Vec<_> = found.iter().filter(|p| p.name != "sleep").collect();
        assert_eq!(inner.len(), 1, "found: {found:?}");
        let inner = inner[0];
        assert_eq!(inner.ppid, root);
        assert_eq!(inner.argv.first().map(String::as_str), Some("sh"));
        let mut parents: Vec<u32> = sleeps.iter().map(|s| s.ppid).collect();
        parents.sort();
        let mut want = vec![root, inner.pid];
        want.sort();
        assert_eq!(parents, want);
        for s in &sleeps {
            assert_eq!(s.argv, vec!["sleep".to_string(), "30".to_string()]);
            assert!(s.started_at_ms.is_some());
        }
    }

    #[cfg(windows)]
    #[test]
    fn descendants_of_live_cmd() {
        use std::time::{Duration, Instant};

        let mut child = crate::process::std_command("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 > NUL"])
            .spawn()
            .expect("spawn cmd");
        let root = child.id();
        let deadline = Instant::now() + Duration::from_secs(10);
        let found = loop {
            let found = descendants(root).expect("descendants");
            if found
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case("ping.exe"))
                || Instant::now() > deadline
            {
                break found;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        // Kill everything we started, by PID, before asserting.
        for p in &found {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::{
                OpenProcess, PROCESS_TERMINATE, TerminateProcess,
            };
            // SAFETY: plain FFI; the handle is checked and closed.
            unsafe {
                let h = OpenProcess(PROCESS_TERMINATE, 0, p.pid);
                if !h.is_null() {
                    TerminateProcess(h, 1);
                    CloseHandle(h);
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        let ping = found
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case("ping.exe"))
            .unwrap_or_else(|| panic!("no ping in {found:?}"));
        assert_eq!(ping.ppid, root);
    }
}
