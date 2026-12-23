//! Linux and Windows installation, the way `tauri-plugin-updater` does it:
//! `dpkg -i` through `pkexec` or `sudo`, or the NSIS setup run with
//! `/P /R /UPDATE /ARGS`. Built in tests on every platform; the commands go
//! through [`Runner`], so no test starts an installer.

// The host half is unused in macOS test builds.
#![cfg_attr(target_os = "macos", allow(dead_code))]

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::process::Stdio;

use super::*;

/// Where the `.deb` puts the app, the path Tauri's package used.
const DEB_EXECUTABLE: &str = "/usr/bin/claudette-app";
/// Present when dpkg owns an installed `claudette` package.
const DEB_FILE_LIST: &str = "/var/lib/dpkg/info/claudette.list";
const SLOT_PREFIX: &str = ".claudette-install-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Package {
    Deb,
    Nsis,
}

impl Package {
    pub(super) fn host() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Deb)
        } else if cfg!(windows) {
            Some(Self::Nsis)
        } else {
            None
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Deb => ".deb",
            Self::Nsis => "-setup.exe",
        }
    }

    /// The first bytes of a file of this type.
    fn magic(self) -> &'static [u8] {
        match self {
            Self::Deb => b"!<arch>\ndebian-binary",
            Self::Nsis => b"MZ",
        }
    }
}

fn deb_install(exe: &Path, file_list: &Path) -> bool {
    exe == Path::new(DEB_EXECUTABLE) && file_list.is_file()
}

/// Windows zips update too: the setup installs into the standard folder.
/// A Linux copy must be the one dpkg installed.
pub(super) fn supported_here() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| match Package::host() {
        Some(Package::Deb) => {
            std::env::current_exe().is_ok_and(|exe| deb_install(&exe, Path::new(DEB_FILE_LIST)))
        }
        Some(Package::Nsis) => true,
        None => false,
    })
}

pub(super) fn eligible(st: &stage::StagedUpdate, package: Package) -> bool {
    compatible(st)
        && st
            .artifact
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n.ends_with(package.suffix()))
}

#[derive(Debug)]
pub struct Prepared {
    package: Package,
    slot: TempDir,
    file: PathBuf,
    backup: Option<TempDir>,
    record: BootProbation,
}

pub(crate) fn prepare(st: &stage::StagedUpdate) -> Result<Prepared, String> {
    let package = Package::host().ok_or("This platform cannot install updates.")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    prepare_in(
        st,
        package,
        &exe,
        &claudette::path::data_dir(),
        verify::UPDATER_PUBKEY,
    )
}

fn private_dir(parent: &Path, prefix: &str) -> Result<TempDir, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    builder.tempdir_in(parent).map_err(|e| e.to_string())
}

