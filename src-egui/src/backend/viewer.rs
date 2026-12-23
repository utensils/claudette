//! The file viewer's reads and writes. Only the explicit
//! read-only agent route below accepts absolute paths.
use crate::ui::{blocks::loader::Picture, pictures};
use std::{
    path::{Component, Path},
    sync::Arc,
};

pub const EDIT_BYTES: usize = 5 * 1024 * 1024;
pub const TEXT_BYTES: usize = 10 * 1024 * 1024;
const IMAGE_BYTES: usize = 25 * 1024 * 1024;

#[derive(Debug, Clone)]
pub enum Content {
    Source {
        text: String,
        symlink: bool,
    },
    Image {
        image: Picture,
        bytes: u64,
        hash: u64,
    },
    Unchanged,
    Large(Arc<LargeText>),
}

/// Index on the worker, keeping a single UTF-8 string. Rendering should
/// cost only the number of visible rows, even for a minified 10 MB file.
#[derive(Debug, PartialEq, Eq)]
pub struct LargeText {
    pub text: String,
    pub size: u64,
    pub truncated: bool,
    pub rows: Vec<u32>,
    pub agent: Option<claudette::agent_files::AgentFileKind>,
    /// Outside the workspace, reached through a language server.
    pub library: bool,
    pub hash: u64,
}

/// Files outside of any workspace that the user went to from code, by Go to
/// Definition. They can be read while the app runs, never written.
static LIBRARY: std::sync::Mutex<std::collections::BTreeSet<std::path::PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

pub fn allow_library(path: &str) {
    let mut all = LIBRARY.lock().unwrap_or_else(|e| e.into_inner());
    all.insert(path.into());
}

fn is_library(path: &Path) -> bool {
    LIBRARY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(path)
}

async fn library(path: &Path) -> Result<Content, String> {
    let read = claudette::file_expand::read_authorized_file(path, TEXT_BYTES)
        .await
        .ok_or("File not found")?;
    let text = read
        .content
        .filter(|_| !read.is_binary)
        .ok_or_else(|| crate::i18n::t("chat", "file_preview_not_available").to_string())?;
    let mut preview = LargeText::new(text, read.size_bytes, read.truncated);
    preview.library = true;
    Ok(Content::Large(Arc::new(preview)))
}

impl LargeText {
    pub fn new(text: String, size: u64, truncated: bool) -> Self {
        let mut rows = vec![0];
        rows.extend(
            text.match_indices('\n')
                .map(|(offset, _)| (offset + 1) as u32),
        );
        Self {
            hash: crate::editor::fingerprint(text.as_bytes()),
            text,
            size,
            truncated,
            rows,
            agent: None,
            library: false,
        }
    }

    pub fn row(&self, i: usize) -> &str {
        let start = self.rows[i] as usize;
        let end = self
            .rows
            .get(i + 1)
            .map_or(self.text.len(), |n| *n as usize);
        let line = self.text[start..end]
            .strip_suffix('\n')
            .unwrap_or(&self.text[start..end]);
        line.strip_suffix('\r').unwrap_or(line)
    }
}

pub fn format_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1048576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1048576.0),
    }
}

struct Read {
    raw: Vec<u8>,
    size: u64,
    truncated: bool,
    symlink: bool,
}

/// The path is fine but nothing is there: opens as an empty file.
pub const MISSING: &str = "WORKSPACE_FILE_NOT_FOUND";

async fn bytes(root: &Path, path: &str, limit: usize) -> Result<Read, String> {
    use tokio::fs;
    let rel = Path::new(path);
    if path.is_empty()
        || rel
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err("Path escapes the workspace".into());
    }
    let joined = root.join(rel);
    let meta = fs::symlink_metadata(&joined)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => MISSING.to_string(),
            _ => e.to_string(),
        })?;
    let symlink = meta.is_symlink();
    if !(meta.is_file() || symlink && fs::metadata(&joined).await.is_ok_and(|m| m.is_file())) {
        return Err("Not a regular file".into());
    }
    let read = claudette::file_expand::read_worktree_file_bytes(root, path, limit)
        .await
        .ok_or("File not readable or path escapes workspace")?;
    Ok(Read {
        raw: read.bytes,
        size: read.size_bytes,
        truncated: read.truncated,
        symlink,
    })
}

fn gone(e: String) -> String {
    if e == MISSING {
        "File not found".into()
    } else {
        e
    }
}

fn utf8(mut raw: Vec<u8>, truncated: bool) -> Result<String, String> {
    if raw.iter().take(8192).any(|b| *b == 0) {
        return Err("Binary file".into());
    }
    if truncated
        && let Err(e) = std::str::from_utf8(&raw)
        && e.error_len().is_none()
    {
        raw.truncate(e.valid_up_to());
    }
    String::from_utf8(raw).map_err(|_| "File is not valid UTF-8".into())
}

/// As much of a file as a preview shows, and its size when that is not all.
pub async fn start_of(root: &Path, path: &str) -> Result<(String, Option<u64>), String> {
    let read = bytes(root, path, TEXT_BYTES).await.map_err(gone)?;
    let cut = read.truncated.then_some(read.size);
    Ok((utf8(read.raw, read.truncated)?, cut))
}

