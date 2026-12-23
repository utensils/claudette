//! Workspace → Open in Terminal (`open_workspace_in_terminal` and
//! `open_workspace_in_app_inner`).
//!
//! The terminal is Settings › Apps' default (`default_terminal_app_id`)
//! when it is installed, else the first detected terminal; it launches the
//! way its `apps.json` entry says (AppleScript for iTerm2 / Terminal.app,
//! `open -a` for a bundle-only app, or its binary with `{}` replaced by the
//! worktree path). With no terminal detected, the platform fallbacks run
//! in order. Every spawn goes through `claudette::process`; Windows
//! terminals get a console window of their own (`new_console_window`).

use claudette::code_trust::git_guard;
use claudette::env_provider::types::EnvMap;
use claudette::process::CommandWindowExt as _;

use super::settings::system::apps::{self, AppCategory, AppEntry, DetectedApp};
use super::{ToastKind, Worker, with_db};

pub const SETTING_KEY: &str = "default_terminal_app_id";

/// `select_workspace_terminal_app_id`.
pub fn select_terminal(detected: &[DetectedApp], preferred: Option<&str>) -> Option<String> {
    let mut terminals = detected
        .iter()
        .filter(|a| a.category == AppCategory::Terminal);
    if let Some(id) = preferred.map(str::trim).filter(|id| !id.is_empty())
        && let Some(app) = terminals.clone().find(|a| a.id == id)
    {
        return Some(app.id.clone());
    }
    terminals.next().map(|a| a.id.clone())
}

/// How one launch runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// `osascript` with the iTerm2 / Terminal.app script, path as `argv`.
    AppleScript { app_id: String },
    /// `open <path>` / `open -a <app> <path>`.
    Open { app: Option<String> },
    /// The binary with its arguments.
    Binary { program: String, args: Vec<String> },
}

/// The launch for a detected terminal (`open_workspace_in_app_inner`).
pub fn plan(entry: &AppEntry, detected: &DetectedApp, worktree: &str) -> Launch {
    let first = entry.open_args.first().map(String::as_str);
    if cfg!(target_os = "macos") {
        match first {
            Some("__applescript__") => {
                return Launch::AppleScript {
                    app_id: entry.id.clone(),
                };
            }
            Some("__open__") => return Launch::Open { app: None },
            _ => {}
        }
        if first == Some("__open_a__") || detected.detected_path.ends_with(".app") {
            return Launch::Open {
                app: Some(detected.detected_path.clone()),
            };
        }
    }
    Launch::Binary {
        program: detected.detected_path.clone(),
        args: entry
            .open_args
            .iter()
            .map(|a| a.replace("{}", worktree))
            .collect(),
    }
}

/// The command for a terminal that is asked for a window.
fn shell_line(app_id: &str, worktree: &str, guard: &EnvMap) -> std::io::Result<String> {
    if !guard.is_empty() {
        return guarded_line(worktree, guard);
    }
    let dir = sh_quote(worktree);
    Ok(match app_id {
        "iterm2" => format!("cd {dir} && exec $SHELL"),
        _ => format!("cd {dir}"),
    })
}

/// The same for untrusted code. The window's shell has its app's environment,
/// so the git settings (`guard`) come from a script that then starts a new
/// shell. The one that types the line never enters the directory, or its
/// `chpwd` hooks and prompt would run git there without them.
///
/// The settings can be many, and a terminal cuts a line off that is typed
/// before its shell is ready (after 1024 bytes on macOS), hence a file.
fn guarded_line(worktree: &str, guard: &EnvMap) -> std::io::Result<String> {
    // Behind the settings that the user's shell exports already.
    let mut script = String::from("rm -f \"$0\"\nn=${GIT_CONFIG_COUNT:-0}\n");
    let get = |name: String| guard.get(&name)?.as_deref().map(sh_quote);
    for i in 0.. {
        let (Some(key), Some(value)) = (
            get(format!("GIT_CONFIG_KEY_{i}")),
            get(format!("GIT_CONFIG_VALUE_{i}")),
        ) else {
            break;
        };
        script.push_str(&format!(
            "export \"GIT_CONFIG_KEY_$n\"={key} \"GIT_CONFIG_VALUE_$n\"={value}\nn=$((n+1))\n"
        ));
    }
    let dir = sh_quote(worktree);
    script.push_str(&format!(
        "export GIT_CONFIG_COUNT=$n {}=1\ncd {dir}\nexec \"${{SHELL:-/bin/sh}}\"\n",
        claudette::code_trust::ENV_UNTRUSTED
    ));
    let mut file = tempfile::NamedTempFile::new()?;
    std::io::Write::write_all(&mut file, script.as_bytes())?;
    let (_, path) = file.keep().map_err(|e| e.error)?;
    Ok(format!("exec sh {}", sh_quote(&path.to_string_lossy())))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `on run argv` scripts: the command is an argument, never interpolated.
fn applescript(app_id: &str) -> Option<&'static str> {
    match app_id {
        "iterm2" => Some(
            r#"on run argv
    set cmd to item 1 of argv
    tell application "iTerm"
        activate
        if (count of windows) = 0 then
            create window with default profile command cmd
        else
            tell current window
                set newTab to (create tab with default profile)
                tell current session of newTab
                    write text cmd
                end tell
            end tell
        end if
    end tell
end run"#,
        ),
        "macos-terminal" => Some(
            r#"on run argv
    set cmd to item 1 of argv
    tell application "Terminal"
        activate
        do script cmd
    end tell
end run"#,
        ),
        _ => None,
    }
}

