//! OS-specific parts of the launcher: how the child is placed (console),
//! how a signal reaches it, how its tree is stopped, and how an exit
//! status maps to the code a shell would report.
//!
//! The child stays in the launcher's process group (and session), so a
//! supervisor that signals or kills the launcher's group reaches the child
//! too. Stopping walks the child's process tree instead of using a group.

use std::process::{Command, ExitStatus};

/// Exit code a POSIX shell reports for `status`: the code, or 128 + n when
/// a signal killed it.
pub fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

/// Exit code for a command that could not be started, as a shell would
/// report it: 127 when not found, 126 otherwise.
pub fn spawn_failure_code(err: &std::io::Error) -> i32 {
    if err.kind() == std::io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}

/// Whether a signal the launcher caught should be passed on to the child.
/// The child shares the launcher's process group, so when the launcher is
/// in its terminal's foreground group a Ctrl+C typed there has already
/// reached the child: forwarding SIGINT too would interrupt it twice (many
/// CLIs treat a second Ctrl+C as "abort now, skip cleanup"). Every other
/// signal, and SIGINT sent some other way (`kill -INT`, a supervisor, a
/// background job), is forwarded.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn should_forward(sig: i32, terminal_foreground: bool) -> bool {
    !(terminal_foreground && sig == SIGINT)
}

#[cfg(unix)]
const SIGINT: i32 = libc::SIGINT;
#[cfg(not(unix))]
const SIGINT: i32 = 2;

