//! Native save dialog shared by attachments and document exports.
use claudette::process::std_command;
use std::path::PathBuf;

/// Static scripts only. The suggested basename travels separately as
/// data and the user explicitly chooses the final save location.
pub(super) fn destination(name: &str) -> Result<Option<PathBuf>, String> {
    const MACOS: &str = "on run argv\nreturn POSIX path of (choose file name default name (item 1 of argv))\nend run";
    const WINDOWS: &str = r#"Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$d = New-Object System.Windows.Forms.SaveFileDialog
$d.FileName = $env:CLAUDETTE_FILENAME
if ($d.ShowDialog() -eq 'OK') { $d.FileName }"#;
    let output = if cfg!(target_os = "macos") {
        std_command("osascript").args(["-e", MACOS, name]).output()
    } else if cfg!(windows) {
        std_command("powershell")
            .env("CLAUDETTE_FILENAME", name)
            .args(["-NoProfile", "-STA", "-Command", WINDOWS])
            .output()
    } else {
        std_command("zenity")
            .args([
                "--file-selection",
                "--save",
                "--confirm-overwrite",
                "--filename",
                name,
            ])
            .output()
            .or_else(|_| {
                std_command("kdialog")
                    .args(["--getsavefilename", name])
                    .output()
            })
    }
    .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        if message.contains("(-128)")
            || (cfg!(target_os = "linux") && output.status.code() == Some(1))
        {
            return Ok(None);
        }
        return Err(format!("Could not choose a file: {message}"));
    }
    let out = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let path = out.trim_end_matches(['\n', '\r']);
    Ok((!path.is_empty()).then(|| PathBuf::from(path)))
}
