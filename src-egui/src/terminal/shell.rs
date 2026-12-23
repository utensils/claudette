//! Which shell a terminal pane runs, the same
//! program earlier releases opened for the same user.
//!
//! - POSIX: `$SHELL`, else `/bin/zsh` (macOS), `/bin/bash` (Linux),
//!   `/bin/sh` (anything else).
//! - Windows: the PowerShell flavour the user has written a profile for,
//!   then `pwsh.exe`, `powershell.exe`, `%ComSpec%`, and
//!   `%WINDIR%\System32\cmd.exe`.
//!
//! The resolvers are pure functions of the environment values they read so
//! the tests never touch the process environment.

use std::ffi::OsStr;
use std::path::Path;

/// The user's interactive shell.
pub fn user_shell() -> String {
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH");
        let comspec = std::env::var_os("ComSpec");
        let windir = std::env::var_os("WINDIR");
        let userprofile = std::env::var_os("USERPROFILE");
        windows_shell(
            path.as_deref(),
            comspec.as_deref(),
            windir.as_deref(),
            userprofile.as_deref().map(Path::new),
        )
    }
    #[cfg(not(windows))]
    {
        posix_shell(std::env::var("SHELL").ok().as_deref())
    }
}

/// `$SHELL` when set, else the platform default. An empty `$SHELL` is
/// treated as unset (exec of `""` would fail).
#[cfg_attr(windows, allow(dead_code))]
pub fn posix_shell(shell_var: Option<&str>) -> String {
    if let Some(shell) = shell_var.filter(|s| !s.is_empty()) {
        return shell.to_string();
    }
    if cfg!(target_os = "macos") {
        "/bin/zsh".to_string()
    } else if cfg!(target_os = "linux") {
        "/bin/bash".to_string()
    } else {
        "/bin/sh".to_string()
    }
}

/// Windows resolution order:
/// 1. `pwsh.exe` on PATH and a PowerShell 7 profile exists
/// 2. `powershell.exe` on PATH, a 5.1 profile exists and no 7 profile
/// 3. `pwsh.exe` on PATH
/// 4. `powershell.exe` on PATH
/// 5. `%ComSpec%`
/// 6. `%WINDIR%\System32\cmd.exe`
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_shell(
    path_env: Option<&OsStr>,
    comspec: Option<&OsStr>,
    windir: Option<&OsStr>,
    userprofile: Option<&Path>,
) -> String {
    let pwsh = find_in_path("pwsh.exe", path_env);
    let powershell = find_in_path("powershell.exe", path_env);
    let has_pwsh_profile = has_powershell_profile("PowerShell", userprofile);
    let has_ps51_profile = has_powershell_profile("WindowsPowerShell", userprofile);

    if has_pwsh_profile && let Some(p) = pwsh.clone() {
        return p;
    }
    if has_ps51_profile
        && !has_pwsh_profile
        && let Some(p) = powershell.clone()
    {
        return p;
    }
    if let Some(p) = pwsh {
        return p;
    }
    if let Some(p) = powershell {
        return p;
    }
    if let Some(cs) = comspec.and_then(|s| s.to_str()).filter(|s| !s.is_empty()) {
        return cs.to_string();
    }
    let win = windir.and_then(|s| s.to_str()).unwrap_or(r"C:\Windows");
    format!(r"{win}\System32\cmd.exe")
}

fn find_in_path(name: &str, path_env: Option<&OsStr>) -> Option<String> {
    std::env::split_paths(path_env?)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// A per-host or all-hosts profile under `Documents` or the
/// OneDrive-redirected `OneDrive\Documents`.
fn has_powershell_profile(flavour_dir: &str, userprofile: Option<&Path>) -> bool {
    let Some(home) = userprofile else {
        return false;
    };
    ["Documents", "OneDrive/Documents"].iter().any(|docs| {
        ["Microsoft.PowerShell_profile.ps1", "Profile.ps1"]
            .iter()
            .any(|file| home.join(docs).join(flavour_dir).join(file).is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_prefers_shell_var_then_platform_default() {
        assert_eq!(
            posix_shell(Some("/usr/local/bin/fish")),
            "/usr/local/bin/fish"
        );
        let default = posix_shell(None);
        assert_eq!(posix_shell(Some("")), default, "empty $SHELL is unset");
        if cfg!(target_os = "macos") {
            assert_eq!(default, "/bin/zsh");
        } else if cfg!(target_os = "linux") {
            assert_eq!(default, "/bin/bash");
        }
    }

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    }

    #[test]
    fn windows_order_follows_the_users_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        let pwsh = bin.join("pwsh.exe").to_string_lossy().into_owned();
        let ps51 = bin.join("powershell.exe").to_string_lossy().into_owned();
        let shell = |path: Option<&OsStr>| {
            windows_shell(
                path,
                Some(OsStr::new(r"C:\custom\cmd.exe")),
                Some(OsStr::new(r"D:\Win")),
                Some(&home),
            )
        };

        // Nothing installed: ComSpec, then WINDIR's cmd.exe.
        assert_eq!(shell(Some(&path)), r"C:\custom\cmd.exe");
        assert_eq!(
            windows_shell(Some(&path), None, Some(OsStr::new(r"D:\Win")), None),
            r"D:\Win\System32\cmd.exe"
        );

        // Only Windows PowerShell, then both: PS7 wins without a profile.
        touch(&bin.join("powershell.exe"));
        assert_eq!(shell(Some(&path)), ps51);
        touch(&bin.join("pwsh.exe"));
        assert_eq!(shell(Some(&path)), pwsh);

        // A 5.1 profile (OneDrive-redirected) picks powershell.exe…
        touch(&home.join("OneDrive/Documents/WindowsPowerShell/Profile.ps1"));
        assert_eq!(shell(Some(&path)), ps51);
        // …until a PS7 profile exists too.
        touch(&home.join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1"));
        assert_eq!(shell(Some(&path)), pwsh);
    }
}