/// Whether a pid whose start time was `snapshot` when the stop began is
/// still that process, given its start time `now`. A different start time
/// means the pid was reused; no start time now means it is gone (or can no
/// longer be inspected). When the snapshot had none there is nothing to
/// compare, so it is treated as the same process, as before start times
/// were checked.
pub fn same_process(snapshot: Option<u64>, now: Option<u64>) -> bool {
    match (snapshot, now) {
        (Some(then), Some(now)) => then == now,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

/// The snapshotted pids still alive and still the processes snapshotted.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn survivors(
    tree: &[(u32, Option<u64>)],
    alive: impl Fn(u32) -> bool,
    start_of: impl Fn(u32) -> Option<u64>,
) -> Vec<u32> {
    tree.iter()
        .filter(|&&(pid, then)| alive(pid) && same_process(then, start_of(pid)))
        .map(|&(pid, _)| pid)
        .collect()
}

// ---------------------------------------------------------------- Unix

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use super::*;

    /// Nothing to adjust on Unix: the child inherits the launcher's process
    /// group and session.
    pub fn place_child(_cmd: &mut Command) {}

    /// Unix needs no container: the child shares the launcher's process
    /// group, so whoever kills that group kills both.
    #[derive(Clone, Default)]
    pub struct Containment;

    impl Containment {
        pub fn contain(_child: &std::process::Child) -> Self {
            Self
        }

        pub fn release(&self) {}
    }

    /// Whether `pid` names a process the launcher may signal: never 0 or 1
    /// (or values that turn negative, which address groups), never itself.
    fn signallable(pid: u32) -> Option<i32> {
        let pid = i32::try_from(pid).ok()?;
        (pid > 1 && pid as u32 != std::process::id()).then_some(pid)
    }

    pub fn send(pid: u32, sig: libc::c_int) {
        if let Some(pid) = signallable(pid) {
            // SAFETY: plain syscall; a stale pid yields ESRCH, which is fine.
            unsafe {
                libc::kill(pid, sig);
            }
        }
    }

    pub fn pid_alive(pid: u32) -> bool {
        let Some(pid) = signallable(pid) else {
            return false;
        };
        // SAFETY: existence probe only (signal 0).
        if unsafe { libc::kill(pid, 0) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    /// SIGINT, SIGTERM and SIGHUP, as one stream. Installing them keeps the
    /// launcher alive (it must outlive its child to report it); a signal
    /// that fails to register is simply never received.
    pub struct Signals {
        int: Option<tokio::signal::unix::Signal>,
        term: Option<tokio::signal::unix::Signal>,
        hup: Option<tokio::signal::unix::Signal>,
    }

    impl Signals {
        pub fn install() -> Self {
            use tokio::signal::unix::{SignalKind, signal};
            Self {
                int: signal(SignalKind::interrupt()).ok(),
                term: signal(SignalKind::terminate()).ok(),
                hup: signal(SignalKind::hangup()).ok(),
            }
        }

        /// The next caught signal's number.
        pub async fn recv(&mut self) -> libc::c_int {
            async fn next(s: &mut Option<tokio::signal::unix::Signal>) {
                let received = match s {
                    Some(s) => s.recv().await.is_some(),
                    None => false,
                };
                if !received {
                    std::future::pending::<()>().await;
                }
            }
            tokio::select! {
                () = next(&mut self.int) => libc::SIGINT,
                () = next(&mut self.term) => libc::SIGTERM,
                () = next(&mut self.hup) => libc::SIGHUP,
            }
        }
    }

    /// Pass a signal the launcher received on to the child, unless the
    /// terminal already delivered it there (see [`should_forward`]).
    pub fn forward(child_pid: u32, sig: libc::c_int) {
        if should_forward(sig, terminal_foreground()) {
            send(child_pid, sig);
        }
    }

    /// Whether the launcher runs in its terminal's foreground process group,
    /// where a Ctrl+C typed at the terminal reaches every member (the child
    /// included, since it shares the launcher's group).
    pub fn terminal_foreground() -> bool {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return false;
        }
        // SAFETY: plain syscalls on fd 0 and this process.
        let (fg, own) = unsafe { (libc::tcgetpgrp(libc::STDIN_FILENO), libc::getpgrp()) };
        fg > 0 && fg == own
    }

    /// A stop in progress: the child and the descendants seen when it began,
    /// each with its start time so a pid reused during the grace is left
    /// alone.
    pub struct Stop {
        child: u32,
        tree: Vec<(u32, Option<u64>)>,
    }

    impl Stop {
        /// Snapshot the child's descendants, then SIGTERM the child and each
        /// of them. The snapshot comes first so processes that the child's
        /// exit would orphan (and re-parent away from it) are still known.
        pub fn begin(child: u32, _contain: &Containment) -> Self {
            let tree: Vec<(u32, Option<u64>)> = claudette::process_tree::descendants(child)
                .map(|ps| ps.into_iter().map(|p| (p.pid, p.started_at_ms)).collect())
                .unwrap_or_default();
            send(child, libc::SIGTERM);
            for &(pid, _) in &tree {
                send(pid, libc::SIGTERM);
            }
            Self { child, tree }
        }

        /// Whether any snapshotted descendant is still running (and is still
        /// the same process).
        pub fn tree_alive(&self) -> bool {
            !survivors(
                &self.tree,
                pid_alive,
                claudette::process_tree::start_time_ms,
            )
            .is_empty()
        }

        /// SIGKILL whatever survived the grace. `child_running` is false once
        /// the child was reaped: its pid may then belong to someone else.
        /// While it runs, its current descendants are added, catching any it
        /// started after the snapshot.
        pub fn kill_survivors(&mut self, child_running: bool) {
            if child_running {
                if let Ok(ps) = claudette::process_tree::descendants(self.child) {
                    for p in ps {
                        if !self.tree.iter().any(|&(pid, _)| pid == p.pid) {
                            self.tree.push((p.pid, p.started_at_ms));
                        }
                    }
                }
                send(self.child, libc::SIGKILL);
            }
            for pid in survivors(
                &self.tree,
                pid_alive,
                claudette::process_tree::start_time_ms,
            ) {
                send(pid, libc::SIGKILL);
            }
        }
    }

    /// Run `cmd` in place of this process. Returns only on failure.
    pub fn exec(cmd: &mut Command) -> std::io::Error {
        use std::os::unix::process::CommandExt;
        cmd.exec()
    }
}

// ------------------------------------------------------------- Windows

#[cfg(not(unix))]
pub use windows::*;

#[cfg(not(unix))]
mod windows {
    use super::*;

    /// Let the child share the launcher's console when there is a visible
    /// one, so it reads the console and sees Ctrl+C like a directly run
    /// command. `claudette::process::std_command` sets `CREATE_NO_WINDOW`,
    /// which would give it a separate hidden console instead; that default
    /// stays when the launcher has no console window (no window to flash
    /// either way).
    pub fn place_child(cmd: &mut Command) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // SAFETY: no arguments; returns NULL when there is no console.
            let hwnd = unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() };
            if !hwnd.is_null() {
                cmd.creation_flags(0);
            }
        }
        #[cfg(not(windows))]
        let _ = cmd;
    }

    /// Ctrl+C, caught so the launcher outlives its child. A child sharing
    /// the console receives Ctrl+C itself, so nothing is forwarded.
    pub struct Signals {
        ctrl_c: Option<tokio::signal::windows::CtrlC>,
    }

    impl Signals {
        pub fn install() -> Self {
            Self {
                ctrl_c: tokio::signal::windows::ctrl_c().ok(),
            }
        }

        pub async fn recv(&mut self) -> i32 {
            let received = match &mut self.ctrl_c {
                Some(s) => s.recv().await.is_some(),
                None => false,
            };
            if !received {
                std::future::pending::<()>().await;
            }
            0
        }
    }

    pub fn forward(_child_pid: u32, _sig: i32) {}

    /// The child's process tree, held in a Windows Job object.
    ///
    /// The job has `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: the launcher holds
    /// its only handle, so if the launcher is killed (Task Manager, a
    /// supervisor's `TerminateProcess`) the kernel closes the handle and
    /// ends every process in the job. Processes the child starts join the
    /// job automatically. `JOB_OBJECT_LIMIT_BREAKAWAY_OK` lets a program
    /// that asks for `CREATE_BREAKAWAY_FROM_JOB` still get it, as it would
    /// outside the launcher.
    ///
    /// Best effort: when the job cannot be created or the child cannot be
    /// assigned (a parent job that forbids nesting), stop falls back to
    /// `taskkill /T /F` and nothing else changes.
    #[derive(Clone, Default)]
    pub struct Containment {
        #[cfg(windows)]
        job: Option<std::sync::Arc<job::Job>>,
    }

    impl Containment {
        /// Put `child` in a new kill-on-close job. Call right after spawn,
        /// before the child has had time to start processes of its own.
        pub fn contain(child: &std::process::Child) -> Self {
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawHandle;
                let job = job::Job::create()
                    .filter(|job| job.assign(child.as_raw_handle()))
                    .map(std::sync::Arc::new);
                Self { job }
            }
            #[cfg(not(windows))]
            {
                let _ = child;
                Self::default()
            }
        }

        /// End every process in the job. False when there is no job.
        fn terminate(&self) -> bool {
            #[cfg(windows)]
            {
                self.job.as_ref().is_some_and(|job| job.terminate())
            }
            #[cfg(not(windows))]
            {
                false
            }
        }

        /// The run ended without a stop: drop kill-on-close so processes
        /// the command deliberately left running outlive the launcher, as
        /// they would outside it (and as they do on Unix).
        pub fn release(&self) {
            #[cfg(windows)]
            if let Some(job) = &self.job {
                job.release();
            }
        }
    }

    /// Ends the child's tree: the whole job when there is one, otherwise
    /// `taskkill /T /F`. Windows has no graceful tree signal for console
    /// processes, so there is no grace phase.
    pub struct Stop;

    impl Stop {
        pub fn begin(child: u32, contain: &Containment) -> Self {
            if !contain.terminate() && child != 0 {
                let _ = claudette::process::std_command("taskkill")
                    .args(["/T", "/F", "/PID", &child.to_string()])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
            Self
        }

        pub fn tree_alive(&self) -> bool {
            false
        }

        pub fn kill_survivors(&mut self, _child_running: bool) {}
    }

    #[cfg(windows)]
    mod job {
        use std::ffi::c_void;
        use std::mem;

        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        };

        /// An owned job handle. Kernel handles may be used from any thread.
        pub struct Job(HANDLE);

        // SAFETY: a job HANDLE is a process-wide kernel handle; the Win32
        // job functions used here are thread-safe.
        unsafe impl Send for Job {}
        // SAFETY: as above; no interior state besides the handle.
        unsafe impl Sync for Job {}

        impl Job {
            pub fn create() -> Option<Self> {
                // SAFETY: null attributes and name create an unnamed job.
                let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
                if handle.is_null() {
                    return None;
                }
                let job = Self(handle);
                job.set_limits(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK)
                    .then_some(job)
            }

            fn set_limits(&self, flags: u32) -> bool {
                // SAFETY: plain old data; all-zero is valid.
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { mem::zeroed() };
                info.BasicLimitInformation.LimitFlags = flags;
                // SAFETY: `info` is a valid struct of the size passed, for
                // the class named.
                unsafe {
                    SetInformationJobObject(
                        self.0,
                        JobObjectExtendedLimitInformation,
                        (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                        mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    ) != 0
                }
            }

            pub fn assign(&self, process: std::os::windows::io::RawHandle) -> bool {
                // SAFETY: both handles are valid for the duration of the call.
                unsafe { AssignProcessToJobObject(self.0, process as HANDLE) != 0 }
            }

            pub fn terminate(&self) -> bool {
                // SAFETY: valid job handle. Exit code 1, as `taskkill /F`
                // leaves.
                unsafe { TerminateJobObject(self.0, 1) != 0 }
            }

            pub fn release(&self) {
                let _ = self.set_limits(JOB_OBJECT_LIMIT_BREAKAWAY_OK);
            }
        }

        impl Drop for Job {
            fn drop(&mut self) {
                // SAFETY: the handle came from CreateJobObjectW and is
                // closed once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }
}
