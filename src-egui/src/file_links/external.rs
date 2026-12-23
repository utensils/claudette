//! Unindexed paths in chat can refer to local artifacts outside a worktree.
//! Never probe the disk while rendering, or send arbitrary URIs to an OS opener.
use super::{BlockHost, location, relative};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct ExternalFile(PathBuf);

impl ExternalFile {
    /// Only a visible path or an explicit claudettepath: link may opt in.
    /// Workspace links and agent-managed files take precedence at the caller.
    pub fn from_chat(host: &BlockHost, raw: &str) -> Option<Self> {
        if host.document.is_some() || host.source.is_some() || raw.len() > 8192 {
            return None;
        }
        let root = host.worktree.as_deref()?;
        let raw = raw.trim();
        let drive = cfg!(windows) && raw.as_bytes().get(1) == Some(&b':');
        if !raw.starts_with(['/', '~']) && !drive {
            return None;
        }
        let normalized = raw.replace('\\', "/");
        let (path, jump) =
            location(&normalized).map_or((normalized.as_str(), false), |(p, _)| (p, true));
        if path.contains("//")
            || path.contains(['<', '>', '"', '|', '*', '?'])
            || path.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            || path
                .split('/')
                .any(|s| matches!(s, "." | "..") || s.eq_ignore_ascii_case(".git"))
            || path.ends_with('/')
        {
            return None;
        }
        let name = path.rsplit('/').next()?;
        if !jump
            && !name.contains('.')
            && !matches!(
                name.to_ascii_lowercase().as_str(),
                "readme" | "dockerfile" | "makefile" | "justfile"
            )
        {
            return None;
        }
        let expanded = if let Some(rest) = path.strip_prefix("~/") {
            if rest.contains(':') {
                return None;
            }
            dirs::home_dir()?.join(rest)
        } else {
            let drive = cfg!(windows)
                && path.as_bytes().get(1..3) == Some(b":/")
                && path.as_bytes()[0].is_ascii_alphabetic();
            if drive {
                if path[2..].contains(':') {
                    return None;
                }
            } else if path.contains(':')
                || ![
                    "/Users/",
                    "/home/",
                    "/tmp/",
                    "/var/",
                    "/private/",
                    "/Volumes/",
                    "/workspaces/",
                    "/workspace/",
                ]
                .iter()
                .any(|p| path.starts_with(p))
            {
                return None;
            }
            PathBuf::from(path)
        };
        // The system handler can execute these instead of displaying them.
        let ext = expanded
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "app"
                | "command"
                | "workflow"
                | "scpt"
                | "desktop"
                | "appimage"
                | "exe"
                | "com"
                | "bat"
                | "cmd"
                | "scr"
                | "msi"
                | "lnk"
                | "url"
                | "ps1"
                | "vbs"
                | "hta"
                | "jscript"
                | "wsf"
        ) {
            return None;
        }
        if !expanded.is_absolute()
            || relative(&expanded.to_str()?.replace('\\', "/"), root).is_some()
        {
            return None;
        }
        Some(Self(expanded))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn confirm(self) -> crate::ui::modal::Confirm {
        crate::ui::modal::Confirm {
            title: "Open outside the workspace?".into(),
            body: format!(
                "Open this file in the system’s default app?\n\n{}",
                self.path().display()
            ),
            confirm: "Open".into(),
            danger: false,
            action: crate::state::Action::OpenLocalFile(self),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn drive_paths_only_open_outside_the_worktree() {
        let host = BlockHost {
            workspace_id: Some("w".into()),
            worktree: Some(r"C:\project".into()),
            ..Default::default()
        };
        for blocked in [
            r"\\server\share\a.csv",
            r"C:\data\a:ads.csv",
            r"C:\project\a.csv",
            r"C:\data\installer.exe",
        ] {
            assert!(
                ExternalFile::from_chat(&host, blocked).is_none(),
                "{blocked}"
            );
        }
        assert!(ExternalFile::from_chat(&host, r"C:\data\report.csv:2").is_some());
    }

    #[test]
    #[cfg(unix)]
    fn external_chat_files_are_local_and_require_an_explicit_open() {
        let mut host = BlockHost {
            workspace_id: Some("w".into()),
            worktree: Some("/tmp/project".into()),
            ..Default::default()
        };
        let file = ExternalFile::from_chat(&host, "/tmp/report 1.csv:19:2").unwrap();
        assert_eq!(file.path(), Path::new("/tmp/report 1.csv"));
        let confirm = file.confirm();
        assert!(confirm.body.contains("/tmp/report 1.csv"));
        assert!(matches!(
            confirm.action,
            crate::state::Action::OpenLocalFile(_)
        ));
        assert_eq!(
            ExternalFile::from_chat(&host, "~/report.csv")
                .unwrap()
                .path(),
            dirs::home_dir().unwrap().join("report.csv")
        );
        for path in [
            "file:///tmp/report.csv",
            "../a",
            "foo.md",
            "//server/file.txt",
            "/tmp/../a.txt",
            "/tmp/a//b.csv",
            "/tmp/.git/config",
            "/tmp/project/missing.md",
            "/tmp/a\nb.txt",
            "/tmp/a\u{202e}.txt",
            "https://host/test.csv",
            "~/https://host/a.csv",
            "/tmp/tool.app/",
            "/tmp/tool.COMMAND",
            "/tmp/file.desktop",
            "/tmp/report.pdf.lnk",
            "/tmp/demo:command.rtf",
            "/etc/passwd",
            "/tmp/project",
        ] {
            assert!(ExternalFile::from_chat(&host, path).is_none(), "{path}");
        }
        host.document = Some(("doc".into(), 1));
        assert!(ExternalFile::from_chat(&host, "/tmp/a.csv").is_none());
    }
}