/// Setups left by earlier updates (one must outlive the app that ran it).
fn remove_old_slots(data: &Path) {
    for entry in fs::read_dir(data).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(SLOT_PREFIX) && real_dir(&entry.path()) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Resolve the NSIS target directory for a portable copy (no `uninstall.exe`),
/// matching `installer.nsi`: existing registry `UninstallString` parent,
/// then `%LOCALAPPDATA%\Claudette`, falling back to `folder`.
fn default_nsis_install_dir(folder: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = nsis_registry_install_dir() {
            return dir;
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(local).join("Claudette");
    }
    folder.to_owned()
}

#[cfg(windows)]
fn nsis_registry_install_dir() -> Option<PathBuf> {
    let out = claudette::process::std_command("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Claudette",
            "/v",
            "UninstallString",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_uninstall_dir(&text)
}

/// The folder in `reg query`'s `UninstallString` line, quoted or not.
#[cfg(any(windows, test))]
fn parse_uninstall_dir(reg_output: &str) -> Option<PathBuf> {
    for line in reg_output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("UninstallString") {
            continue;
        }
        let after_type = trimmed
            .split_once("REG_EXPAND_SZ")
            .or_else(|| trimmed.split_once("REG_SZ"))
            .map(|(_, v)| v.trim())?;
        let unquoted = after_type
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(after_type);
        if let Some(parent) = Path::new(unquoted).parent()
            && !parent.as_os_str().is_empty()
        {
            return Some(parent.to_path_buf());
        }
    }
    None
}

fn prepare_in(
    st: &stage::StagedUpdate,
    package: Package,
    exe: &Path,
    data: &Path,
    public_key: &str,
) -> Result<Prepared, String> {
    let dir = stage::stage_dir(data, &st.version);
    if !eligible(st, package)
        || st.dir != dir
        || st.artifact != dir.join(stage::artifact_name(&st.url))
        || !st.artifact.symlink_metadata().is_ok_and(|m| {
            m.is_file() && m.len() == st.bytes && st.bytes <= stage::MAX_ARTIFACT_BYTES
        })
    {
        return Err("This release has no compatible signed installer.".into());
    }
    if boot_probation::sentinel_path(data)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("The previous update has not finished its startup check.".into());
    }
    let data = fs::canonicalize(data).map_err(|e| e.to_string())?;
    remove_old_slots(&data);
    // Install a private copy, checked again, not the revealable staged file.
    let slot = private_dir(&data, SLOT_PREFIX)?;
    let file = slot.path().join(stage::artifact_name(&st.url));
    fs::copy(&st.artifact, &file).map_err(|e| e.to_string())?;
    verify::verify_file(public_key, &st.signature, &file, stage::MAX_ARTIFACT_BYTES)?;
    verify::check_digest(&st.sha256, &stage::hash_file(&file)?)?;
    let mut magic = Vec::new();
    fs::File::open(&file)
        .and_then(|f| f.take(package.magic().len() as u64).read_to_end(&mut magic))
        .map_err(|e| e.to_string())?;
    if magic != package.magic() {
        return Err("The signed download is not an installer for this platform.".into());
    }
    let created_at = chrono::Utc::now().to_rfc3339();
    let folder = exe.parent().ok_or("The app has no installation folder.")?;
    // Only an installed copy is backed up: a portable one can sit in a
    // folder full of other files, which a rollback would replace. Its NSIS
    // target_path must match where `installer.nsi` installs and relaunches
    // (`UninstallString` parent or `%LOCALAPPDATA%\Claudette`), otherwise
    // `boot_probation::owns` will never clear the sentinel.
    let (backup, backup_error, target) = match package {
        Package::Deb => (
            None,
            Some("Claudette is a system package. Reinstall the previous .deb to go back.".into()),
            exe.to_owned(),
        ),
        Package::Nsis if !folder.join("uninstall.exe").is_file() => (
            None,
            Some("This copy was not installed by the setup, so it was not backed up.".into()),
            default_nsis_install_dir(folder),
        ),
        Package::Nsis => {
            let backup = private_dir(&data, BACKUP_PREFIX)?;
            boot_probation::copy_path(folder, &backup.path().join("Previous"))
                .map_err(|e| format!("Could not back up the installation. {e}"))?;
            fs::write(backup.path().join(".claudette-egui"), &created_at)
                .map_err(|e| e.to_string())?;
            (Some(backup), None, folder.to_owned())
        }
    };
    let executable_path = match package {
        Package::Deb => exe.to_owned(),
        Package::Nsis => target.join("claudette-app.exe"),
    };
    let record = BootProbation {
        status: ProbationStatus::Pending,
        failed_version: st.version.clone(),
        previous_version: BUILD.into(),
        download_url: st.url.clone(),
        install_kind: match package {
            Package::Deb => InstallKind::LinuxAppImage,
            Package::Nsis => InstallKind::WindowsInstallDir,
        },
        target_path: target,
        // The setup installs `claudette-app.exe`, whatever ran the update.
        executable_path,
        backup_path: backup.as_ref().map(|b| b.path().join("Previous")),
        backup_error,
        attempts: 0,
        data_dir: data,
        created_at,
        latest_stage: None,
        probation_secs: None,
        log_tail: None,
    };
    Ok(Prepared {
        package,
        slot,
        file,
        backup,
        record,
    })
}

/// Runs one command to completion: whether it succeeded, and its stdout.
pub(crate) trait Runner {
    fn run(
        &self,
        program: &str,
        args: &[&OsStr],
        input: Option<&str>,
    ) -> std::io::Result<(bool, String)>;
}

struct System;

impl Runner for System {
    fn run(
        &self,
        program: &str,
        args: &[&OsStr],
        input: Option<&str>,
    ) -> std::io::Result<(bool, String)> {
        let mut command = claudette::process::std_command(program);
        command.args(args).stdout(Stdio::piped());
        // A terminal's `sudo` prompt reads the inherited stdin.
        if input.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command.spawn()?;
        if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
            writeln!(pipe, "{input}")?;
        }
        let out = child.wait_with_output()?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ))
    }
}

/// The plugin's order: `pkexec`, a graphical password box for `sudo -S`,
/// then plain `sudo`. Prefers `apt-get` (with `APT::Sandbox::User=root` so it
/// can read the private `0o700` slot directory) so newly added `.deb`
/// dependencies are resolved automatically; falls back to `dpkg -i` when
/// `apt-get` is unavailable.
fn install_deb(runner: &dyn Runner, file: &Path) -> Result<(), String> {
    install_deb_with(runner, file, Path::new("/usr/bin/apt-get").is_file())
}