/// The platform's terminals to try, in order, when none was detected.
pub fn fallbacks(worktree: &str) -> Vec<Launch> {
    let bin = |program: &str, args: &[&str]| Launch::Binary {
        program: program.to_string(),
        args: args.iter().map(|a| a.to_string()).collect(),
    };
    if cfg!(target_os = "macos") {
        vec![Launch::AppleScript {
            app_id: "macos-terminal".into(),
        }]
    } else if cfg!(windows) {
        vec![
            bin("wt.exe", &["-d", worktree]),
            bin("pwsh.exe", &["-NoExit", "-WorkingDirectory", worktree]),
            bin(
                "powershell.exe",
                &["-NoExit", "-WorkingDirectory", worktree],
            ),
            bin("cmd.exe", &["/D", "/K"]),
        ]
    } else {
        let xterm = format!("cd '{}' && exec bash", worktree.replace('\'', r"'\''"));
        vec![
            bin("gnome-terminal", &["--working-directory", worktree]),
            bin("konsole", &["--workdir", worktree]),
            bin("xfce4-terminal", &["--working-directory", worktree]),
            bin("xterm", &["-e", "bash", "-c", &xterm]),
            bin("alacritty", &["--working-directory", worktree]),
            bin("kitty", &["--directory", worktree]),
        ]
    }
}

