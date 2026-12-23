//! Settings › Command line: put the bundled `claudette` CLI on PATH.
//! The CLI ships
//! next to the GUI binary; install is a symlink into `~/.local/bin`
//! (Unix) or a copy into `%LOCALAPPDATA%\Programs\Claudette\bin`
//! (Windows), where the directory is also added to the user's PATH.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliStatus {
    /// `None` when no CLI sits next to this binary (dev builds).
    pub bundled_path: Option<PathBuf>,
    pub target_path: PathBuf,
    pub installed_current: bool,
    pub installed_stale: bool,
    pub target_dir_on_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallResult {
    pub target_path: PathBuf,
    pub target_dir_on_path: bool,
    pub path_hint: Option<String>,
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "claudette.exe"
    } else {
        "claudette"
    }
}

fn bundled_cli_path() -> Option<PathBuf> {
    bundled_cli_for(&std::env::current_exe().ok()?)
}

/// The CLI next to `exe`. In the macOS bundle both binaries sit in
/// `Contents/MacOS` (`scripts/package-egui-macos.sh`), so this finds
/// `Claudette.app/Contents/MacOS/claudette`; elsewhere it is the
/// binary's own directory (`target/release`, the Windows install dir).
fn bundled_cli_for(exe: &Path) -> Option<PathBuf> {
    let candidate = exe.parent()?.join(exe_name());
    candidate.is_file().then_some(candidate)
}

fn target_dir() -> Result<PathBuf, String> {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| "LOCALAPPDATA env var not set".to_string())?;
        Ok(PathBuf::from(local).join("Programs/Claudette/bin"))
    } else {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "could not resolve home directory".to_string())?;
        Ok(PathBuf::from(home).join(".local").join("bin"))
    }
}

fn dir_on_path(dir: &Path) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d == dir))
}

