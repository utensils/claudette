//! Finding the program to run on Windows.
//!
//! `std::process::Command` on Windows looks a bare name up with `.exe`
//! only, so npm shims such as `codex.cmd` and `claude.cmd` would fail with
//! "not found". The launcher resolves the name through `PATH` and
//! `PATHEXT` first, as `cmd.exe` would, and spawns the full path. For a
//! `.cmd`/`.bat` target, std itself runs it through `cmd.exe /c` with the
//! argument escaping it hardened for batch files, so the launcher does not
//! build a `cmd /c` line by hand.
//!
//! The current directory is not searched (std does not either): a bare
//! name in a script must not pick up a file dropped into the working tree.
//!
//! The logic is pure (the file-existence check is injected) so it is
//! tested on every OS.

#[cfg(any(windows, test))]
use std::ffi::OsStr;
#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;

/// `PATHEXT` when the variable is unset.
#[cfg(any(windows, test))]
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// The file `program` names, or `None` to spawn `program` unchanged (std
/// then reports "not found" as usual).
///
/// A name with an extension listed in `PATHEXT` is looked up as is;
/// otherwise each `PATHEXT` extension is tried in order. A name with a
/// directory part (`.\x`, `C:\x`, `dir/x`) is looked up only there; a bare
/// name in each `PATH` directory in order.
#[cfg(any(windows, test))]
pub fn resolve_windows_program(
    program: &str,
    path: Option<&OsStr>,
    pathext: Option<&str>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let exts: Vec<String> = pathext
        .filter(|p| !p.trim().is_empty())
        .unwrap_or(DEFAULT_PATHEXT)
        .split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let candidates = |base: PathBuf| -> Vec<PathBuf> {
        let name = base
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if exts.iter().any(|e| name.ends_with(e.as_str())) {
            vec![base]
        } else {
            exts.iter()
                .map(|e| {
                    let mut s = base.clone().into_os_string();
                    s.push(e);
                    PathBuf::from(s)
                })
                .collect()
        }
    };
    let has_dir = program.contains(['/', '\\']) || program.contains(':');
    if has_dir {
        return candidates(PathBuf::from(program))
            .into_iter()
            .find(|c| is_file(c));
    }
    let path = path?;
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if let Some(found) = candidates(dir.join(program))
            .into_iter()
            .find(|c| is_file(c))
        {
            return Some(found);
        }
    }
    None
}

/// The program to hand to `Command`: on Windows, `argv0` resolved through
/// this process's `PATH`/`PATHEXT`; elsewhere `argv0` unchanged (the OS
/// does the lookup).
pub fn program_for(argv0: &str) -> PathBuf {
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH");
        let pathext = std::env::var("PATHEXT").ok();
        if let Some(found) =
            resolve_windows_program(argv0, path.as_deref(), pathext.as_deref(), Path::is_file)
        {
            return found;
        }
    }
    PathBuf::from(argv0)
}