async fn spawn(launch: &Launch, worktree: &str, terminal: bool) -> Result<(), String> {
    let dir = std::path::Path::new(worktree);
    let mut cmd = match launch {
        Launch::AppleScript { app_id } => {
            let script = applescript(app_id)
                .ok_or_else(|| format!("No AppleScript handler for app '{app_id}'"))?;
            let mut c = claudette::process::command("osascript");
            let guard = if claudette::code_trust::trust_at(dir).is_untrusted() {
                git_guard::env_overlay(dir, |_| None).await
            } else {
                EnvMap::new()
            };
            let line = shell_line(app_id, worktree, &guard).map_err(|e| e.to_string())?;
            c.args(["-e", script, "--", &line]);
            c
        }
        Launch::Open { app } => {
            let mut c = claudette::process::command("open");
            if let Some(app) = app {
                c.args(["-a", app]);
            }
            c.arg(worktree);
            c
        }
        Launch::Binary { program, args } => {
            let mut c = claudette::process::command(program);
            c.args(args);
            c.current_dir(worktree);
            // A console terminal (cmd, pwsh) needs a visible window of its
            // own; a no-op outside Windows.
            if terminal {
                c.new_console_window();
            }
            c
        }
    };
    claudette::env::enriched_env().apply(&mut cmd);
    // As in the app's own terminal. It reaches one that starts here, not one
    // that `open` asks for a window: that app has its own environment. An
    // editor gets no guard: the window it opens may hold the user's other
    // projects too.
    if terminal {
        git_guard::guard_command_env(&mut cmd, dir).await;
    }
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Reap it so the launcher does not linger as a zombie.
    crate::backend::spawn_detached(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

fn label(launch: &Launch) -> String {
    match launch {
        Launch::AppleScript { app_id } => app_id.clone(),
        Launch::Open { app } => app.clone().unwrap_or_else(|| "open".into()),
        Launch::Binary { program, .. } => program.clone(),
    }
}

/// Re-resolve the id with the current app configuration off the UI thread.
/// A stale menu entry can no longer send the worktree to the wrong handler.
pub async fn open_app(w: &Worker, app_id: String, worktree: String) {
    let selected = super::blocking(move || {
        let config = apps::config();
        let app = apps::detect_in(&config)
            .into_iter()
            .find(|a| a.id == app_id)?;
        let entry = config.apps.into_iter().find(|a| a.id == app_id)?;
        Some((entry, app))
    })
    .await;
    let result = match selected {
        Ok(Some((entry, app))) => spawn(
            &plan(&entry, &app, &worktree),
            &worktree,
            app.category == AppCategory::Terminal,
        )
        .await
        .map_err(|e| {
            tracing::warn!(target: "claudette::egui", error = %e, "workspace app failed to open");
            crate::i18n::tf(
                "chat",
                "workspace_actions_open_failed",
                &[("app", &app.name)],
            )
        }),
        Ok(None) => Err("The selected app is no longer installed.".to_string()),
        Err(e) => Err(e.to_string()),
    };
    if let Err(e) = result {
        w.emitter.toast(ToastKind::Error, e);
    }
}

async fn run(w: &Worker, worktree: &str) -> Result<(), String> {
    let preferred = with_db(w, |db| {
        db.get_app_setting(SETTING_KEY).map_err(|e| e.to_string())
    })
    .await
    .ok()
    .flatten();
    let (config, detected) = crate::backend::blocking(|| {
        let config = apps::config();
        let detected = apps::detect_in(&config);
        (config, detected)
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Some(id) = select_terminal(&detected, preferred.as_deref()) {
        let entry = config.apps.iter().find(|a| a.id == id);
        let app = detected.iter().find(|a| a.id == id);
        if let (Some(entry), Some(app)) = (entry, app) {
            let launch = plan(entry, app, worktree);
            tracing::info!(target: "claudette::workspace", terminal_app_id = %id, "opening workspace in terminal");
            return spawn(&launch, worktree, true)
                .await
                .map_err(|e| format!("Failed to launch {}: {e}", entry.name));
        }
    }
    tracing::warn!(target: "claudette::workspace", "no detected terminal app found; using platform fallback");
    let mut errors = Vec::new();
    for launch in fallbacks(worktree) {
        match spawn(&launch, worktree, true).await {
            Ok(()) => return Ok(()),
            Err(e) => errors.push(format!("{}: {e}", label(&launch))),
        }
    }
    Err(format!(
        "No terminal emulator found. Tried: {}",
        errors.join(", ")
    ))
}

pub async fn open(w: &Worker, worktree: String) {
    if let Err(e) = run(w, &worktree).await {
        w.emitter
            .toast(ToastKind::Error, format!("Failed to open in terminal: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(id: &str, category: AppCategory, path: &str) -> DetectedApp {
        DetectedApp {
            id: id.into(),
            name: id.into(),
            category,
            detected_path: path.into(),
        }
    }

    fn entry(id: &str, open_args: &[&str]) -> AppEntry {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "category": "terminal",
            "open_args": open_args,
        }))
        .unwrap()
    }

    #[test]
    fn select_prefers_the_installed_default_then_the_first_terminal() {
        let apps = [
            detected("vscode", AppCategory::Editor, "/bin/code"),
            detected("ghostty", AppCategory::Terminal, "/bin/ghostty"),
            detected("kitty", AppCategory::Terminal, "/bin/kitty"),
        ];
        assert_eq!(
            select_terminal(&apps, Some(" kitty ")).as_deref(),
            Some("kitty")
        );
        assert_eq!(
            select_terminal(&apps, Some("wezterm")).as_deref(),
            Some("ghostty")
        );
        assert_eq!(
            select_terminal(&apps, Some("vscode")).as_deref(),
            Some("ghostty")
        );
        assert_eq!(select_terminal(&apps, None).as_deref(), Some("ghostty"));
        assert_eq!(select_terminal(&apps[..1], None), None);
    }

    #[test]
    fn a_trusted_worktree_is_entered_as_before() {
        let none = EnvMap::new();
        assert_eq!(
            shell_line("macos-terminal", "/w/it's", &none).unwrap(),
            r"cd '/w/it'\''s'"
        );
        assert_eq!(
            shell_line("iterm2", "/w", &none).unwrap(),
            "cd '/w' && exec $SHELL"
        );
    }

    /// The whole way through a shell with a `cd` hook and git settings of its
    /// own, with the real guard.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_terminal_that_already_runs_enters_a_fork_only_with_the_guard() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("it's a \"fork\"");
        std::fs::create_dir(&wt).unwrap();
        let git = claudette::process::std_command("git")
            .args(["init", "-q"])
            .arg(&wt)
            .status()
            .unwrap();
        assert!(git.success());
        let shell = dir.path().join("shell");
        let ask = "#!/bin/sh\npwd -P; git config user.note; git config core.hooksPath; \
                   echo $CLAUDETTE_CODE_UNTRUSTED\n";
        std::fs::write(&shell, ask).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let guard = git_guard::env_overlay(&wt, |_| None).await;
        for app in ["macos-terminal", "iterm2"] {
            let line = shell_line(app, &wt.to_string_lossy(), &guard).unwrap();
            assert!(line.len() < 1024);
            let script = format!("cd() {{ echo hook; command cd \"$@\"; }}\n{line}");
            let out = claudette::process::std_command("/bin/sh")
                .args(["-c", &script])
                .envs([
                    ("GIT_CONFIG_COUNT", "1"),
                    ("GIT_CONFIG_KEY_0", "user.note"),
                    ("GIT_CONFIG_VALUE_0", "kept"),
                ])
                .env("SHELL", &shell)
                .output()
                .unwrap();
            let real = wt.canonicalize().unwrap();
            let hooks = wt.join(".git/HEAD/no-hooks");
            let expected = format!("{}\nkept\n{}\n1\n", real.display(), hooks.display());
            assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{out:?}");
            let script = line.strip_prefix("exec sh '").unwrap();
            assert!(!std::path::Path::new(script.trim_end_matches('\'')).exists());
        }
    }

    #[test]
    fn binary_launch_substitutes_the_worktree() {
        let e = entry("kitty", &["--directory", "{}"]);
        let d = detected("kitty", AppCategory::Terminal, "/usr/bin/kitty");
        assert_eq!(
            plan(&e, &d, "/w/a b"),
            Launch::Binary {
                program: "/usr/bin/kitty".into(),
                args: vec!["--directory".into(), "/w/a b".into()],
            }
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_sentinels_and_bundles() {
        let d = detected("iterm2", AppCategory::Terminal, "/Applications/iTerm.app");
        assert_eq!(
            plan(&entry("iterm2", &["__applescript__"]), &d, "/w"),
            Launch::AppleScript {
                app_id: "iterm2".into()
            }
        );
        let d = detected(
            "ghostty",
            AppCategory::Terminal,
            "/Applications/Ghostty.app",
        );
        assert_eq!(
            plan(&entry("ghostty", &["{}"]), &d, "/w"),
            Launch::Open {
                app: Some("/Applications/Ghostty.app".into())
            }
        );
        assert!(applescript("iterm2").unwrap().contains("item 1 of argv"));
        assert!(
            shell_line("iterm2", "/w/it's", &Default::default())
                .unwrap()
                .contains(r"'/w/it'\''s'")
        );
        assert!(applescript("macos-terminal").is_some());
        assert!(applescript("ghostty").is_none());
    }

    #[test]
    fn fallbacks_quote_the_path_and_put_the_platform_default_first() {
        let list = fallbacks("/w/it's");
        assert!(!list.is_empty());
        if cfg!(target_os = "macos") {
            assert_eq!(
                list[0],
                Launch::AppleScript {
                    app_id: "macos-terminal".into()
                }
            );
        } else if cfg!(windows) {
            assert!(matches!(&list[0], Launch::Binary { program, .. } if program == "wt.exe"));
        } else {
            let xterm = list
                .iter()
                .find_map(|l| match l {
                    Launch::Binary { program, args } if program == "xterm" => Some(args.clone()),
                    _ => None,
                })
                .unwrap();
            assert_eq!(xterm[3], r"cd '/w/it'\''s' && exec bash");
        }
    }

    #[test]
    fn default_apps_json_entries_carry_launch_args() {
        let config = apps::embedded();
        let terminal = config
            .apps
            .iter()
            .find(|a| a.id == "macos-terminal")
            .expect("Terminal.app entry");
        assert_eq!(terminal.open_args, ["__applescript__"]);
    }
}
