//! One shell in a pseudo-terminal, bridged to the UI thread.
//!
//! A background thread blocks on the PTY master's reader and collects its
//! output in a bounded buffer (`output.rs`), waking the UI with
//! `request_repaint`. The
//! UI thread owns the (`!Send`) Ghostty engine and drains at most a byte
//! budget per frame, so a `yes` flood cannot stall a frame; when the
//! buffer fills, the reader blocks, which back-pressures the child
//! instead of buffering without bound.
//!
//! The PTY opens synchronously, but a workspace shell starts on a launcher
//! thread: resolving its environment can run env-provider plugins
//! (`direnv export`, `nix print-dev-env`) for seconds, which must never
//! block a frame. Input typed meanwhile waits in the tty's input queue.
//!
//! Spawning goes through `portable_pty::CommandBuilder` (never a raw
//! `std::process::Command`). On Windows it uses ConPTY, which attaches the
//! child to a pseudo console, so no console window flashes.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, SlavePty, native_pty_system};

use super::launch::{self, EnvOp, LaunchPlan, WorkspaceLaunch};
use super::open_shells::Shell;
use super::output::{self, Output};
use claudette::code_trust::in_use::in_use_blocking;

const READ_BUF: usize = 64 * 1024;
/// How often the foreground-process probe runs.
const FG_POLL: Duration = Duration::from_millis(500);

/// Everything needed to start a shell.
#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    /// The `CLAUDETTE_*` workspace markers, applied last so they win.
    pub env: Vec<(String, String)>,
    /// Run exactly this program with only the PTY markers and `env`
    /// (tests); `None` resolves the shell and env for the workspace.
    pub program: Option<(String, Vec<String>)>,
    /// The workspace whose env providers / devshell the shell gets.
    pub workspace: Option<WorkspaceLaunch>,
}

/// The PTY child plus, on Windows, the Job Object that owns its process tree.
struct ChildBox {
    inner: Box<dyn Child + Send + Sync>,
    // zsh opens the startup file after spawn returns.
    #[cfg(unix)]
    _startup: Option<tempfile::TempDir>,
    /// Closing the job kills every process still in it
    /// (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), so dropping a `ChildBox`
    /// can never leave descendants behind.
    #[cfg(windows)]
    job: Option<claudette::process::JobObject>,
}

impl ChildBox {
    fn new(
        inner: Box<dyn Child + Send + Sync>,
        #[cfg(unix)] _startup: Option<tempfile::TempDir>,
    ) -> Self {
        #[cfg(windows)]
        {
            // Race: the child runs before it joins the job, so a grandchild
            // spawned in that window stays outside it (a suspended start
            // would close it).
            let job = inner
                .process_id()
                .and_then(claudette::process::JobObject::with_process);
            Self { inner, job }
        }
        #[cfg(not(windows))]
        Self {
            inner,
            #[cfg(unix)]
            _startup,
        }
    }

    fn process_id(&self) -> Option<u32> {
        self.inner.process_id()
    }

    fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
        self.inner.try_wait()
    }

    fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
        self.inner.wait()
    }

    fn kill(&mut self) -> std::io::Result<()> {
        self.inner.kill()
    }
}

/// The launcher's answer: the running child and the program it runs.
type Launched = Result<(ChildBox, String), String>;

enum ChildSlot {
    /// The launcher thread is still resolving the environment.
    Pending(Receiver<Launched>),
    Running(ChildBox),
    /// Spawning failed; the error was printed into the pane.
    Failed(String),
}

pub struct PtySession {
    write_tx: SyncSender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    child: ChildSlot,
    output: Output,
    echo: super::echo::Echo,
    pub shell_pid: Option<u32>,
    pub shell: String,
    /// Set for a workspace's shell.
    open: Option<Shell>,
    exited: bool,
    /// True only once `child.try_wait()` confirmed the process actually exited.
    child_reaped: bool,
    fg_checked: Instant,
    fg_pid: Option<i32>,
    fg_name: Option<String>,
    #[cfg(unix)]
    fg_label: Option<Receiver<String>>,
}

