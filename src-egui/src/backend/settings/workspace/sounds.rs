//! Notifications › sound list, preview playback and the test command.
//!
//! Covers (`list_notification_sounds`, `play_notification_sound`,
//! `build_notification_command`, `run_notification_command`) and
//! `cesp_preview_sound`. Everything here runs only on
//! an explicit click (preview / test).

use claudette::db::Database;

fn reap(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// `list_notification_sounds`: Default, None, then the platform's sounds.
pub fn list_notification_sounds() -> Vec<String> {
    #[allow(unused_mut)]
    let mut sounds = vec!["Default".to_string(), "None".to_string()];
    #[cfg(any(target_os = "macos", windows))]
    {
        #[cfg(target_os = "macos")]
        let (dir, ext) = (std::path::PathBuf::from("/System/Library/Sounds"), "aiff");
        #[cfg(windows)]
        let (dir, ext) = (claudette::audio::windows_media_dir(), "wav");
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut system: Vec<String> = entries
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    path.extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case(ext))
                        .then(|| path.file_stem().map(|n| n.to_string_lossy().to_string()))
                        .flatten()
                })
                .collect();
            system.sort();
            sounds.extend(system);
        }
    }
    sounds
}

/// A bare sound name: no separators, `..`, or drive prefix.
pub fn is_safe_sound_name(name: &str) -> bool {
    let b = name.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    !name.is_empty() && !name.contains(['/', '\\']) && !name.contains("..") && !drive
}

/// `play_notification_sound`.
pub fn play_notification_sound(sound: &str, volume: Option<f64>) {
    if sound == "None" {
        return;
    }
    let vol = volume
        .filter(|v| v.is_finite())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    if vol <= 0.0 || (sound != "Default" && !is_safe_sound_name(sound)) {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let path = if sound == "Default" {
            "/System/Library/Sounds/Tink.aiff".to_string()
        } else {
            format!("/System/Library/Sounds/{sound}.aiff")
        };
        if let Ok(child) = claudette::process::std_command("afplay")
            .arg("-v")
            .arg(format!("{vol}"))
            .arg(&path)
            .spawn()
        {
            reap(child);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let name = if sound == "Default" {
            "bell".to_string()
        } else {
            sound.to_lowercase()
        };
        let pa_volume = (vol * 65536.0) as u32;
        if let Ok(child) = claudette::process::std_command("canberra-gtk-play")
            .arg("-i")
            .arg(&name)
            .spawn()
            .or_else(|_| {
                claudette::process::std_command("paplay")
                    .arg("--volume")
                    .arg(pa_volume.to_string())
                    .arg(format!("/usr/share/sounds/freedesktop/stereo/{name}.oga"))
                    .spawn()
            })
        {
            reap(child);
        }
    }
    #[cfg(windows)]
    {
        if sound == "Default" {
            if !claudette::audio::play_alias_async("Notification.Default") {
                claudette::audio::play_alias_async("SystemDefault");
            }
        } else {
            let path = claudette::audio::windows_media_dir().join(format!("{sound}.wav"));
            claudette::audio::play_wav_file_async(&path);
        }
    }
}

/// `cesp_preview_sound` (a random sound of the category from the pack).
pub fn preview_pack(db: &Database, pack: &str, category: &str) -> Result<(), String> {
    let volume: f64 = db
        .get_app_setting("cesp_volume")
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0);
    claudette::cesp::validate_pack_name(pack)?;
    let dir = claudette::cesp::packs_dir().join(pack);
    let manifest = claudette::cesp::load_manifest(&dir)?;
    let sounds = claudette::cesp::resolve_category(&manifest, category)
        .ok_or_else(|| format!("No sounds for category '{category}'"))?;
    let mut state = claudette::cesp::SoundPlaybackState::new();
    let sound = state
        .pick_sound(
            &format!("preview:{category}"),
            sounds,
            std::time::Duration::ZERO,
        )
        .ok_or("No sound available")?;
    if let Some(file) = claudette::cesp::resolve_sound_file(&dir, sound) {
        claudette::cesp::play_audio_file(&file, volume);
    }
    Ok(())
}

/// `build_notification_command`: `sh -c` (or `cmd.exe /S /C`) with the
/// workspace variables; `None` for an empty command or a bare shell keyword.
pub fn build_notification_command(
    cmd: &str,
    ws_env: &claudette::env::WorkspaceEnv,
) -> Option<std::process::Command> {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return None;
    }
    #[cfg(not(windows))]
    if matches!(
        cmd,
        "done" | "then" | "else" | "elif" | "fi" | "esac" | "do" | "in"
    ) {
        return None;
    }
    #[cfg(not(windows))]
    let mut command = {
        let mut c = claudette::process::std_command("sh");
        c.arg("-c").arg(cmd);
        c
    };
    #[cfg(windows)]
    let mut command = {
        let mut c = claudette::process::std_command("cmd.exe");
        c.arg("/S").arg("/C").arg(cmd);
        c
    };
    claudette::env::enriched_env().apply_std(&mut command);
    ws_env.apply_std(&mut command);
    Some(command)
}

/// The Test button: the command (saved by the same click) with the test
/// workspace's variables (`runNotificationCommand("test-workspace", "test",
/// "", "", "main", "claudette/test-workspace")`).
pub fn run_test_notification_command(cmd: &str) -> Result<(), String> {
    let ws_env = claudette::env::WorkspaceEnv {
        workspace_name: "test-workspace".into(),
        workspace_id: "test".into(),
        workspace_path: String::new(),
        root_path: String::new(),
        default_branch: "main".into(),
        branch_name: "claudette/test-workspace".into(),
        session_vars: Vec::new(),
    };
    if let Some(mut command) = build_notification_command(cmd, &ws_env) {
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = command.spawn().map_err(|e| e.to_string())?;
        reap(child);
    }
    Ok(())
}