/// Byte-for-byte compare (the desktop hashes with SHA-256; equal result).
fn same_contents(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) if ma.len() == mb.len() => {
            matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

/// `cli_status` against explicit paths (testable core).
pub fn status_for(bundled: Option<PathBuf>, target: PathBuf) -> CliStatus {
    let on_path = dir_on_path(target.parent().unwrap_or(Path::new("/")));
    let exists = std::fs::symlink_metadata(&target).is_ok();
    let current = exists
        && bundled.as_ref().is_some_and(|b| {
            match (std::fs::canonicalize(&target), std::fs::canonicalize(b)) {
                (Ok(x), Ok(y)) if x == y => true,
                _ => same_contents(&target, b),
            }
        });
    CliStatus {
        bundled_path: bundled,
        target_path: target,
        installed_current: current,
        installed_stale: exists && !current,
        target_dir_on_path: on_path,
    }
}

pub fn status() -> Result<CliStatus, String> {
    Ok(status_for(
        bundled_cli_path(),
        target_dir()?.join(exe_name()),
    ))
}

/// `install_to_target`: replace a file or symlink at `target`, never a
/// directory.
pub fn install_to(bundled: &Path, target: &Path) -> Result<(), String> {
    let dir = target
        .parent()
        .ok_or_else(|| "target path has no parent".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    if let Ok(meta) = std::fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() || meta.is_file() {
            std::fs::remove_file(target)
                .map_err(|e| format!("could not replace existing {}: {e}", target.display()))?;
        } else {
            return Err(format!(
                "{} exists and is not a regular file or symlink — refusing to overwrite",
                target.display()
            ));
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(bundled, target).map_err(|e| {
            format!(
                "could not symlink {} -> {}: {e}",
                target.display(),
                bundled.display()
            )
        })
    }
    #[cfg(not(unix))]
    {
        std::fs::copy(bundled, target).map(|_| ()).map_err(|e| {
            format!(
                "could not copy {} -> {}: {e}",
                bundled.display(),
                target.display()
            )
        })
    }
}

pub fn install() -> Result<InstallResult, String> {
    let bundled = bundled_cli_path().ok_or_else(|| {
        "Bundled `claudette` CLI not found next to the GUI binary. This usually means you're running a dev build.".to_string()
    })?;
    let target = target_dir()?.join(exe_name());
    install_to(&bundled, &target)?;
    let dir = target.parent().unwrap_or(Path::new("/"));
    if cfg!(windows) {
        add_to_user_path(dir)?;
    }
    let on_path = dir_on_path(dir);
    let path_hint = (!on_path).then(|| {
        if cfg!(windows) {
            format!(
                "Restart your terminal or sign out/in for the new PATH entry ({}) to take effect.",
                dir.display()
            )
        } else {
            format!(
                "Add {} to your shell PATH:\n  echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc   # zsh\n  echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.bashrc  # bash\nThen restart the shell.",
                dir.display()
            )
        }
    });
    Ok(InstallResult {
        target_path: target,
        target_dir_on_path: on_path,
        path_hint,
    })
}

/// Appends to `HKCU\Environment\Path` without expanding its `%VAR%` entries.
/// The directory travels in the environment, never in the script text. Clearing
/// an unused variable is what broadcasts `WM_SETTINGCHANGE`.
const ADD_TO_PATH_PS1: &str = "$ErrorActionPreference = 'Stop'
$d = $env:CLAUDETTE_BIN_DIR
$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
$p = [string]$k.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
if (($p -split ';') -notcontains $d) {
  $n = if ($p) { $p.TrimEnd(';') + ';' + $d } else { $d }
  $k.SetValue('Path', $n, 'ExpandString')
  [Environment]::SetEnvironmentVariable('CLAUDETTE_PATH_PING', $null, 'User')
}";

fn add_to_user_path(dir: &Path) -> Result<(), String> {
    let out = claudette::process::std_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ADD_TO_PATH_PS1])
        .env("CLAUDETTE_BIN_DIR", dir)
        .output()
        .map_err(|e| format!("could not update the user PATH: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(format!("could not update the user PATH: {}", why.trim()))
}

pub fn uninstall_at(target: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(target).is_err() {
        return Ok(());
    }
    std::fs::remove_file(target).map_err(|e| format!("could not remove {}: {e}", target.display()))
}

pub fn uninstall() -> Result<(), String> {
    uninstall_at(&target_dir()?.join(exe_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_tracks_missing_current_and_stale_installs() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = dir.path().join("app").join(exe_name());
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, b"cli-v2").unwrap();
        let target = dir.path().join("bin").join(exe_name());

        let s = status_for(Some(bundled.clone()), target.clone());
        assert!(!s.installed_current && !s.installed_stale);

        install_to(&bundled, &target).unwrap();
        let s = status_for(Some(bundled.clone()), target.clone());
        assert!(s.installed_current && !s.installed_stale);

        // A different binary at the target is stale.
        uninstall_at(&target).unwrap();
        std::fs::write(&target, b"cli-v1").unwrap();
        let s = status_for(Some(bundled.clone()), target.clone());
        assert!(!s.installed_current && s.installed_stale);

        // No bundled CLI (dev build): never current.
        assert!(status_for(None, target.clone()).installed_stale);

        uninstall_at(&target).unwrap();
        assert!(std::fs::symlink_metadata(&target).is_err());
        uninstall_at(&target).unwrap(); // idempotent
    }

    #[test]
    fn bundled_cli_is_found_inside_a_macos_app_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let macos = dir.path().join("Claudette-egui.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let gui = macos.join("claudette-egui");
        std::fs::write(&gui, b"gui").unwrap();

        // Dev build: no CLI next to the GUI.
        assert_eq!(bundled_cli_for(&gui), None);

        // A directory with the CLI's name is not a CLI.
        std::fs::create_dir(macos.join(exe_name())).unwrap();
        assert_eq!(bundled_cli_for(&gui), None);
        std::fs::remove_dir(macos.join(exe_name())).unwrap();

        std::fs::write(macos.join(exe_name()), b"cli").unwrap();
        assert_eq!(bundled_cli_for(&gui), Some(macos.join(exe_name())));
    }
}
