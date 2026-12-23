//! Native recycle bin. Undo identifies the exact item, including when
//! two files with the same name were trashed in rapid succession.
use std::path::Path;

#[cfg(target_os = "macos")]
use {
    super::rename_exclusive,
    std::{fs, io, os::unix::fs::MetadataExt, path::PathBuf},
};

#[cfg(target_os = "macos")]
#[derive(Debug, Clone)]
pub struct Token {
    path: PathBuf,
    device: u64,
    inode: u64,
}

#[cfg(target_os = "macos")]
fn identify(path: PathBuf) -> Option<Token> {
    let m = path.symlink_metadata().ok()?;
    Some(Token {
        path,
        device: m.dev(),
        inode: m.ino(),
    })
}

#[cfg(target_os = "macos")]
pub fn send(path: &Path) -> Result<Option<Token>, String> {
    let bin = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is unset")?).join(".Trash");
    fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    if bin
        .symlink_metadata()
        .map_err(|e| e.to_string())?
        .is_symlink()
    {
        return Err("Trash cannot be a symlink".into());
    }
    match move_into(path, &bin) {
        Ok(token) => Ok(token),
        // Let Finder's file manager choose the appropriate volume Trash.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            use objc2_foundation::{NSFileManager, NSURL};
            let url = NSURL::from_file_path(path).ok_or("Invalid file URL")?;
            let mut result = None;
            NSFileManager::defaultManager()
                .trashItemAtURL_resultingItemURL_error(&url, Some(&mut result))
                .map_err(|e| e.to_string())?;
            Ok(result.and_then(|url| url.to_file_path()).and_then(identify))
        }
        Err(e) => Err(format!("Move to Trash failed: {e}")),
    }
}

#[cfg(target_os = "macos")]
fn move_into(path: &Path, bin: &Path) -> io::Result<Option<Token>> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    for i in 0..10000 {
        let target = if i == 0 {
            bin.join(name)
        } else {
            let mut name = path.file_stem().unwrap_or(name).to_owned();
            name.push(format!(" {i}"));
            if let Some(ext) = path.extension() {
                name.push(".");
                name.push(ext);
            }
            bin.join(name)
        };
        match rename_exclusive(path, &target) {
            Ok(()) => return Ok(identify(target)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(target_os = "macos")]
pub fn restore(token: &Token, target: &Path) -> Result<(), String> {
    let m = token.path.symlink_metadata().map_err(|e| e.to_string())?;
    if m.dev() != token.device || m.ino() != token.inode {
        return Err("The item in Trash has changed".into());
    }
    rename_exclusive(&token.path, target).map_err(|e| format!("Restore failed: {e}"))
}

#[cfg(not(target_os = "macos"))]
#[derive(Debug, Clone)]
pub struct Token(std::ffi::OsString);

#[cfg(not(target_os = "macos"))]
fn normalize_trash_path(path: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(claudette::path::strip_verbatim_prefix(
        &path.to_string_lossy(),
    ))
}

#[cfg(not(target_os = "macos"))]
pub fn send(path: &Path) -> Result<Option<Token>, String> {
    let want = normalize_trash_path(path);
    let before = ::trash::os_limited::list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|i| normalize_trash_path(&i.original_path()) == want)
        .map(|i| i.id)
        .collect::<std::collections::HashSet<_>>();
    ::trash::delete(&want).map_err(|e| e.to_string())?;
    let Some(items) = ::trash::os_limited::list().ok() else {
        return Ok(None);
    };
    let mut matching = items
        .into_iter()
        .filter(|i| normalize_trash_path(&i.original_path()) == want && !before.contains(&i.id));
    let first = matching.next();
    Ok(first
        .filter(|_| matching.next().is_none())
        .map(|i| Token(i.id)))
}

#[cfg(not(target_os = "macos"))]
pub fn restore(token: &Token, target: &Path) -> Result<(), String> {
    let want = normalize_trash_path(target);
    let item = ::trash::os_limited::list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|item| item.id == token.0 && normalize_trash_path(&item.original_path()) == want)
        .ok_or("Original item was not found in Trash")?;
    ::trash::os_limited::restore_all([item]).map_err(|e| e.to_string())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn trash_names_do_not_collide_and_restore_never_replaces_a_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let path = tmp.path().join("note.md");
        fs::write(&path, "first").unwrap();
        let first = move_into(&path, &bin).unwrap().unwrap();
        fs::write(&path, "second").unwrap();
        let second = move_into(&path, &bin).unwrap().unwrap();
        assert_ne!(first.path, second.path);
        restore(&second, &path).unwrap();
        assert!(restore(&first, &path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert_eq!(fs::read_to_string(&first.path).unwrap(), "first");
        fs::rename(&first.path, bin.join("swapped")).unwrap();
        fs::write(&first.path, "unrelated").unwrap();
        assert!(restore(&first, &tmp.path().join("other.md")).is_err());
    }
}
