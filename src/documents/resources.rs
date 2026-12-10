//! Publish-time resources for file-backed blocks (rich blocks D11, #1220).
//!
//! On every agent and CLI content write (create, edit, replace, CLI
//! publish), each *valid* `cd-code`, `cd-compare`, `cd-annotate` and
//! `cd-table` with a path `source` has its file read from the write's
//! workspace and stored with the version as a [`BlockResources`] sidecar
//! (see [`super::blob`]). The doc scheme injects it into the served page, so
//! a document never reads the workspace after publish. A restore copies the
//! restored version's sidecar instead of resolving again.
//!
//! Reads:
//! - only inside the workspace's worktree: the path must pass
//!   [`blocks::path_problem`] (the Rust copy of `sourcePath.ts`: no URL,
//!   absolute path, `~` or `..`), and the file's canonical path must stay
//!   under the worktree's canonical path, so a symlink cannot lead out;
//! - only regular files, checked on the open handle of the canonical path
//!   (opened non-blocking on unix), so the file checked is the file read
//!   and a FIFO cannot hang the write;
//! - never a `.env*` file ([`secrets::is_env_file_name`], by the name the
//!   block wrote and by the name the link resolves to) or anything inside
//!   `.git`;
//! - code through [`crate::code_excerpt`], from git objects at the block's
//!   commit, or at HEAD when it pins none (the commit used is recorded).
//!
//! Every resolved text passes the secret detector before anything is
//! stored; a hit refuses the write ([`DocumentError::SecretInResource`],
//! code `secret_detected`). Images are not scanned, but their bytes must
//! start with the signature their extension names, so a text file renamed
//! `.png` is not stored.
//!
//! Anything that cannot be stored (no workspace, missing, refused, over a
//! cap) is a `resource_unavailable` warning, never an error, and the block
//! draws "not available in this document". Warning text names the block,
//! its line and the path as the block wrote it; never file contents or a
//! path outside the workspace.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;

use base64::Engine as _;
use serde_json::Value;

use super::block_resources::{BlockResources, PinnedExcerpt, ResourceExcerpt, ResourceFile};
use super::blocks::{self, Block, BlockKind, Extraction};
use super::checks::{Warnings, Workspace};
use super::error::DocumentError;
use crate::code_excerpt::{self, CodeExcerptError, CodeExcerptRequest};
use crate::model::{DocumentWarning, WarningCode};
use crate::secrets::{self, EnvValues, SecretFinding};

/// Largest text file (a `cd-table` source, a text `cd-compare` side) stored.
pub const MAX_TEXT_FILE_BYTES: u64 = 256 * 1024;
/// Largest image file (`cd-compare`, `cd-annotate`) stored, before base64.
pub const MAX_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
/// Distinct files and excerpts stored per version. Each excerpt costs a few
/// git processes, so this also bounds the time a publish takes.
pub const MAX_ITEMS: usize = 32;
/// Most bytes of resources (as stored JSON) per version.
pub const MAX_VERSION_BYTES: usize = 8 * 1024 * 1024;

/// What publishing found for a version's file-backed blocks.
#[derive(Debug, Default)]
pub struct Resolved {
    /// `None` when nothing was stored (no file-backed block, or none could
    /// be read): the version gets no sidecar.
    pub resources: Option<BlockResources>,
    /// `resource_unavailable` warnings, sorted and capped like the other
    /// publish checks.
    pub warnings: Vec<DocumentWarning>,
}

/// One thing a block reads, keyed exactly as the kit's document host looks
/// it up (`documentHost.ts`): the trimmed path as written, and for code the
/// commit, range and diff base as written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Want {
    Text(String),
    Image(String),
    Excerpt {
        path: String,
        commit: Option<String>,
        from: u32,
        to: u32,
        diff_from: Option<String>,
    },
}

impl Want {
    fn path(&self) -> &str {
        match self {
            Want::Text(p) | Want::Image(p) => p,
            Want::Excerpt { path, .. } => path,
        }
    }
}

