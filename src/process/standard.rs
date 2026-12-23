//! Synchronous process builder, shared with the native build script.
//! Keep this module std-only so compiling a small build script does not
//! require a second copy of the whole application as a build dependency.

/// Extension trait for the two `Command` types used in this codebase
/// (`std::process::Command` and `tokio::process::Command`) that hides the
/// platform-specific incantation for suppressing the transient console
/// window Windows creates for GUI-spawned children.
///
/// Call it anywhere in the builder chain before a terminating
/// `.spawn()`/`.output()`/`.status()`:
///
/// ```ignore
/// use claudette::process::command;
///
/// let out = command("git")
///     .args(["status", "--porcelain"])
///     .output()
///     .await?;
/// ```
pub trait CommandWindowExt {
    /// Suppress the cmd.exe console window Windows would otherwise create
    /// for this child. No-op on Unix-likes.
    fn no_console_window(&mut self) -> &mut Self;

    /// Force-allocate a new console window for this child on Windows
    /// (`CREATE_NEW_CONSOLE`, 0x0000_0010). Use this for terminal apps
    /// the user is opening *intentionally* — `cmd.exe`, `powershell.exe`,
    /// `pwsh.exe` — where suppressing the window would leave them
    /// running invisibly, and inheriting the parent's console (the
    /// dev-launcher's PowerShell, the release binary's empty
    /// console) would either nest the child inside our terminal or
    /// fail outright. No-op on Unix-likes. `wt.exe` and other GUI
    /// terminal launchers ignore this flag because they create their
    /// own window via app-activation, so passing it is harmless there.
    fn new_console_window(&mut self) -> &mut Self;
}

/// Construct a std subprocess command with the Windows console-flash guard
/// applied by default. Use this for blocking process work instead of raw
/// `std::process::Command::new`.
#[allow(
    clippy::disallowed_methods,
    reason = "central subprocess constructor applies Windows CREATE_NO_WINDOW guard"
)]
pub fn std_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.no_console_window();
    cmd
}

#[cfg(windows)]
pub(super) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
pub(super) const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

impl CommandWindowExt for std::process::Command {
    fn no_console_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }

    fn new_console_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(CREATE_NEW_CONSOLE);
        }
        self
    }
}
