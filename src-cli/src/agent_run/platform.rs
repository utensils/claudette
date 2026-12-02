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

// ---------------------------------------------------------------- Unix

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use super::*;

    /// Nothing to adjust on Unix: the child inherits the launcher's process
    /// group and session.
    pub fn place_child(_cmd: &mut Command) {}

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

    /// Pass a signal the launcher received on to the child.
    pub fn forward(child_pid: u32, sig: libc::c_int) {
        send(child_pid, sig);
    }

    /// A stop in progress: the child and the descendants seen when it began.
    pub struct Stop {
        child: u32,
        tree: Vec<u32>,
    }

    impl Stop {
        /// Snapshot the child's descendants, then SIGTERM the child and each
        /// of them. The snapshot comes first so processes that the child's
        /// exit would orphan (and re-parent away from it) are still known.
        pub fn begin(child: u32) -> Self {
            let tree: Vec<u32> = claudette::process_tree::descendants(child)
                .map(|ps| ps.into_iter().map(|p| p.pid).collect())
                .unwrap_or_default();
            send(child, libc::SIGTERM);
            for &pid in &tree {
                send(pid, libc::SIGTERM);
            }
            Self { child, tree }
        }

        /// Whether any snapshotted descendant is still running.
        pub fn tree_alive(&self) -> bool {
            self.tree.iter().any(|&pid| pid_alive(pid))
        }

        /// SIGKILL whatever survived the grace. `child_running` is false once
        /// the child was reaped: its pid may then belong to someone else.
        /// While it runs, its current descendants are added, catching any it
        /// started after the snapshot.
        pub fn kill_survivors(&mut self, child_running: bool) {
            if child_running {
                if let Ok(ps) = claudette::process_tree::descendants(self.child) {
                    for p in ps {
                        if !self.tree.contains(&p.pid) {
                            self.tree.push(p.pid);
                        }
                    }
                }
                send(self.child, libc::SIGKILL);
            }
            for &pid in &self.tree {
                if pid_alive(pid) {
                    send(pid, libc::SIGKILL);
                }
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

    /// `taskkill /T /F` on the child's tree. Windows has no graceful tree
    /// signal for console processes, so there is no grace phase.
    pub struct Stop;

    impl Stop {
        pub fn begin(child: u32) -> Self {
            if child != 0 {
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
}
