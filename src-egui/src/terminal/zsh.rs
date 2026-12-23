//! Give Ghostty a boundary for the prompt zsh redraws after SIGWINCH.
//! Without it, reflow of a long prompt can leave a second copy on screen.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use portable_pty::CommandBuilder;
use tempfile::TempDir;

/// Intercept only the direct, interactive user shell. A failed setup
/// must leave the original command and all its startup paths intact.
pub(super) fn configure(cmd: &mut CommandBuilder) -> Option<TempDir> {
    let [program] = cmd.get_argv().as_slice() else {
        return None;
    };
    if Path::new(program).file_name()? != "zsh"
        || cmd.get_env("CLAUDETTE_SHELL_INTEGRATION") == Some(OsStr::new("0"))
    {
        return None;
    }
    let dir = tempfile::Builder::new()
        .prefix("claudette-zsh-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .ok()?;
    std::fs::write(dir.path().join(".zshenv"), include_str!("integration.zsh")).ok()?;
    const ORIGINAL: &str = "_CLAUDETTE_ORIGINAL_ZDOTDIR";
    if let Some(path) = cmd.get_env("ZDOTDIR").map(OsStr::to_owned) {
        cmd.env(ORIGINAL, path);
    } else {
        cmd.env_remove(ORIGINAL);
    }
    cmd.env("ZDOTDIR", dir.path());
    Some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use portable_pty::{PtySize, native_pty_system};
    use std::io::{Read, Write};

    #[test]
    fn only_installs_for_the_unwrapped_interactive_zsh() {
        for (program, args, disable) in [
            ("/bin/bash", &[][..], false),
            ("nix", &["develop"], false),
            ("zsh", &["-c", "echo hi"], false),
            ("/bin/zsh", &[], true),
        ] {
            let mut cmd = CommandBuilder::new(program);
            cmd.args(args);
            cmd.env("ZDOTDIR", "original");
            cmd.env(
                "CLAUDETTE_SHELL_INTEGRATION",
                if disable { "0" } else { "1" },
            );
            assert!(configure(&mut cmd).is_none());
            assert_eq!(cmd.get_env("ZDOTDIR"), Some(OsStr::new("original")));
        }
    }

    #[test]
    fn zsh_restores_startup_directory_and_marks_the_prompt_only() {
        if !Path::new("/bin/zsh").is_file() {
            return;
        }
        for override_dir in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let dot = if override_dir {
                home.path().join("my shell")
            } else {
                home.path().to_owned()
            };
            std::fs::create_dir_all(&dot).unwrap();
            std::fs::write(dot.join(".zshenv"), "(( ++sourced ))\n").unwrap();
            std::fs::write(
                dot.join(".zshrc"),
                r#"
PROMPT='custom %? > '
print -r -- "user-rc=$sourced|${ZDOTDIR-unset}|$HOME"
"#,
            )
            .unwrap();
            let mut cmd = CommandBuilder::new("/bin/zsh");
            cmd.env_clear();
            cmd.env("HOME", home.path());
            cmd.env("TERM", "xterm-256color");
            cmd.env("PATH", "/usr/bin:/bin");
            cmd.cwd(home.path());
            if override_dir {
                cmd.env("ZDOTDIR", &dot);
            }
            let _guard = configure(&mut cmd);
            let pair = native_pty_system().openpty(PtySize::default()).unwrap();
            let mut read = pair.master.try_clone_reader().unwrap();
            let mut write = pair.master.take_writer().unwrap();
            let mut child = pair.slave.spawn_command(cmd).unwrap();
            drop(pair.slave);
            write
                .write_all(b"print -r -- RESULT; false\rexit 0\r")
                .unwrap();
            // Keep draining the master while zsh exits. On macOS the slave
            // can wait for output to drain before closing.
            let reader = std::thread::spawn(move || {
                let mut bytes = Vec::new();
                // Some PTYs return EIO on EOF.
                let _ = read.read_to_end(&mut bytes);
                bytes
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("test shell did not exit");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let bytes = reader.join().unwrap();
            let text = String::from_utf8_lossy(&bytes);
            let expected = if override_dir {
                dot.to_str().unwrap()
            } else {
                "unset"
            };
            assert!(
                text.contains(&format!("user-rc=1|{expected}|{}", home.path().display())),
                "{text:?}"
            );
            assert!(
                text.contains("\x1b]133;A;redraw=1\x07custom 0 > \x1b]133;B\x07"),
                "{text:?}"
            );
            assert!(text.contains("\x1b]133;C\x07RESULT"), "{text:?}");
            assert!(text.contains("\x1b]133;D;1\x07"), "{text:?}");
            assert!(
                text.contains("\x1b]133;A;redraw=1\x07custom 1 > \x1b]133;B\x07"),
                "{text:?}"
            );
        }
    }
}
