//! Worktree file operations from the explorer. Resolve the workspace again
//! when the command runs and never replace an existing destination.
mod trash;

use super::{Event, Worker};
use claudette::model::WorkspaceStatus;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub enum Op {
    Create(String),
    Rename { from: String, to: String },
    Trash(String),
    Restore { path: String, token: trash::Token },
    Reveal(String),
    CopyPath(String),
    OpenFolder(String),
}

#[derive(Clone, Debug)]
pub struct Request {
    pub ws: String,
    pub root: String,
    pub id: u64,
    pub op: Op,
    pub undo: bool,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub req: Request,
    pub result: Result<Done, String>,
}

#[derive(Debug, Clone)]
pub enum Done {
    Created,
    Renamed,
    Trashed(Option<trash::Token>),
    Restored,
    Path(String),
    Opened,
}

pub async fn run(w: &Worker, req: Request) {
    let check = req.clone();
    let result = super::with_db(w, move |db| {
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == check.ws && w.status == WorkspaceStatus::Active && !w.sleeping)
            .ok_or("Workspace no longer available")?;
        if ws.worktree_path.as_ref() != Some(&check.root) {
            return Err("Workspace path changed".into());
        }
        perform(Path::new(&check.root), &check.op)
    })
    .await;
    w.emitter.emit(Event::FileOp(Completion { req, result }));
}

/// Keep the final component intact. Renaming or trashing a symlink must
/// operate on the link itself and must never move its target.
fn resolve(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let path = Path::new(rel);
    if rel.is_empty()
        || rel.contains(['\0', '\\'])
        || rel
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == ".." || s.eq_ignore_ascii_case(".git"))
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Invalid workspace path".into());
    }
    #[cfg(windows)]
    if rel.contains(':') || rel.split('/').any(|s| s.ends_with(['.', ' '])) {
        return Err("Invalid Windows path".into());
    }
    let name = path.file_name().ok_or("Missing filename")?;
    let parent = root
        .join(path.parent().ok_or("Missing parent")?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !parent.starts_with(root)
        || parent
            .strip_prefix(root)
            .unwrap()
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err("Path escapes the workspace".into());
    }
    Ok(parent.join(name))
}

pub fn name_error(name: &str) -> Option<&'static str> {
    let name = name.trim();
    match name {
        "" => Some("files_name_required"),
        "." | ".." => Some("files_name_reserved"),
        _ if name.eq_ignore_ascii_case(".git") => Some("files_name_reserved"),
        _ if name.contains('\0') => Some("files_name_null_bytes"),
        _ if name.contains(['/', '\\']) => Some("files_name_separators"),
        _ => None,
    }
}

fn perform(root: &Path, op: &Op) -> Result<Done, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let at = |rel: &str| resolve(&root, rel);
    let existing = |rel: &str| -> Result<PathBuf, String> {
        let path = at(rel)?;
        fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        Ok(path)
    };
    match op {
        Op::Create(rel) => {
            fs::File::create_new(at(rel)?).map_err(|e| e.to_string())?;
            Ok(Done::Created)
        }
        Op::Rename { from, to } => {
            let source = existing(from)?;
            let target = at(to)?;
            if source.parent() != target.parent() {
                return Err("Rename must stay in the same directory".into());
            }
            rename_exclusive(&source, &target).map_err(|e| e.to_string())?;
            Ok(Done::Renamed)
        }
        Op::Trash(rel) => trash::send(&existing(rel)?).map(Done::Trashed),
        Op::Restore { path, token } => {
            let target = at(path)?;
            if fs::symlink_metadata(&target).is_ok() {
                return Err("Target already exists".into());
            }
            trash::restore(token, &target)?;
            Ok(Done::Restored)
        }
        Op::CopyPath(path) => Ok(Done::Path(
            claudette::path::strip_verbatim_prefix(&existing(path)?.to_string_lossy()).to_owned(),
        )),
        Op::OpenFolder(rel) => {
            let dir = existing(rel)?.canonicalize().map_err(|e| e.to_string())?;
            if !dir.is_dir() || !dir.starts_with(&root) {
                return Err("Not a workspace folder".into());
            }
            let dir = PathBuf::from(claudette::path::strip_verbatim_prefix(
                &dir.to_string_lossy(),
            ));
            open::that_detached(dir).map_err(|e| e.to_string())?;
            Ok(Done::Opened)
        }
        Op::Reveal(rel) => {
            let target = existing(rel)?;
            let target = PathBuf::from(claudette::path::strip_verbatim_prefix(
                &target.to_string_lossy(),
            ));
            reveal(&target)?;
            Ok(Done::Opened)
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let a = CString::new(source.as_os_str().as_bytes())?;
    let b = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: both paths are live NUL-terminated byte strings for the call.
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<u16>>()
        };
        // SAFETY: both UTF-16 buffers are terminated and live for the call.
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::MoveFileW(
                wide(source).as_ptr(),
                wide(target).as_ptr(),
            )
        } != 0
        {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }
    #[cfg(not(windows))]
    {
        if fs::symlink_metadata(target).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(source, target)
    }
}

fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = claudette::process::std_command("/usr/bin/open");
        cmd.arg("-R").arg(path);
        cmd
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut cmd = claudette::process::std_command("explorer.exe");
        cmd.arg("/select,").arg(path);
        cmd
    };
    #[cfg(any(target_os = "macos", windows))]
    {
        claudette::env::enriched_env().apply_std(&mut cmd);
        let result = cmd.output().map_err(|e| e.to_string())?;
        if cfg!(target_os = "macos") && !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr).into_owned());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    open::that_detached(path.parent().ok_or("Missing parent")?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn create_rename_and_existing_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        fs::create_dir(p.join("notes")).unwrap();
        perform(p, &Op::Create("notes/one.txt".into())).unwrap();
        fs::write(p.join("notes/one.txt"), "contents").unwrap();
        assert!(perform(p, &Op::Create("notes/one.txt".into())).is_err());
        perform(
            p,
            &Op::Rename {
                from: "notes/one.txt".into(),
                to: "notes/two.txt".into(),
            },
        )
        .unwrap();
        fs::write(p.join("notes/one.txt"), "keep").unwrap();
        assert!(
            perform(
                p,
                &Op::Rename {
                    from: "notes/two.txt".into(),
                    to: "notes/one.txt".into()
                }
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(p.join("notes/one.txt")).unwrap(), "keep");
        assert_eq!(
            fs::read_to_string(p.join("notes/two.txt")).unwrap(),
            "contents"
        );
        for text in ["", ".", "..", "/root", "a/b", "a\\b", ".git", "a\0b"] {
            assert!(name_error(text).is_some());
        }
        for path in [
            "../out",
            "/outside",
            "./",
            "notes/.",
            "notes/..",
            ".git/HEAD",
            r"..\out",
        ] {
            assert!(resolve(p, path).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn rename_moves_only_the_symlink_and_parent_escape_is_blocked() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let p = tmp.path();
        fs::write(p.join("keep"), "file").unwrap();
        std::os::unix::fs::symlink("keep", p.join("link")).unwrap();
        std::os::unix::fs::symlink(other.path(), p.join("external")).unwrap();
        perform(
            p,
            &Op::Rename {
                from: "link".into(),
                to: "moved".into(),
            },
        )
        .unwrap();
        assert!(p.join("moved").is_symlink());
        assert!(p.join("keep").is_file());
        assert!(perform(p, &Op::Create("external/new".into())).is_err());
        assert!(!other.path().join("new").exists());
    }
}