pub async fn full_text(root: &Path, path: &str) -> Result<String, String> {
    let read = bytes(root, path, TEXT_BYTES).await.map_err(gone)?;
    if read.truncated {
        return Err(format!(
            "File is too large to preview ({})",
            format_bytes(read.size)
        ));
    }
    utf8(read.raw, false)
}

/// Match commands/agent_files.rs. Never send a candidate to the ordinary
/// worktree reader, the clipboard reader, the watcher or the save path.
async fn agent(path: &Path) -> Result<Content, String> {
    use claudette::agent_files::{classify_agent_file, looks_like_agent_file};
    if !looks_like_agent_file(path) {
        return Err("Path escapes the workspace".into());
    }
    let p = path.to_owned();
    let (canonical, kind) = tokio::task::spawn_blocking(move || classify_agent_file(&p))
        .await
        .map_err(|e| e.to_string())??;
    let read = claudette::file_expand::read_authorized_file(&canonical, TEXT_BYTES)
        .await
        .ok_or("Failed to read agent file")?;
    let text = read
        .content
        .filter(|_| !read.is_binary)
        .ok_or_else(|| crate::i18n::t("chat", "file_preview_not_available").to_string())?;
    tokio::task::spawn_blocking(move || {
        let mut preview = LargeText::new(text, read.size_bytes, read.truncated);
        preview.agent = Some(kind);
        Content::Large(Arc::new(preview))
    })
    .await
    .map_err(|e| e.to_string())
}

pub async fn load(
    ctx: &egui::Context,
    root: &Path,
    path: &str,
    known: Option<(u64, u64)>,
) -> Result<Content, String> {
    if Path::new(path).is_absolute() {
        if is_library(Path::new(path)) {
            return library(Path::new(path)).await;
        }
        return agent(Path::new(path)).await;
    }
    if pictures::is_image(path) {
        let Read {
            raw,
            size,
            truncated,
            ..
        } = bytes(root, path, IMAGE_BYTES).await.map_err(gone)?;
        if truncated {
            return Err(crate::i18n::tf(
                "chat",
                "file_image_truncated",
                &[("size", &format_bytes(size))],
            ));
        }
        let hash = crate::editor::fingerprint(&raw);
        if known == Some((hash, size)) {
            return Ok(Content::Unchanged);
        }
        let ctx = ctx.clone();
        let path = path.to_owned();
        let image = tokio::task::spawn_blocking(move || {
            pictures::upload(&ctx, format!("file:{path}"), &path, &raw)
        })
        .await
        .map_err(|e| e.to_string())??;
        return Ok(Content::Image {
            image,
            bytes: size,
            hash,
        });
    }
    let Read {
        raw,
        size,
        truncated,
        symlink,
    } = bytes(root, path, TEXT_BYTES).await?;
    let text = utf8(raw, truncated).map_err(|e| {
        if e == "Binary file" {
            crate::i18n::t("chat", "file_preview_not_available").to_owned()
        } else {
            e
        }
    })?;
    if size > EDIT_BYTES as u64 || text.len() > EDIT_BYTES || truncated {
        if let Some((hash, len)) = known
            && len == size
            && hash == crate::editor::fingerprint(text.as_bytes())
        {
            return Ok(Content::Unchanged);
        }
        let content = tokio::task::spawn_blocking(move || LargeText::new(text, size, truncated))
            .await
            .map_err(|e| e.to_string())?;
        Ok(Content::Large(Arc::new(content)))
    } else {
        Ok(Content::Source { text, symlink })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn editor_and_viewer_caps_are_independent_and_cannot_produce_a_partial_copy() {
        let root = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let path = root.path().join("large.txt");
        std::fs::write(&path, vec![b'a'; EDIT_BYTES]).unwrap();
        assert!(matches!(
            load(&ctx, root.path(), "large.txt", None).await.unwrap(),
            Content::Source { .. }
        ));
        let mut text = vec![b'a'; TEXT_BYTES - 1];
        text.extend_from_slice("∆".as_bytes());
        std::fs::write(path, text).unwrap();
        let Content::Large(text) = load(&ctx, root.path(), "large.txt", None).await.unwrap() else {
            panic!()
        };
        assert!(text.truncated);
        assert_eq!(text.text.len(), TEXT_BYTES - 1);
        assert_eq!(text.size, TEXT_BYTES as u64 + 2);
        assert_eq!(text.row(0).len(), TEXT_BYTES - 1);
        assert!(full_text(root.path(), "large.txt").await.is_err());
        let (start, cut) = start_of(root.path(), "large.txt").await.unwrap();
        assert_eq!((start.len(), cut), (TEXT_BYTES - 1, Some(text.size)));
        assert_eq!(format_bytes(text.size), "10.0 MB");
    }

    #[test]
    fn preview_rows_are_utf8_safe_at_both_kinds_of_break() {
        let text = format!("{}語\r\n\nok", "Ω".repeat(2048));
        let large = LargeText::new(text, 0, false);
        assert_eq!(large.row(0), format!("{}語", "Ω".repeat(2048)));
        assert_eq!(large.row(1), "");
        assert_eq!(large.row(2), "ok");
        assert_eq!(format_bytes(2048), "2.0 KB");
    }
}
