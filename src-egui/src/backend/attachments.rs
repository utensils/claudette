//! User-initiated operations on persisted chat files. Only a reference
//! crosses the frame boundary. Never let a suggested filename choose an
//! external application, an export path, or executable content in HTML.
pub mod input;
#[cfg(claudette_image_bridge)]
pub mod paste;
use super::{ToastKind, Worker};
#[cfg(not(all(target_os = "macos", claudette_image_bridge)))]
use claudette::process::std_command;
use claudette::{
    db::Database,
    model::{Attachment, AttachmentMeta},
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Save,
    Copy,
    Browser,
    Open,
    /// The system share sheet (macOS).
    Share,
}

#[derive(Debug, Clone)]
pub enum Source {
    Saved(AttachmentMeta),
    Draft {
        key: uuid::Uuid,
        name: String,
        mime: String,
        bytes: std::sync::Arc<Vec<u8>>,
    },
}

impl Source {
    pub fn draft(a: &super::ComposerAttachment) -> Self {
        Self::Draft {
            key: a.preview_id,
            name: a.filename.clone(),
            mime: a.media_type.clone(),
            bytes: a.data.clone(),
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Self::Saved(a) => &a.filename,
            Self::Draft { name, .. } => name,
        }
    }
    pub fn mime(&self) -> &str {
        let media = match self {
            Self::Saved(a) => &a.media_type,
            Self::Draft { mime, .. } => mime,
        };
        media.split(';').next().unwrap_or("").trim()
    }
    fn resolve(self, path: &Path) -> Result<Attachment, String> {
        match self {
            Self::Saved(meta) => read(path, &meta),
            Self::Draft {
                key,
                name,
                mime,
                bytes,
            } => Ok(Attachment {
                id: key.to_string(),
                message_id: String::new(),
                filename: name,
                media_type: mime,
                width: None,
                height: None,
                size_bytes: bytes.len() as i64,
                data: std::sync::Arc::unwrap_or_clone(bytes),
                created_at: String::new(),
                origin: Default::default(),
                tool_use_id: None,
            }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    pub file: Source,
    pub op: Operation,
}

pub fn read(db: &Path, meta: &AttachmentMeta) -> Result<Attachment, String> {
    Database::open(db)
        .and_then(|db| db.get_attachment(&meta.id))
        .map_err(|e| e.to_string())?
        .filter(|a| AttachmentMeta::from(a) == *meta)
        .ok_or_else(|| "Attachment is no longer available".into())
}

pub async fn act(w: &Worker, req: Request) {
    let path = w.db_path.clone();
    let op = req.op;
    let emitter = w.emitter.clone();
    let result = super::blocking(move || {
        let file = req.file.resolve(&path)?;
        match op {
            Operation::Save => {
                if let Some(p) = super::save_dialog::destination(&suggestion(&file.filename))? {
                    fs::write(p, file.data).map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            Operation::Copy => copy(&file),
            Operation::Share => {
                emitter.emit(super::Event::ShareFile(stage_named(&file)?));
                Ok(())
            }
            Operation::Open | Operation::Browser => {
                let path = stage(&file, op == Operation::Browser)?;
                open::that_detached(path).map_err(|e| e.to_string())
            }
        }
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    match result {
        Err(e) => w.emitter.toast(ToastKind::Error, e),
        Ok(()) if op == Operation::Copy => w
            .emitter
            .toast(ToastKind::Success, crate::i18n::t("chat", "message_copied")),
        _ => {}
    }
}

fn suggestion(name: &str) -> String {
    let s: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !":*?\"<>|".contains(*c))
        .take(160)
        .collect();
    let name = s.trim_matches(['.', ' ']);
    if name.is_empty() || name.starts_with('-') {
        "attachment".to_string()
    } else {
        name.to_owned()
    }
}

static EXPORTS: OnceLock<Result<PathBuf, String>> = OnceLock::new();

fn private_dir() -> Result<PathBuf, String> {
    let p = std::env::temp_dir().join(format!("claudette-chat-{}", uuid::Uuid::new_v4()));
    let dir = fs::DirBuilder::new();
    #[cfg(unix)]
    let dir = {
        let mut dir = dir;
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        dir
    };
    dir.create(&p).map_err(|e| e.to_string())?;
    Ok(p)
}

pub(super) fn clear_exports() {
    if let Some(Ok(p)) = EXPORTS.get() {
        let _ = fs::remove_dir_all(p);
    }
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "application/pdf" => "pdf",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "text/csv" => "csv",
        "text/markdown" => "md",
        "application/json" => "json",
        _ => "txt",
    }
}
fn stage(file: &Attachment, browser: bool) -> Result<PathBuf, String> {
    let dir = EXPORTS
        .get_or_init(private_dir)
        .as_ref()
        .map_err(Clone::clone)?;
    write_export(dir, file, browser)
}
/// A private copy under the attachment's own name, which the share sheet
/// passes on to the recipient.
fn stage_named(file: &Attachment) -> Result<PathBuf, String> {
    let dir = EXPORTS
        .get_or_init(private_dir)
        .as_ref()
        .map_err(Clone::clone)?
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(suggestion(&file.filename));
    fs::write(&path, &file.data).map_err(|e| e.to_string())?;
    Ok(path)
}
fn write_export(dir: &Path, file: &Attachment, browser: bool) -> Result<PathBuf, String> {
    let mime = file.media_type.split(';').next().unwrap_or("").trim();
    let ext = extension(mime);
    if browser && (!mime.starts_with("image/") || (ext == "txt" && mime != "image/svg+xml")) {
        return Err("Unsupported image type".into());
    }
    let name = suggestion(&file.filename);
    let stem = Path::new(&name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let path = dir.join(format!(
        "{}-{}.{}",
        stem.chars().take(40).collect::<String>(),
        uuid::Uuid::new_v4(),
        if browser { "html" } else { ext }
    ));
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = opts
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    if browser{
        write!(out,r#"<!doctype html><meta charset=utf-8><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'"><title>Claudette</title><style>body{{margin:0;display:grid;place-items:center;min-height:100vh;background:#222}}img{{max-width:100%;max-height:100vh}}</style><img alt="Attachment" src="data:{mime};base64,{}">"#,claudette::base64_encode(&file.data))
    }else{out.write_all(&file.data)}.map_err(|e|e.to_string())?;
    Ok(path)
}

#[cfg(all(target_os = "macos", claudette_image_bridge))]
fn copy(file: &Attachment) -> Result<(), String> {
    unsafe extern "C" {
        fn claudette_copy_attachment(bytes: *const u8, count: usize, image: bool) -> bool;
    }
    let image = file.media_type.starts_with("image/") && extension(&file.media_type) != "txt";
    let path;
    let bytes = if image {
        file.data.as_slice()
    } else {
        path = stage(file, false)?;
        path.as_os_str().as_encoded_bytes()
    };
    // SAFETY: The bridge makes its own synchronous copy before returning.
    if unsafe { claudette_copy_attachment(bytes.as_ptr(), bytes.len(), image) } {
        Ok(())
    } else {
        Err("Could not copy attachment".into())
    }
}

#[cfg(all(target_os = "macos", not(claudette_image_bridge)))]
fn copy(file: &Attachment) -> Result<(), String> {
    let path = stage(file, false)?;
    std_command("osascript")
        .args([
            "-e",
            "on run argv\nset the clipboard to (POSIX file (item 1 of argv))\nend run",
        ])
        .arg(path)
        .status()
        .map_err(|e| e.to_string())?
        .success()
        .then_some(())
        .ok_or_else(|| "Could not copy attachment".into())
}

#[cfg(windows)]
fn copy(file: &Attachment) -> Result<(), String> {
    let path = stage(file, false)?;
    let script = if file.media_type.starts_with("image/") {
        "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $i = [Drawing.Image]::FromFile($env:CLAUDETTE_FILE); [Windows.Forms.Clipboard]::SetImage($i); $i.Dispose()"
    } else {
        "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Collections.Specialized.StringCollection; [void]$f.Add($env:CLAUDETTE_FILE); [Windows.Forms.Clipboard]::SetFileDropList($f)"
    };
    std_command("powershell")
        .env("CLAUDETTE_FILE", path)
        .args(["-NoProfile", "-STA", "-Command", script])
        .status()
        .map_err(|e| e.to_string())?
        .success()
        .then_some(())
        .ok_or_else(|| "Could not copy attachment".into())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn copy(file: &Attachment) -> Result<(), String> {
    use std::process::Stdio;
    let uri;
    let (mime, data) =
        if file.media_type.starts_with("image/") && extension(&file.media_type) != "txt" {
            (file.media_type.as_str(), file.data.as_slice())
        } else {
            let path = stage(file, false)?;
            let path = path.to_str().ok_or("Invalid path")?;
            const ENC: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
                .add(b' ')
                .add(b'#')
                .add(b'?')
                .add(b'%');
            uri = format!(
                "file://{}\r\n",
                percent_encoding::utf8_percent_encode(path, ENC)
            );
            ("text/uri-list", uri.as_bytes())
        };
    for (tool, args) in [
        ("wl-copy", &["--type", mime][..]),
        ("xclip", &["-selection", "clipboard", "-t", mime, "-i"][..]),
    ] {
        if let Ok(mut child) = std_command(tool).args(args).stdin(Stdio::piped()).spawn() {
            let result = child
                .stdin
                .take()
                .ok_or("Missing clipboard pipe")?
                .write_all(data);
            if child.wait().is_ok_and(|s| s.success()) && result.is_ok() {
                return Ok(());
            }
        }
    }
    Err("Could not copy attachment using wl-copy or xclip".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file() -> Attachment {
        Attachment {
            id: "1".into(),
            message_id: "m".into(),
            filename: "../../test\"><script>alert().command".into(),
            media_type: "image/png".into(),
            data: b"xyz".to_vec(),
            width: None,
            height: None,
            size_bytes: 3,
            created_at: String::new(),
            origin: Default::default(),
            tool_use_id: None,
        }
    }

    #[test]
    fn export_uses_the_media_type_and_a_unique_path_in_the_private_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut f = file();
        let path = write_export(dir.path(), &f, false).unwrap();
        assert_eq!(path.parent(), Some(dir.path()));
        assert_eq!(path.extension().unwrap(), "png");
        assert_eq!(fs::read(&path).unwrap(), f.data);
        assert_ne!(write_export(dir.path(), &f, false).unwrap(), path);
        f.media_type = "application/x-sh".into();
        assert_eq!(
            write_export(dir.path(), &f, false)
                .unwrap()
                .extension()
                .unwrap(),
            "txt"
        );
        assert_eq!(suggestion(r"C:\tmp\file.pdf"), "file.pdf");
        assert_eq!(suggestion("-e"), "attachment");
        assert_eq!(suggestion(".."), "attachment");
    }

    #[test]
    fn browser_only_embeds_whitelisted_image_data() {
        let dir = tempfile::tempdir().unwrap();
        let mut f = file();
        let data = fs::read_to_string(write_export(dir.path(), &f, true).unwrap()).unwrap();
        assert!(!data.contains("<script>"));
        assert!(data.contains("data:image/png;base64,eHl6"));
        assert!(data.contains("default-src 'none'"));
        f.media_type = r#"image/png"><script>"#.into();
        assert!(write_export(dir.path(), &f, true).is_err());
    }
}
