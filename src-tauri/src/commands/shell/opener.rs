//! Hand a URL or file path to the operating system's default handler.
//!
//! No shell sits between us and the handler on any platform:
//! - macOS spawns `open <target>` and Linux `xdg-open <target>`, each with
//!   the target as one argv entry.
//! - Windows calls `ShellExecuteExW` with the target as the file to open,
//!   so no command line is built or parsed at all.
//!
//! [`launch_plan`] decides what to do for a given platform and is pure, so
//! every platform's plan is unit-tested on any host.

use std::io;

/// Platforms the opener supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostOs {
    MacOs,
    Linux,
    Windows,
}

impl HostOs {
    pub(crate) fn current() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self::MacOs)
        } else if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else if cfg!(target_os = "windows") {
            Some(Self::Windows)
        } else {
            None
        }
    }
}

/// How the target is handed to the OS.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    /// Spawn `program` directly with `args` as separate argv entries.
    Spawn {
        program: &'static str,
        args: Vec<String>,
    },
    /// `ShellExecuteExW` with `lpFile = file`, the default verb and no
    /// parameters. `file` is the target as NUL-terminated UTF-16.
    ShellExecute { file: Vec<u16> },
}

/// Decide how to open `target` on `os`. Refuses an interior NUL, which no
/// path or normalised URL contains and which would truncate the target.
pub(crate) fn launch_plan(target: &str, os: HostOs) -> io::Result<Launch> {
    if target.is_empty() || target.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "open target is empty or contains a NUL character",
        ));
    }
    Ok(match os {
        HostOs::MacOs => Launch::Spawn {
            program: "open",
            args: vec![target.to_string()],
        },
        HostOs::Linux => Launch::Spawn {
            program: "xdg-open",
            args: vec![target.to_string()],
        },
        HostOs::Windows => Launch::ShellExecute {
            file: target.encode_utf16().chain(std::iter::once(0)).collect(),
        },
    })
}

pub fn open(target: &str) -> io::Result<()> {
    let Some(os) = HostOs::current() else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unsupported platform",
        ));
    };
    match launch_plan(target, os)? {
        Launch::Spawn { program, args } => claudette::process::std_command(program)
            .args(&args)
            .spawn()
            .map(crate::commands::settings::spawn_and_reap),
        Launch::ShellExecute { file } => shell_execute_open(file),
    }
}

/// Run `ShellExecuteExW` on a short-lived thread of its own, so the COM
/// apartment it initialises (the `ShellExecute` documentation asks for an
/// STA, since handlers may be COM shell extensions) never collides with
/// whatever the calling thread has set up.
#[cfg(windows)]
fn shell_execute_open(file: Vec<u16>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("claudette-shell-open".into())
        .spawn(move || shell_execute_on_current_thread(&file))?
        .join()
        .map_err(|_| io::Error::other("ShellExecuteExW thread panicked"))?
}

#[cfg(windows)]
fn shell_execute_on_current_thread(file: &[u16]) -> io::Result<()> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    debug_assert_eq!(file.last(), Some(&0), "file must be NUL-terminated");

    // `lpVerb` stays NULL: the default verb, falling back to "open", which
    // is what `start` used. `SEE_MASK_NOASYNC` because this thread has no
    // message loop and exits right after the call; the documentation
    // requires the flag in that case.
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpFile: file.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };

    // SAFETY: called on a fresh thread with no COM state; balanced below.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    // SAFETY: `info` is fully initialised, `cbSize` matches, and `file` is a
    // NUL-terminated UTF-16 buffer that outlives the call.
    let ok = unsafe { ShellExecuteExW(&mut info) } != 0;
    let result = if ok {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    };
    if com.is_ok() {
        // SAFETY: pairs with the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    result
}

#[cfg(not(windows))]
fn shell_execute_open(_file: Vec<u16>) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "ShellExecuteExW is only available on Windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [HostOs; 3] = [HostOs::MacOs, HostOs::Linux, HostOs::Windows];

    /// Targets whose characters some shells treat specially. Each must reach
    /// the OS unchanged as one value.
    const PUNCTUATED: [&str; 9] = [
        "https://example.com/?a=1&b=2",
        "https://example.com/a|b",
        "https://example.com/a^b",
        "https://example.com/?a=%HOME%",
        "https://example.com/a%22b",
        "https://example.com/a'b",
        "C:\\Users\\me\\a&b (1).txt",
        "/tmp/notes (draft) #2.txt",
        "\\\\server\\share\\x^y%z%.txt",
    ];

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[test]
    fn windows_plan_calls_shell_execute_and_spawns_nothing() {
        for target in PUNCTUATED {
            assert_eq!(
                launch_plan(target, HostOs::Windows).unwrap(),
                Launch::ShellExecute { file: wide(target) },
                "{target:?}"
            );
        }
    }

    #[test]
    fn posix_plans_pass_the_target_as_one_argument_to_the_opener() {
        for target in PUNCTUATED {
            assert_eq!(
                launch_plan(target, HostOs::MacOs).unwrap(),
                Launch::Spawn {
                    program: "open",
                    args: vec![target.to_string()],
                },
            );
            assert_eq!(
                launch_plan(target, HostOs::Linux).unwrap(),
                Launch::Spawn {
                    program: "xdg-open",
                    args: vec![target.to_string()],
                },
            );
        }
    }

    #[test]
    fn no_plan_runs_a_command_interpreter() {
        const INTERPRETERS: [&str; 7] =
            ["cmd", "cmd.exe", "sh", "bash", "zsh", "pwsh", "powershell"];
        for os in ALL {
            if let Launch::Spawn { program, .. } = launch_plan("https://example.com/", os).unwrap()
            {
                assert!(!INTERPRETERS.contains(&program), "{os:?} spawns {program}");
            }
        }
    }

    #[test]
    fn refuses_empty_and_nul_targets_on_every_platform() {
        for os in ALL {
            for target in ["", "https://example.com/\0", "C:\\a\0.txt"] {
                let err = launch_plan(target, os).unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{os:?} {target:?}");
            }
        }
    }

    #[test]
    fn current_host_matches_the_build_target() {
        let expected = if cfg!(target_os = "macos") {
            Some(HostOs::MacOs)
        } else if cfg!(target_os = "linux") {
            Some(HostOs::Linux)
        } else if cfg!(target_os = "windows") {
            Some(HostOs::Windows)
        } else {
            None
        };
        assert_eq!(HostOs::current(), expected);
    }

    #[cfg(windows)]
    #[test]
    fn windows_build_opens_through_shell_execute() {
        assert_eq!(HostOs::current(), Some(HostOs::Windows));
        assert!(matches!(
            launch_plan("https://example.com/?a=1&b=2", HostOs::current().unwrap()).unwrap(),
            Launch::ShellExecute { .. }
        ));
    }
}