impl std::fmt::Debug for PtySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtySession")
            .field("shell", &self.shell)
            .field("shell_pid", &self.shell_pid)
            .field("exited", &self.exited)
            .finish_non_exhaustive()
    }
}

/// Pick the terminal's starting directory: the worktree, else the repo,
/// else `$HOME`.
pub fn resolve_cwd(worktree: Option<&str>, repo: Option<&str>) -> PathBuf {
    for p in [worktree, repo].into_iter().flatten() {
        let p = Path::new(claudette::path::strip_verbatim_prefix(p));
        if p.is_dir() {
            return p.to_path_buf();
        }
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The plan for `spec`, whose directory is `at` (blocking when it resolves a
/// workspace).
fn plan_for(spec: &SpawnSpec, at: Option<&WorkspaceLaunch>) -> Result<LaunchPlan, String> {
    Ok(match (&spec.program, &spec.workspace) {
        (Some((program, args)), _) => launch::exact(program.clone(), args.clone(), &spec.env),
        (None, Some(ws)) => launch::resolve(ws, at.unwrap_or(ws), &spec.env)?,
        (None, None) => launch::exact(super::shell::user_shell(), Vec::new(), &spec.env),
    })
}

/// Spawn `plan` on the PTY's slave side (dropped afterwards: only the
/// master is kept).
fn start_child(slave: Box<dyn SlavePty + Send>, spec: &SpawnSpec, plan: &LaunchPlan) -> Launched {
    let mut cmd = CommandBuilder::new(&plan.program);
    cmd.args(&plan.args);
    cmd.cwd(&spec.cwd);
    for op in &plan.env {
        match op {
            EnvOp::Set(k, v) => cmd.env(k, v),
            EnvOp::Remove(k) => cmd.env_remove(k),
        }
    }
    #[cfg(unix)]
    let startup = if spec.program.is_none() {
        super::zsh::configure(&mut cmd)
    } else {
        None
    };
    let child = slave
        .spawn_command(cmd)
        .map_err(|e| format!("Failed to spawn {}: {e}", plan.program))?;
    drop(slave);
    Ok((
        ChildBox::new(
            child,
            #[cfg(unix)]
            startup,
        ),
        plan.program.clone(),
    ))
}

/// Resolve the environment and start the shell, with the files of the worktree
/// it starts in held as they are from before their trust is read.
fn launch_shell(
    slave: Box<dyn SlavePty + Send>,
    spec: &SpawnSpec,
    shell: Option<&Shell>,
) -> Launched {
    let at = match &spec.workspace {
        Some(ws) => Some(ws.entering(&spec.cwd)?),
        None => None,
    };
    if let (Some(shell), Some(at)) = (shell, &at) {
        shell.enters(&at.workspace_id);
        let worktree = claudette::path::strip_verbatim_prefix(&at.worktree);
        shell.hold(in_use_blocking(&at.db_path, Path::new(worktree))?);
    }
    let plan = plan_for(spec, at.as_ref())?;
    let start = || start_child(slave, spec, &plan);
    match shell {
        Some(shell) => shell.start(start, |(child, _)| child.process_id()),
        None => start(),
    }
}

/// Kill the shell with what it started, and reap it.
fn end(child: &mut ChildBox, shell: Option<&Shell>) {
    kill_tree(child);
    let _ = child.wait();
    if let Some(shell) = shell {
        shell.gone();
    }
}

/// HUP the shell's whole subtree (deepest last-spawned first) so `cargo
/// watch`-style grandchildren and background jobs do not outlive the pane,
/// then kill the shell.
fn kill_tree(child: &mut ChildBox) {
    #[cfg(windows)]
    if let Some(job) = &child.job {
        job.terminate();
    }
    #[cfg(unix)]
    if let Some(pid) = child.process_id() {
        let mut pids: Vec<i32> = claudette::process_tree::descendants(pid)
            .map(|d| {
                d.into_iter()
                    .filter_map(|p| i32::try_from(p.pid).ok().filter(|&n| n > 0))
                    .collect()
            })
            .unwrap_or_default();
        pids.reverse();
        if let Ok(p) = i32::try_from(pid)
            && p > 0
        {
            pids.push(p);
        }
        for p in pids {
            // SAFETY: plain kill(2) on validated positive pids we spawned.
            unsafe {
                libc::kill(p, libc::SIGHUP);
            }
        }
    }
    let _ = child.kill();
}

impl PtySession {
    pub fn spawn(spec: SpawnSpec, ctx: egui::Context) -> Result<Self, String> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: spec.rows.max(1),
                cols: spec.cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed to open PTY: {e}"))?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("Failed to clone PTY reader: {e}"))?;
        let mut writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("Failed to take PTY writer: {e}"))?;

        let (write_tx, write_rx): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) = sync_channel(256);
        std::thread::Builder::new()
            .name("claudette-pty-writer".into())
            .spawn(move || {
                while let Ok(bytes) = write_rx.recv() {
                    if writer
                        .write_all(&bytes)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|e| format!("Failed to start PTY writer: {e}"))?;

        // Without a workspace there is nothing to resolve, so the program
        // starts now; a workspace shell starts once its environment is
        // resolved, off the UI thread.
        let open = spec
            .workspace
            .as_ref()
            .map(|ws| Shell::register(&ws.workspace_id));
        let (mut child, shell_pid, shell) = if open.is_none() {
            let plan = plan_for(&spec, None)?;
            let (child, program) = start_child(pair.slave, &spec, &plan)?;
            let pid = child.process_id();
            (ChildSlot::Running(child), pid, program)
        } else {
            let (tx, rx) = sync_channel::<Launched>(1);
            let wake = ctx.clone();
            let slave = pair.slave;
            let shell = open.clone();
            std::thread::Builder::new()
                .name("claudette-pty-launch".into())
                .spawn(move || {
                    let launched = launch_shell(slave, &spec, shell.as_ref());
                    let failed = launched.is_err();
                    if let Err(Ok((mut child, _))) = tx.send(launched).map_err(|e| e.0) {
                        // The pane closed while the env resolved.
                        end(&mut child, shell.as_ref());
                    } else if failed && let Some(shell) = &shell {
                        shell.gone();
                    }
                    wake.request_repaint();
                })
                .map_err(|e| format!("Failed to start PTY launcher: {e}"))?;
            (ChildSlot::Pending(rx), None, String::new())
        };

        let (feed, output) = output::channel();
        if let Err(e) = std::thread::Builder::new()
            .name("claudette-pty-reader".into())
            .spawn(move || {
                let mut buf = vec![0u8; READ_BUF];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => match feed.push(&buf[..n]) {
                            output::Pushed::First => ctx.request_repaint(),
                            output::Pushed::More => {}
                            // The session was dropped.
                            output::Pushed::Closed => return,
                        },
                    }
                }
                feed.finish();
                ctx.request_repaint();
            })
        {
            if let ChildSlot::Running(mut running) =
                std::mem::replace(&mut child, ChildSlot::Failed(String::new()))
            {
                kill_tree(&mut running);
                let _ = running.wait();
            }
            return Err(format!("Failed to start PTY reader: {e}"));
        }

        Ok(Self {
            write_tx,
            master: pair.master,
            child,
            output,
            echo: Default::default(),
            shell_pid,
            shell,
            open,
            exited: false,
            child_reaped: false,
            fg_checked: Instant::now() - FG_POLL,
            fg_pid: None,
            fg_name: None,
            #[cfg(unix)]
            fg_label: None,
        })
    }

    /// Pick up the launcher's result. A failure is printed into the pane
    /// and keeps the pane open.
    fn poll_launch(&mut self) {
        let ChildSlot::Pending(rx) = &self.child else {
            return;
        };
        let launched = match rx.try_recv() {
            Ok(l) => l,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Failed to spawn shell".to_string()),
        };
        match launched {
            Ok((child, program)) => {
                self.shell_pid = child.process_id();
                self.shell = program;
                self.child = ChildSlot::Running(child);
            }
            Err(e) => {
                tracing::warn!(target: "claudette::terminal", "{e}");
                self.output
                    .note(format!("\x1b[31m{e}\x1b[0m\r\n").as_bytes());
                self.child = ChildSlot::Failed(e);
            }
        }
    }

    /// The shell's pid while it is still running.
    pub fn live_pid(&self) -> Option<u32> {
        self.shell_pid.filter(|_| !self.exited)
    }

    /// Up to `budget` bytes of pending output.
    /// Returns `(bytes, more_pending)`.
    pub fn drain(&mut self, budget: usize) -> (Vec<u8>, bool) {
        self.poll_launch();
        self.echo.answered(&self.output);
        self.output.take(budget)
    }

    /// Keys were just written. True once their echo is ready to drain.
    pub fn await_echo(&mut self, at: Instant) -> bool {
        matches!(self.child, ChildSlot::Running(_)) && self.echo.sent(&self.output, at)
    }

    pub(super) fn spawn_error(&self) -> Option<&str> {
        match &self.child {
            ChildSlot::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// The shell closed its side of the PTY and every byte was drained.
    pub fn has_exited(&mut self) -> bool {
        if self.exited {
            return true;
        }
        self.poll_launch();
        let child = match &mut self.child {
            ChildSlot::Running(child) => child,
            // Still launching, or failed: the pane stays open showing why.
            ChildSlot::Pending(_) | ChildSlot::Failed(_) => return false,
        };
        if self.output.finished() {
            // Reap if already exited; if the process closed its PTY slave fd
            // while remaining alive, leave `child_reaped = false` so `Drop`
            // still terminates it cleanly.
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.child_reaped = true;
                if let Some(open) = &self.open {
                    open.gone();
                }
            }
            self.exited = true;
        }
        self.exited
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || self.exited {
            return;
        }
        if let Err(e) = self.write_tx.try_send(bytes.to_vec()) {
            tracing::debug!(target: "claudette::terminal", "pty write failed: {e}");
        }
    }

    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) {
        let _ = self.master.resize(PtySize {
            rows: rows.max(1),
            cols: cols.max(1),
            pixel_width: px_w,
            pixel_height: px_h,
        });
    }

    /// PTY output can arrive between polls, then go quiet. Arrange a
    /// trailing probe and keep tracking a live command even in a hidden
    /// pane. Idle prompts need no timer.
    pub(super) fn next_probe(&self, received_output: bool) -> Option<Duration> {
        #[cfg(unix)]
        {
            if self.fg_label.is_some() {
                return Some(Duration::from_millis(75));
            }
            (received_output || self.fg_pid.is_some())
                .then(|| FG_POLL.saturating_sub(self.fg_checked.elapsed()))
        }
        #[cfg(not(unix))]
        {
            let _ = received_output;
            None
        }
    }

    /// The name of the foreground command when it is not the shell itself
    /// polled at most every 500 ms.
    #[cfg(unix)]
    pub fn foreground_command(&mut self) -> Option<&str> {
        if self.fg_checked.elapsed() >= FG_POLL {
            self.fg_checked = Instant::now();
            let fg = self
                .master
                .process_group_leader()
                .filter(|pid| *pid > 1 && self.shell_pid.is_some_and(|shell| shell != *pid as u32));
            if fg != self.fg_pid {
                self.fg_pid = fg;
                self.fg_label = fg.and_then(lookup_label);
                self.fg_name = fg.map(|_| "command".to_owned());
            }
        }
        // A new foreground group drops the old receiver, so late process
        // names never get attached to the next command.
        if let Some(rx) = &self.fg_label {
            match rx.try_recv() {
                Ok(label) => {
                    self.fg_name = Some(label);
                    self.fg_label = None;
                }
                Err(TryRecvError::Disconnected) => self.fg_label = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.fg_name.as_deref()
    }

    /// The sidebar Stop button targets the foreground job even in raw
    /// mode. A stale row must not interrupt the next job or the shell.
    #[cfg(unix)]
    pub fn interrupt_foreground(&mut self) -> std::io::Result<()> {
        let group = self.master.process_group_leader();
        let Some(pid) = interrupt_target(self.fg_pid, group, self.shell_pid) else {
            // Shell builtins can announce OSC 133 activity without ever
            // entering a different process group. Use normal tty input.
            if self.fg_pid.is_none()
                && group.is_some_and(|p| p > 1 && self.shell_pid == Some(p as u32))
            {
                self.write(&[3]);
            }
            return Ok(());
        };
        // SAFETY: this is the live foreground group reported by our own
        // master PTY. Exclude 0 and 1 (special kill targets) and the shell.
        if unsafe { libc::kill(-pid, libc::SIGINT) } == 0 {
            self.fg_checked = Instant::now() - FG_POLL;
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(err)
        }
    }

    #[cfg(not(unix))]
    pub fn interrupt_foreground(&mut self) -> std::io::Result<()> {
        self.write(&[3]);
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn foreground_command(&mut self) -> Option<&str> {
        let _ = (&self.fg_checked, &self.fg_pid);
        self.fg_name.as_deref()
    }
}

#[cfg(unix)]
fn interrupt_target(last: Option<i32>, current: Option<i32>, shell: Option<u32>) -> Option<i32> {
    current.filter(|p| *p > 1 && Some(*p) == last && shell.is_some_and(|sh| sh != *p as u32))
}

/// A single off-thread lookup per observed job, scoped to its group leader.
/// Never enumerate the system process tree or wait for ps on the UI thread.
#[cfg(unix)]
fn lookup_label(pid: i32) -> Option<Receiver<String>> {
    let (tx, rx) = sync_channel(1);
    std::thread::Builder::new()
        .name("pty-command".into())
        .spawn(move || {
            let mut cmd = claudette::process::std_command("ps");
            claudette::env::enriched_env().apply_std(&mut cmd);
            let Ok(output) = cmd.args(["-o", "args=", "-p", &pid.to_string()]).output() else {
                return;
            };
            if output.status.success() {
                let label = String::from_utf8_lossy(&output.stdout);
                let label = label.trim();
                if !label.is_empty() {
                    let _ = tx.send(label.chars().take(1024).collect());
                }
            }
        })
        .ok()?;
    Some(rx)
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let slot = std::mem::replace(&mut self.child, ChildSlot::Failed(String::new()));
        let mut child = match slot {
            ChildSlot::Running(child) => child,
            // A child already handed over but not yet picked up is ours to
            // kill; otherwise dropping the receiver makes the launcher kill
            // whatever it spawns once the env resolves.
            ChildSlot::Pending(rx) => match rx.try_recv() {
                Ok(Ok((child, _))) => child,
                _ => return,
            },
            ChildSlot::Failed(_) => return,
        };
        let child_reaped = self.child_reaped;
        let open = self.open.take();
        // Terminate and reap off-thread so `Drop` never blocks the UI thread
        // for the 200 ms HUP grace period.
        std::thread::spawn(move || {
            if child_reaped {
                let _ = child.wait();
            } else {
                end(&mut child, open.as_ref());
            }
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn wait_for(s: &mut PtySession, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut all = Vec::new();
        while Instant::now() < deadline {
            let (b, _) = s.drain(1 << 20);
            all.extend_from_slice(&b);
            if String::from_utf8_lossy(&all).contains(needle) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        String::from_utf8_lossy(&all).into_owned()
    }

    #[test]
    fn spawns_with_terminal_env_and_detects_exit() {
        let spec = SpawnSpec {
            cwd: std::env::temp_dir(),
            cols: 80,
            rows: 24,
            env: vec![("CLAUDETTE_WORKSPACE_ID".into(), "ws-1".into())],
            program: Some((
                "/bin/sh".into(),
                vec![
                    "-c".into(),
                    "printf 'T=%s P=%s W=%s\\n' \"$TERM\" \"$CLAUDETTE_PTY\" \"$CLAUDETTE_WORKSPACE_ID\"".into(),
                ],
            )),
            workspace: None,
        };
        let mut s = PtySession::spawn(spec, egui::Context::default()).expect("spawn");
        let out = wait_for(&mut s, "W=ws-1");
        assert!(out.contains("T=xterm-256color P=1 W=ws-1"), "{out:?}");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !s.has_exited() && Instant::now() < deadline {
            let _ = s.drain(1 << 20);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.has_exited(), "EOF after the shell exits");
    }

    #[test]
    fn interrupt_foreground_when_tty_signals_are_disabled_keeps_the_shell() {
        let root = tempfile::tempdir().unwrap();
        let spec = SpawnSpec {
            cwd: root.path().to_owned(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
            program: Some(("/bin/sh".into(), vec!["-im".into()])),
            workspace: None,
        };
        let mut pty = PtySession::spawn(spec, egui::Context::default()).unwrap();
        let shell = pty.shell_pid.unwrap();
        pty.write(b"stty -echo -isig; sleep 45\r");
        let deadline = Instant::now() + Duration::from_secs(6);
        while !pty
            .foreground_command()
            .is_some_and(|s| s.contains("sleep 45"))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            pty.foreground_command()
                .is_some_and(|s| s.contains("sleep 45"))
        );
        // Read after `stty`, which had a group of its own.
        let group = pty.fg_pid.expect("foreground process");
        assert_ne!(group as u32, shell);
        assert!(pty.next_probe(false).is_some());
        pty.interrupt_foreground().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while pty.master.process_group_leader() == Some(group) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pty.master.process_group_leader(), Some(shell as i32));
        pty.write(b"stty sane; echo ALIVE_$$\r");
        let marker = format!("ALIVE_{shell}");
        assert!(wait_for(&mut pty, &marker).contains(&marker));
        assert!(!pty.has_exited());
        pty.fg_checked = Instant::now() - FG_POLL;
        assert!(pty.foreground_command().is_none());
        assert!(pty.next_probe(false).is_none());
        assert!(pty.next_probe(true).is_some_and(|next| next <= FG_POLL));
    }

    #[test]
    fn stop_never_signals_the_shell_a_replacement_job_or_special_targets() {
        assert_eq!(interrupt_target(Some(55), Some(55), Some(22)), Some(55));
        for pid in [-2, -1, 0, 1, 22] {
            assert_eq!(interrupt_target(Some(pid), Some(pid), Some(22)), None);
        }
        assert_eq!(interrupt_target(Some(55), Some(56), Some(22)), None);
        assert_eq!(interrupt_target(Some(55), None, Some(22)), None);
        assert_eq!(interrupt_target(Some(55), Some(55), None), None);
    }

    #[test]
    fn drain_respects_the_budget() {
        let spec = SpawnSpec {
            cwd: std::env::temp_dir(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
            program: Some(("/bin/sh".into(), vec!["-c".into(), "seq 1 20000".into()])),
            workspace: None,
        };
        let mut s = PtySession::spawn(spec, egui::Context::default()).expect("spawn");
        let out = wait_for(&mut s, "20000");
        assert!(out.contains("19999"));
        std::thread::sleep(Duration::from_millis(50));
        let (b, _) = s.drain(16);
        assert!(b.len() <= 16);
    }

    fn workspace(dir: &Path) -> WorkspaceLaunch {
        WorkspaceLaunch {
            db_path: dir.join("missing.db"),
            workspace_id: "ws-1".into(),
            repo_id: None,
            workspace_name: "w".into(),
            branch_name: "main".into(),
            worktree: dir.to_string_lossy().into_owned(),
            repo_path: dir.to_string_lossy().into_owned(),
            no_base_branch: false,
        }
    }

    #[test]
    fn workspace_shells_launch_off_thread() {
        let tmp = tempfile::tempdir().unwrap();
        let spec = SpawnSpec {
            cwd: tmp.path().to_path_buf(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
            program: Some((
                "/bin/sh".into(),
                vec!["-c".into(), "printf launched".into()],
            )),
            workspace: Some(workspace(tmp.path())),
        };
        let mut s = PtySession::spawn(spec, egui::Context::default()).expect("spawn");
        assert!(wait_for(&mut s, "launched").contains("launched"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !s.has_exited() && Instant::now() < deadline {
            let _ = s.drain(1 << 20);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.has_exited());
        assert_eq!(s.shell, "/bin/sh");
    }

    /// The shell holds the files from before it reads their trust until it has
    /// ended, and waits while they are replaced.
    #[test]
    fn a_workspace_shell_and_a_checkout_exclude_each_other() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = workspace(tmp.path());
        drop(in_use_blocking(&ws.db_path, tmp.path()).unwrap());
        let dir = std::fs::read_dir(tmp.path().join("worktree-locks")).unwrap();
        let [lock] = &dir.map(|e| e.unwrap().path()).collect::<Vec<_>>()[..] else {
            panic!("one lock file")
        };
        let checkout = std::fs::File::open(lock).unwrap();
        checkout.lock().unwrap();
        let spec = SpawnSpec {
            cwd: tmp.path().to_path_buf(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
            program: Some((
                "/bin/sh".into(),
                vec!["-c".into(), "echo started; sleep 60".into()],
            )),
            workspace: Some(ws),
        };
        let mut s = PtySession::spawn(spec, egui::Context::default()).expect("spawn");
        std::thread::sleep(Duration::from_millis(300));
        s.poll_launch();
        assert!(s.live_pid().is_none(), "started during a checkout");
        checkout.unlock().unwrap();
        assert!(wait_for(&mut s, "started").contains("started"));
        assert!(checkout.try_lock().is_err(), "a checkout under a shell");
        drop(s);
        let deadline = Instant::now() + Duration::from_secs(10);
        while checkout.try_lock().is_err() {
            assert!(Instant::now() < deadline, "the shell never let go");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn launch_failures_stay_visible() {
        let tmp = tempfile::tempdir().unwrap();
        let spec = SpawnSpec {
            cwd: tmp.path().to_path_buf(),
            cols: 80,
            rows: 24,
            env: Vec::new(),
            program: Some(("/definitely/missing/shell".into(), Vec::new())),
            workspace: Some(workspace(tmp.path())),
        };
        let mut s = PtySession::spawn(spec, egui::Context::default()).expect("pty opens");
        let out = wait_for(&mut s, "Failed to spawn");
        assert!(out.contains("/definitely/missing/shell"), "{out:?}");
        std::thread::sleep(Duration::from_millis(50));
        let _ = s.drain(1 << 20);
        assert!(!s.has_exited(), "the pane stays open with the error");
    }

    #[test]
    fn cwd_falls_back_to_repo_then_home() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().to_string_lossy().into_owned();
        assert_eq!(
            resolve_cwd(Some("/definitely/missing"), Some(&repo)),
            tmp.path()
        );
        assert!(resolve_cwd(None, None).is_dir());
    }
}