/// What reading one [`Want`] gave.
enum Fetched {
    Text(ResourceFile),
    Image(String),
    Excerpt(PinnedExcerpt),
}

/// The file-backed reads of one valid block.
fn wants(block: &Block) -> Vec<Want> {
    let Some(json) = block.json.as_ref().filter(|_| block.is_valid()) else {
        return Vec::new();
    };
    let path = |key: &str| -> Option<String> {
        json.get(key)
            .and_then(Value::as_str)
            .map(|s| blocks::js_trim(s).to_string())
    };
    let file = |p: String| {
        if blocks::is_image_path(&p) {
            Want::Image(p)
        } else {
            Want::Text(p)
        }
    };
    match block.kind {
        BlockKind::Code => {
            let lines = json.get("lines").and_then(Value::as_array);
            let n = |i: usize| -> Option<u32> {
                let v = lines?.get(i)?.as_f64()?;
                (v >= 1.0 && v <= f64::from(u32::MAX)).then_some(v as u32)
            };
            let (Some(p), Some(from), Some(to)) = (path("path"), n(0), n(1)) else {
                return Vec::new();
            };
            let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
            vec![Want::Excerpt {
                path: p,
                commit: text(json.get("commit")),
                from,
                to,
                diff_from: text(json.get("diff").and_then(|d| d.get("from"))),
            }]
        }
        BlockKind::Compare => ["before", "after"]
            .iter()
            .filter_map(|k| path(k))
            .map(file)
            .collect(),
        BlockKind::Annotate => path("image").map(Want::Image).into_iter().collect(),
        // A string source is a file; an object source is only a citation.
        BlockKind::Table => path("source").map(Want::Text).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Why a path is never read, before touching the disk: the workspace path
/// rules, a `.env*` file, or anything inside `.git`.
pub(crate) fn refused_path(path: &str) -> Option<String> {
    if let Some(problem) = blocks::path_problem(path) {
        return Some(problem.to_string());
    }
    refused_segments(path.replace('\\', "/").split('/'))
}

fn refused_segments<'s>(mut segments: impl Iterator<Item = &'s str>) -> Option<String> {
    let segments: Vec<&str> = segments.by_ref().filter(|s| !s.is_empty()).collect();
    if segments.iter().any(|s| s.eq_ignore_ascii_case(".git")) {
        return Some("is inside .git, which documents never store".into());
    }
    if segments
        .last()
        .is_some_and(|name| secrets::is_env_file_name(name))
    {
        return Some("is a .env file, which documents never store".into());
    }
    None
}

/// Resolve every file-backed block of `extraction` against `workspace`.
/// Errors only for a secret in a resolved file (nothing may be stored) or
/// when no runtime could be started to read code.
pub fn resolve(extraction: &Extraction, workspace: &Workspace) -> Result<Resolved, DocumentError> {
    let requests: Vec<(&Block, Want)> = extraction
        .blocks
        .iter()
        .flat_map(|b| wants(b).into_iter().map(move |w| (b, w)))
        .collect();
    if requests.is_empty() {
        return Ok(Resolved::default());
    }
    let mut warnings = Warnings::default();
    let root = match workspace {
        Workspace::Root(root) => root,
        Workspace::None | Workspace::Missing => {
            let why = if *workspace == Workspace::None {
                "this write has no workspace to read it from"
            } else {
                "this write's workspace has no worktree on disk"
            };
            for (block, want) in &requests {
                warn(&mut warnings, block, want.path(), why);
            }
            return Ok(Resolved {
                resources: None,
                warnings: warnings.finish(),
            });
        }
    };

    // Distinct wants in document order, each with its outcome.
    let mut outcome: HashMap<Want, Result<(), String>> = HashMap::new();
    let mut to_fetch: Vec<Want> = Vec::new();
    for (_, want) in &requests {
        if outcome.contains_key(want) {
            continue;
        }
        let early = if let Some(why) = refused_path(want.path()) {
            Err(why)
        } else if to_fetch.len() >= MAX_ITEMS {
            Err(format!(
                "is past the limit of {MAX_ITEMS} files and excerpts per version"
            ))
        } else {
            to_fetch.push(want.clone());
            Ok(())
        };
        outcome.insert(want.clone(), early);
    }

    let fetched = block_on(fetch_all(root, &to_fetch))?;
    let env = EnvValues::load(root);
    let mut resources = BlockResources::default();
    let mut stored_bytes = 0usize;
    let mut stored_any = false;
    for (want, result) in to_fetch.iter().zip(fetched) {
        let result = match result {
            Err(why) => Err(why),
            Ok(item) => {
                if let Some(finding) = secret_in(&item, &env) {
                    let block = requests
                        .iter()
                        .find(|(_, w)| w == want)
                        .map(|(b, _)| *b)
                        .expect("every fetched want comes from a request");
                    return Err(DocumentError::SecretInResource {
                        finding,
                        tag: block.kind.tag(),
                        block_line: block.line,
                        path: want.path().to_string(),
                    });
                }
                let size = stored_size(&item);
                if stored_bytes + size > MAX_VERSION_BYTES {
                    Err(format!(
                        "would take this version past {} MiB of stored files",
                        MAX_VERSION_BYTES / (1024 * 1024)
                    ))
                } else {
                    stored_bytes += size;
                    stored_any = true;
                    store(&mut resources, want, item);
                    Ok(())
                }
            }
        };
        outcome.insert(want.clone(), result);
    }
    for (block, want) in &requests {
        if let Some(Err(why)) = outcome.get(want) {
            warn(&mut warnings, block, want.path(), why);
        }
    }
    Ok(Resolved {
        resources: stored_any.then_some(resources),
        warnings: warnings.finish(),
    })
}

fn warn(out: &mut Warnings, block: &Block, path: &str, why: &str) {
    out.push(
        WarningCode::ResourceUnavailable,
        block.offset,
        format!(
            "<{}> on line {} reads {path}, which {why}, so it was not stored with this version \
             and the block shows \"not available in this document\".",
            block.kind.tag(),
            block.line
        ),
    );
}

fn store(resources: &mut BlockResources, want: &Want, item: Fetched) {
    match (want, item) {
        (Want::Text(p), Fetched::Text(f)) => {
            resources.files.insert(p.clone(), f);
        }
        (Want::Image(p), Fetched::Image(url)) => {
            resources.images.insert(p.clone(), url);
        }
        (
            Want::Excerpt {
                path,
                commit,
                from,
                to,
                diff_from,
            },
            Fetched::Excerpt(excerpt),
        ) => resources.excerpts.push(ResourceExcerpt {
            path: path.clone(),
            commit: commit.clone(),
            from: *from,
            to: *to,
            diff_from: diff_from.clone(),
            excerpt,
        }),
        _ => unreachable!("fetch returns the kind it was asked for"),
    }
}

fn stored_size(item: &Fetched) -> usize {
    let json = match item {
        Fetched::Text(f) => serde_json::to_string(f),
        Fetched::Image(url) => serde_json::to_string(url),
        Fetched::Excerpt(e) => serde_json::to_string(e),
    };
    json.map_or(usize::MAX / 2, |s| s.len())
}

/// The first secret in what would be stored, with its line in the file.
fn secret_in(item: &Fetched, env: &EnvValues) -> Option<SecretFinding> {
    match item {
        Fetched::Text(f) => secrets::find(f.content.as_deref()?, env),
        Fetched::Image(_) => None,
        Fetched::Excerpt(e) => {
            let numbered = |texts: Vec<(&str, u32)>| -> Option<SecretFinding> {
                let joined: Vec<&str> = texts.iter().map(|(t, _)| *t).collect();
                let found = secrets::find(&joined.join("\n"), env)?;
                let at = texts
                    .get(found.line as usize - 1)
                    .map_or(found.line, |t| t.1);
                Some(SecretFinding {
                    kind: found.kind,
                    line: at,
                })
            };
            numbered(e.lines.iter().map(|l| (l.text.as_str(), l.n)).collect()).or_else(|| {
                let diff = e.diff.as_ref()?;
                numbered(
                    diff.lines
                        .iter()
                        .map(|l| (l.text.as_str(), l.new_n.or(l.old_n).unwrap_or(0)))
                        .collect(),
                )
            })
        }
    }
}

/// Run `fut` to completion on a fresh current-thread runtime in a scoped
/// thread, so the synchronous store can call the async readers whether or
/// not its caller is inside a runtime.
fn block_on<F>(fut: F) -> Result<F::Output, DocumentError>
where
    F: Future + Send,
    F::Output: Send,
{
    std::thread::scope(|s| {
        let joined = s
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map(|rt| rt.block_on(fut))
            })
            .join();
        match joined {
            Ok(result) => result.map_err(DocumentError::Io),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

async fn fetch_all(root: &Path, wants: &[Want]) -> Vec<Result<Fetched, String>> {
    let mut out = Vec::with_capacity(wants.len());
    for want in wants {
        out.push(match want {
            Want::Text(p) => read_text(root, p),
            Want::Image(p) => read_image(root, p),
            Want::Excerpt {
                path,
                commit,
                from,
                to,
                diff_from,
            } => {
                read_excerpt(
                    root,
                    &CodeExcerptRequest {
                        relative_path: path,
                        commit: commit.as_deref(),
                        from: *from,
                        to: *to,
                        diff_from: diff_from.as_deref(),
                    },
                )
                .await
            }
        });
    }
    out
}

/// The bytes of `rel` when it is a regular file inside `root` of at most
/// `cap` bytes, following links only as far as they stay inside it.
///
/// The path is canonicalised and checked (inside the root, not `.git`, not a
/// `.env*` file), then that canonical path is opened once and the type and
/// size checks run on the open handle (`fstat`), so the file checked is the
/// file read. On unix the open is non-blocking, so a FIFO swapped in after
/// the check cannot hang the write; it fails the regular-file check instead.
fn read_regular_file_inside(root: &Path, rel: &str, cap: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let root = std::fs::canonicalize(root)
        .map_err(|_| "could not be read because the workspace folder could not be".to_string())?;
    let full = std::fs::canonicalize(root.join(rel))
        .map_err(|_| "does not exist in the workspace".to_string())?;
    let Ok(inside) = full.strip_prefix(&root) else {
        return Err("leads outside the workspace".into());
    };
    let segments: Vec<String> = inside
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(why) = refused_segments(segments.iter().map(String::as_str)) {
        return Err(why.replace("is ", "leads to a file that is "));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(&full)
        .map_err(|_| "could not be read".to_string())?;
    let meta = file
        .metadata()
        .map_err(|_| "could not be read".to_string())?;
    if !meta.is_file() {
        return Err("is not a regular file".into());
    }
    if meta.len() > cap {
        return Err(too_large(cap));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "could not be read".to_string())?;
    if bytes.len() as u64 > cap {
        return Err(too_large(cap));
    }
    Ok(bytes)
}

fn too_large(cap: u64) -> String {
    if cap >= 1024 * 1024 {
        format!(
            "is larger than {} MiB, the most a block may store",
            cap / (1024 * 1024)
        )
    } else {
        format!(
            "is larger than {} KiB, the most a block may store",
            cap / 1024
        )
    }
}

fn read_text(root: &Path, rel: &str) -> Result<Fetched, String> {
    let bytes = read_regular_file_inside(root, rel, MAX_TEXT_FILE_BYTES)?;
    // As the worktree reader does: a NUL in the first 8 KiB means binary.
    let is_binary = bytes[..bytes.len().min(8192)].contains(&0);
    Ok(Fetched::Text(ResourceFile {
        content: (!is_binary).then(|| String::from_utf8_lossy(&bytes).into_owned()),
        is_binary,
        truncated: false,
    }))
}

/// The MIME type an image path's extension names (the validator's
/// allowlist, [`blocks::IMAGE_EXTENSIONS`]) and whether `bytes` start with
/// that format's signature.
fn image_type(rel: &str, bytes: &[u8]) -> Result<&'static str, String> {
    let ext = rel
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let (mime, ok) = match ext.as_str() {
        "png" => ("image/png", bytes.starts_with(b"\x89PNG\r\n\x1a\n")),
        "jpg" | "jpeg" => ("image/jpeg", bytes.starts_with(&[0xFF, 0xD8, 0xFF])),
        "gif" => (
            "image/gif",
            bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        ),
        "webp" => (
            "image/webp",
            bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        ),
        _ => return Err("is not a supported image type".into()),
    };
    if ok {
        Ok(mime)
    } else {
        Err(format!(
            "is not a {} image, although its name says so",
            ext.to_ascii_uppercase()
        ))
    }
}

fn read_image(root: &Path, rel: &str) -> Result<Fetched, String> {
    let bytes = read_regular_file_inside(root, rel, MAX_IMAGE_BYTES)?;
    let mime = image_type(rel, &bytes)?;
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(Fetched::Image(format!("data:{mime};base64,{data}")))
}

async fn read_excerpt(root: &Path, req: &CodeExcerptRequest<'_>) -> Result<Fetched, String> {
    let root = root
        .to_str()
        .ok_or("could not be read because the workspace path is not UTF-8")?;
    match code_excerpt::read_code_excerpt(root, req).await {
        Ok(x) => Ok(Fetched::Excerpt(PinnedExcerpt {
            commit: x.commit,
            lines: x.lines,
            total_lines: x.total_lines,
            exists_at_commit: x.exists_at_commit,
            diff: x.diff,
        })),
        // The error's own text can carry git's stderr; only the kind is
        // reported.
        Err(e) => Err(match e {
            CodeExcerptError::InvalidPath(_) => "is not a valid workspace path".into(),
            CodeExcerptError::InvalidCommit(_) | CodeExcerptError::UnknownCommit(_) => {
                "names a commit the workspace's repository does not have".into()
            }
            CodeExcerptError::AmbiguousCommit(_) => {
                "names a commit prefix that matches more than one commit".into()
            }
            CodeExcerptError::InvalidRange(_) => "asks for a line range that is not valid".into(),
            CodeExcerptError::NotText(_) => {
                "is not a text file at that commit (binary, over 1 MiB, a link or a folder)".into()
            }
            CodeExcerptError::Git(_) => "could not be read with git".into(),
        }),
    }
}

/// The resources as the sidecar stores them.
pub fn to_sidecar(resources: &BlockResources) -> String {
    serde_json::to_string(resources).expect("resources serialise")
}

/// Stored sidecar JSON made safe inside a
/// `<script type="application/json" data-claudette-block-resources>` element:
/// parsed (anything that is not a JSON object is dropped) and written again
/// with `<`, `>` and `&` escaped, so no file content can close the element
/// or open a comment.
pub fn script_safe_json(sidecar: &str) -> Option<String> {
    let value: Value = serde_json::from_str(sidecar).ok()?;
    if !value.is_object() {
        return None;
    }
    Some(
        value
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026"),
    )
}

/// The element the kit reads ([`super::block_resources::RESOURCES_ATTR`]),
/// or `None` when `sidecar` is not a JSON object.
pub fn resources_element(sidecar: &str) -> Option<String> {
    script_safe_json(sidecar).map(|json| {
        format!(
            "<script type=\"application/json\" {}>{json}</script>",
            super::block_resources::RESOURCES_ATTR
        )
    })
}

#[cfg(test)]
#[path = "resources/tests.rs"]
mod tests;