fn install_deb_with(runner: &dyn Runner, file: &Path, use_apt: bool) -> Result<(), String> {
    let cmd: Vec<&OsStr> = if use_apt {
        vec![
            "apt-get".as_ref(),
            "-o".as_ref(),
            "APT::Sandbox::User=root".as_ref(),
            "install".as_ref(),
            "-y".as_ref(),
            file.as_os_str(),
        ]
    } else {
        vec!["dpkg".as_ref(), "-i".as_ref(), file.as_os_str()]
    };
    if matches!(runner.run("pkexec", &cmd, None), Ok((true, _))) {
        return Ok(());
    }
    let prompts: [(&str, &[&str]); 2] = [
        (
            "zenity",
            &[
                "--password",
                "--title=Authentication Required",
                "--text=Enter your password to install the update:",
            ],
        ),
        (
            "kdialog",
            &["--password", "Enter your password to install the update:"],
        ),
    ];
    let password = prompts.iter().find_map(|(program, args)| {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        match runner.run(program, &args, None) {
            Ok((true, out)) => Some(out.trim().to_owned()),
            _ => None,
        }
    });
    if let Some(password) = password {
        let mut args = vec!["-S".as_ref()];
        args.extend_from_slice(&cmd);
        if matches!(runner.run("sudo", &args, Some(&password)), Ok((true, _))) {
            return Ok(());
        }
    }
    match runner.run("sudo", &cmd, None) {
        Ok((true, _)) => Ok(()),
        _ => {
            let hint = if use_apt {
                format!("sudo apt-get install {}", file.display())
            } else {
                format!("sudo dpkg -i {}", file.display())
            };
            Err(format!(
                "Could not install the package. Install it by hand with: {hint}"
            ))
        }
    }
}

#[derive(Debug, Clone)]
pub struct Restart {
    record: BootProbation,
    /// The setup still to run, with its arguments. `None`: already installed.
    installer: Option<(PathBuf, Vec<OsString>)>,
}

impl Restart {
    pub(super) fn installed(&self) -> bool {
        self.installer.is_none()
    }
}

/// The plugin's flags, then this launch's arguments for the new app.
fn installer_args(app_args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    ["/P", "/R", "/UPDATE", "/ARGS"]
        .into_iter()
        .map(OsString::from)
        .chain(app_args)
        .collect()
}

fn app_args() -> Vec<OsString> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if !crate::os::background::enabled() && !args.iter().any(|a| a == "--no-background") {
        args.push("--no-background".into());
    }
    args
}

fn apply_with(
    ready: &Prepared,
    runner: &dyn Runner,
    app_args: Vec<OsString>,
) -> Result<Restart, String> {
    let record = ready.record.clone();
    let sentinel = boot_probation::sentinel_path(&record.data_dir);
    let mut tmp = tempfile::NamedTempFile::new_in(&record.data_dir).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
    tmp.write_all(&bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist_noclobber(&sentinel)
        .map_err(|e| format!("Could not record update recovery information. {e}"))?;
    let installer = match ready.package {
        Package::Deb => {
            if let Err(e) = install_deb(runner, &ready.file) {
                let _ = fs::remove_file(&sentinel);
                return Err(e);
            }
            None
        }
        Package::Nsis => Some((ready.file.clone(), installer_args(app_args))),
    };
    Ok(Restart { record, installer })
}

impl Prepared {
    /// Keep what outlives this process: the setup and the backup.
    fn keep(self) {
        if self.package == Package::Nsis {
            let _ = self.slot.keep();
        }
        if let Some(backup) = self.backup {
            let _ = backup.keep();
        }
    }
}

/// Install (Linux) or line up the setup (Windows), recording the probation
/// first, and hand the files over to the restart.
pub(crate) fn apply(ready: Prepared) -> Result<Restart, String> {
    let restart = apply_with(&ready, &System, app_args())?;
    ready.keep();
    Ok(restart)
}

/// After shutdown: run the setup (it restarts the app), or start the newly
/// installed binary.
pub(crate) fn restart(restart: Restart) {
    let Restart { record, installer } = restart;
    let Some((setup, args)) = installer else {
        return start(&record.executable_path);
    };
    if let Err(error) = claudette::process::std_command(&setup).args(args).spawn() {
        tracing::error!(%error, "cannot run the update installer");
        let _ = fs::remove_file(boot_probation::sentinel_path(&record.data_dir));
        clean_previous(&record.data_dir, &record);
        if let Ok(exe) = std::env::current_exe() {
            start(&exe);
        }
    }
}

fn start(exe: &Path) {
    let mut command = claudette::process::std_command(exe);
    command.args(app_args());
    // Replace the process on Unix, so the data-dir lock is free for the new one.
    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(&mut command);
    #[cfg(not(unix))]
    let Err(error) = command.spawn() else {
        return;
    };
    tracing::error!(%error, "cannot start Claudette again");
}

#[cfg(test)]
#[path = "package_tests.rs"]
mod tests;
