//! What file-backed blocks read:
//! workspace files, images and code excerpts in chat, the version's stored
//! resources in a document.
//!
//! Workspace reads run on a background thread per miss and land in a
//! context-wide cache (Loading / Ready / Error); a finished read asks for a
//! repaint. Paths go through `path_problem` and must canonicalize inside the
//! worktree, so a block can never read outside it.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use claudette::documents::blocks::path_problem;
use claudette::model::code_excerpt::{CodeExcerpt, ExcerptDiffKind};
use egui::{ColorImage, Context, Id, TextureHandle, Ui};
use serde_json::Value;

use super::Draw;
use super::spec::{CodeSpec, TableColumn};
use super::table_data::{SourceRows, rows_from_source};
use crate::i18n::{interpolate, word};

/// Largest text file a block reads whole.
pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
/// Largest image a block decodes.
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Load<T, E = String> {
    Loading,
    Ready(T),
    Error(E),
}

/// Why a read failed. The cache keeps this rather than a sentence, so a kept
/// error is worded in the language it is drawn in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    Read {
        path: String,
        error: String,
    },
    Image {
        path: String,
    },
    /// Worded by whoever failed.
    Other(String),
}

impl Fault {
    fn read(path: &str, error: impl std::fmt::Display) -> Self {
        Self::Read {
            path: path.to_string(),
            error: error.to_string(),
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, error } => f.write_str(&interpolate(
                word!("chat", "rich_block_read_failed"),
                &[("path", path), ("error", error)],
            )),
            Self::Image { path } => f.write_str(&interpolate(
                word!("chat", "rich_block_image_failed"),
                &[("path", path)],
            )),
            Self::Other(s) => f.write_str(s),
        }
    }
}

impl From<String> for Fault {
    fn from(s: String) -> Self {
        Self::Other(s)
    }
}

impl From<&str> for Fault {
    fn from(s: &str) -> Self {
        Self::Other(s.to_string())
    }
}

/// A cached load as callers see it.
fn worded(v: &Load<Res, Fault>) -> Load<Res> {
    match v {
        Load::Loading => Load::Loading,
        Load::Ready(r) => Load::Ready(r.clone()),
        Load::Error(e) => Load::Error(e.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub content: Option<String>,
    pub is_binary: bool,
    pub truncated: bool,
}

#[derive(Clone)]
pub struct Picture {
    pub texture: TextureHandle,
    pub size: [usize; 2],
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.size[0], self.size[1])
    }
}

impl PartialEq for Picture {
    fn eq(&self, o: &Self) -> bool {
        self.texture.id() == o.texture.id()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Add,
    Del,
}

/// A code excerpt as the block draws it, from chat (with HEAD) or a
/// document (pinned only: `head_commit` is empty).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExcerptView {
    pub commit: String,
    pub head_commit: String,
    pub lines: Vec<(u32, String)>,
    pub head_lines: Option<Vec<(u32, String)>>,
    pub changed_at_head: bool,
    pub exists_at_commit: bool,
    pub exists_at_head: bool,
    /// `(kind, new line number, text)`.
    pub diff: Option<Vec<(LineKind, Option<u32>, String)>>,
}

impl From<CodeExcerpt> for ExcerptView {
    fn from(e: CodeExcerpt) -> Self {
        let lines = |v: Vec<claudette::model::code_excerpt::ExcerptLine>| {
            v.into_iter().map(|l| (l.n, l.text)).collect()
        };
        Self {
            commit: e.commit,
            head_commit: e.head_commit,
            lines: lines(e.lines),
            head_lines: e.head_lines.map(lines),
            changed_at_head: e.changed_at_head,
            exists_at_commit: e.exists_at_commit,
            exists_at_head: e.exists_at_head,
            diff: e.diff.map(|d| {
                d.lines
                    .into_iter()
                    .map(|l| {
                        let k = match l.kind {
                            ExcerptDiffKind::Add => LineKind::Add,
                            ExcerptDiffKind::Remove => LineKind::Del,
                            ExcerptDiffKind::Context => LineKind::Context,
                        };
                        (k, l.new_n, l.text)
                    })
                    .collect()
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Res {
    Text(Arc<TextFile>),
    Csv(Arc<Vec<Vec<String>>>, usize, usize),
    Lines(Arc<Vec<String>>, usize),
    Image(Picture),
    Excerpt(Arc<ExcerptView>),
    Rows(Arc<SourceRows>),
}

type Store = Arc<Mutex<Cache>>;

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Load<Res, Fault>>,
    used: HashMap<String, u64>,
    /// Invalidated while the worker was reading. Discard its reply so
    /// the next frame reads fresh bytes, even after atomic replacement.
    stale: std::collections::HashSet<String>,
}

impl Cache {
    fn get(&mut self, key: &str, frame: u64) -> Option<Load<Res>> {
        let value = self.entries.get(key)?;
        if let Some(last) = self.used.get_mut(key) {
            *last = frame;
        }
        Some(worded(value))
    }
    fn insert(&mut self, key: String, value: Load<Res, Fault>, frame: u64) {
        self.used.insert(key.clone(), frame);
        self.entries.insert(key, value);
    }
    fn remove(&mut self, key: &str) {
        self.used.remove(key);
        self.entries.remove(key);
    }
    fn invalidate(&mut self, key: String) {
        if matches!(self.entries.get(&key), Some(Load::Loading)) {
            self.stale.insert(key);
        } else {
            self.remove(&key);
        }
    }
    fn finish(&mut self, key: String, value: Load<Res, Fault>, frame: u64) {
        if self.stale.remove(&key) {
            self.remove(&key);
        } else {
            self.insert(key, value, frame);
            self.prune(frame, 96 * 1024 * 1024);
        }
    }
    /// Avoid evicting visible resources as a group and immediately reloading
    /// them, which used to happen whenever a table or image hit the count cap.
    fn prune(&mut self, frame: u64, budget: usize) {
        let mut bytes = 0usize;
        let mut candidates = Vec::new();
        for (key, value) in &self.entries {
            let size = match value {
                Load::Loading => continue,
                Load::Ready(Res::Csv(_, size, _)) => *size,
                Load::Ready(Res::Lines(_, size)) => *size,
                Load::Ready(Res::Image(pic)) => pic.texture.byte_size(),
                Load::Ready(Res::Text(text)) => text.content.as_ref().map_or(0, String::len),
                _ => 0,
            };
            bytes += size;
            let last = self.used.get(key).copied().unwrap_or(0);
            if last.saturating_add(1) < frame {
                candidates.push((last, key, size));
            }
        }
        if bytes > budget || self.entries.len() > MAX_ENTRIES {
            candidates.sort_unstable_by_key(|(last, _, _)| *last);
            let mut targets = Vec::new();
            for (_, key, size) in candidates {
                if bytes <= budget && self.entries.len() - targets.len() <= MAX_ENTRIES {
                    break;
                }
                if size == 0 && self.entries.len() - targets.len() <= MAX_ENTRIES {
                    continue;
                }
                targets.push(key.clone());
                bytes -= size;
            }
            for key in targets {
                self.remove(&key);
            }
        }
    }
}

pub fn invalidate(ctx: &Context, root: &str, path: &str) {
    if let Some(s) = ctx.data(|d| d.get_temp::<Store>(store_id())) {
        let mut m = lock(&s);
        for kind in ["img", "text"] {
            m.invalidate(format!("{kind}\0{root}\0{path}"));
        }
    }
}

pub(crate) fn cached(ctx: &Context, key: &str) -> Option<Load<Res>> {
    let store = ctx.data(|d| d.get_temp::<Store>(store_id()))?;
    lock(&store).entries.get(key).map(worded)
}

fn store_id() -> Id {
    Id::unique("claudette-rich-block-loads")
}

fn store(ctx: &Context) -> Store {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with(store_id(), || Arc::new(Mutex::new(Cache::default())))
            .clone()
    })
}

/// Drop every finished load (decoded image textures, file reads, excerpts,
/// table rows); they reload on demand. Kept: reads still in flight, and,
/// with `keep_documents`, the resources of a published document version
/// (`doc*` keys, pinned to that version's content), for a docked document
/// pane. Returns how many entries were dropped.
pub fn trim(ctx: &Context, keep_documents: bool) -> usize {
    let Some(s) = ctx.data(|d| d.get_temp::<Store>(store_id())) else {
        return 0;
    };
    let mut m = lock(&s);
    let before = m.entries.len();
    m.entries
        .retain(|k, v| matches!(v, Load::Loading) || (keep_documents && k.starts_with("doc")));
    let Cache { entries, used, .. } = &mut *m;
    used.retain(|k, _| entries.contains_key(k));
    before - m.entries.len()
}

fn lock(s: &Store) -> std::sync::MutexGuard<'_, Cache> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Entries kept before finished ones are dropped (they reload on demand).
const MAX_ENTRIES: usize = 256;

const MAX_WORKERS: usize = 4;

/// The cached load for `key`, starting `job` on a background thread on a miss.
pub(crate) fn fetch<E: Into<Fault>>(
    ctx: &Context,
    key: String,
    job: impl FnOnce(&Context) -> Result<Res, E> + Send + 'static,
) -> Load<Res> {
    let s = store(ctx);
    let frame = ctx.cumulative_frame_nr();
    {
        let mut m = lock(&s);
        if let Some(v) = m.get(&key, frame) {
            return v;
        }
        if m.entries
            .values()
            .filter(|v| matches!(v, Load::Loading))
            .count()
            >= MAX_WORKERS
        {
            // A worker will schedule the next frame when a slot opens.
            return Load::Loading;
        }
        m.insert(key.clone(), Load::Loading, frame);
    }
    let worker = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("rich-block-load".into())
        .spawn({
            let s = s.clone();
            let key = key.clone();
            move || {
                let ctx = worker;
                let r = match job(&ctx) {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Error(e.into()),
                };
                let frame = ctx.cumulative_frame_nr();
                lock(&s).finish(key, r, frame);
                ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        lock(&s).finish(key, Load::Error(e.to_string().into()), frame);
        ctx.request_repaint();
    }
    Load::Loading
}

/// The cached value for `key`, computing it now on a miss (cheap work on
/// data already in memory, done once rather than every frame).
fn memo(ctx: &Context, key: String, f: impl FnOnce() -> Result<Res, Fault>) -> Load<Res> {
    let s = store(ctx);
    let frame = ctx.cumulative_frame_nr();
    if let Some(v) = lock(&s).get(&key, frame) {
        return v;
    }
    let v = match f() {
        Ok(r) => Load::Ready(r),
        Err(e) => Load::Error(e),
    };
    let out = worded(&v);
    lock(&s).finish(key, v, frame);
    out
}

fn hash_of(v: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// `worktree/path`, refused when the path is not a plain workspace path or
/// resolves outside the worktree.
pub fn resolve(worktree: &Path, path: &str) -> Result<PathBuf, Fault> {
    let rel = path.trim();
    if let Some(problem) = path_problem(rel) {
        return Err(format!("{rel} {problem}").into());
    }
    let root = worktree.canonicalize().map_err(|e| Fault::read(rel, e))?;
    let full = root
        .join(rel)
        .canonicalize()
        .map_err(|e| Fault::read(rel, e))?;
    if !full.starts_with(&root) {
        return Err(format!("{rel} leaves the workspace").into());
    }
    Ok(full)
}

fn read_capped(path: &Path, cap: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let f = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    f.take(cap + 1).read_to_end(&mut buf)?;
    let truncated = buf.len() as u64 > cap;
    buf.truncate(cap as usize);
    Ok((buf, truncated))
}

/// Read a workspace text file (binary when it holds a NUL or is not UTF-8).
pub fn read_text(worktree: &Path, path: &str) -> Result<TextFile, Fault> {
    let full = resolve(worktree, path)?;
    let (bytes, truncated) =
        read_capped(&full, MAX_TEXT_BYTES).map_err(|e| Fault::read(path, e))?;
    if bytes.contains(&0) {
        return Ok(TextFile {
            content: None,
            is_binary: true,
            truncated,
        });
    }
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) if truncated => {
            let valid = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            b.truncate(valid);
            String::from_utf8(b).unwrap_or_default()
        }
        Err(_) => {
            return Ok(TextFile {
                content: None,
                is_binary: true,
                truncated,
            });
        }
    };
    Ok(TextFile {
        content: Some(text),
        is_binary: false,
        truncated,
    })
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Hard cap on decoded PNG dimensions to prevent decompression-bomb OOMs
/// (4096×4096 = 16.7M pixels = 64 MiB RGBA).
const MAX_DECODED_PIXELS: usize = 4096 * 4096;
const MAX_DECODED_BYTES: usize = MAX_DECODED_PIXELS * 4;

/// Pure Rust decoder for the packaged PNG icons and fallback builds.
pub fn decode_png(bytes: &[u8]) -> Result<ColorImage, String> {
    if !bytes.starts_with(PNG_MAGIC) {
        return Err("not a PNG image".into());
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let hdr = reader.info();
    let hdr_px = (hdr.width as usize)
        .checked_mul(hdr.height as usize)
        .ok_or("image dimensions overflow")?;
    if hdr_px > MAX_DECODED_PIXELS {
        return Err(format!(
            "image dimensions {}×{} exceed maximum allowed pixel budget",
            hdr.width, hdr.height
        ));
    }
    let out_len = reader.output_buffer_size().ok_or("image too large")?;
    if out_len > MAX_DECODED_BYTES {
        return Err("decoded image exceeds memory budget".into());
    }
    let mut buf = vec![0u8; out_len];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width as usize, info.height as usize);
    let px = w.checked_mul(h).ok_or("image dimensions overflow")?;
    let need = |stride: usize| -> Result<&[u8], String> {
        let bytes_len = px.checked_mul(stride).ok_or("image size overflow")?;
        buf.get(..bytes_len)
            .ok_or_else(|| "truncated PNG frame".to_string())
    };
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => need(4)?.to_vec(),
        png::ColorType::Rgb => need(3)?
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => need(2)?
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[g, a]| [g, g, g, a])
            .collect(),
        png::ColorType::Grayscale => need(1)?.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("unsupported PNG colour type".into()),
    };
    Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

/// Standard base64 (padding optional, whitespace skipped).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The bytes of a `data:<mime>;base64,<payload>` URL.
pub fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    base64_decode(payload)
}

fn picture(ctx: &Context, name: String, path: &str, bytes: &[u8]) -> Result<Res, Fault> {
    Ok(Res::Image(crate::ui::pictures::upload(
        ctx, name, path, bytes,
    )?))
}

fn document_resources<'a>(d: &Draw<'a>) -> Option<Option<&'a Value>> {
    d.doc
}

fn unavailable(path: &str) -> String {
    interpolate(
        word!("chat", "rich_block_doc_unavailable"),
        &[("path", &path)],
    )
}

fn no_workspace(path: &str) -> String {
    interpolate(word!("chat", "rich_block_no_workspace"), &[("path", &path)])
}

/// A text file a block names: from the document's resources, or the
/// selected workspace.
pub fn text_file(ui: &Ui, d: &Draw, path: &str) -> Load<Arc<TextFile>> {
    let path = path.trim();
    if let Some(res) = document_resources(d) {
        let f = res.and_then(|r| r.get("files")).and_then(|f| f.get(path));
        let Some(f) = f else {
            return Load::Error(unavailable(path));
        };
        let content = f.get("content").and_then(Value::as_str);
        let key = format!(
            "doctext\0{path}\0{}",
            hash_of(content.map(|c| (hash_of(c), c.len())))
        );
        return match memo(ui.ctx(), key, || {
            Ok(Res::Text(Arc::new(TextFile {
                content: content.map(str::to_string),
                is_binary: f.get("is_binary").and_then(Value::as_bool).unwrap_or(false),
                truncated: f.get("truncated").and_then(Value::as_bool).unwrap_or(false),
            })))
        }) {
            Load::Ready(Res::Text(f)) => Load::Ready(f),
            Load::Error(e) => Load::Error(e),
            _ => Load::Loading,
        };
    }
    let Some(root) = d.host.worktree.clone() else {
        return Load::Error(no_workspace(path));
    };
    let key = format!("text\0{}\0{path}", root.display());
    let p = path.to_string();
    match fetch(ui.ctx(), key, move |_| {
        read_text(&root, &p).map(|f| Res::Text(Arc::new(f)))
    }) {
        Load::Ready(Res::Text(f)) => Load::Ready(f),
        Load::Error(e) => Load::Error(e),
        _ => Load::Loading,
    }
}

/// Resolves a local markdown image or rich block asset through the same
/// canonical worktree guard. This never opens a remote URL.
pub fn workspace_image(ctx: &Context, root: &Path, path: &str) -> Load<Picture> {
    let key = format!("img\0{}\0{path}", root.display());
    let root = root.to_owned();
    let path = path.to_owned();
    let loaded = fetch(ctx, key.clone(), move |ctx| {
        let full = resolve(&root, &path)?;
        if !full.is_file() {
            return Err(format!("{path} is not a regular file").into());
        }
        let (bytes, truncated) =
            read_capped(&full, MAX_IMAGE_BYTES).map_err(|e| Fault::read(&path, e))?;
        if truncated {
            return Err(format!("{path} is too large to draw").into());
        }
        picture(ctx, key, &path, &bytes)
    });
    match loaded {
        Load::Ready(Res::Image(p)) => Load::Ready(p),
        Load::Error(e) => Load::Error(e),
        _ => Load::Loading,
    }
}

/// An image a block names, decoded to a texture.
pub fn image(ui: &Ui, d: &Draw, path: &str) -> Load<Picture> {
    let path = path.trim().to_string();
    let ctx = ui.ctx();
    let out = if let Some(res) = document_resources(d) {
        let Some(url) = res
            .and_then(|r| r.get("images"))
            .and_then(|i| i.get(&path))
            .and_then(Value::as_str)
        else {
            return Load::Error(unavailable(&path));
        };
        let key = format!("docimg\0{}", hash_of(url));
        let url = url.to_string();
        fetch(ctx, key.clone(), move |ctx| {
            let bytes = data_url_bytes(&url).ok_or_else(|| Fault::Image { path: path.clone() })?;
            picture(ctx, key, &path, &bytes)
        })
    } else {
        let Some(root) = d.host.worktree.clone() else {
            return Load::Error(no_workspace(&path));
        };
        return workspace_image(ctx, &root, &path);
    };
    match out {
        Load::Ready(Res::Image(p)) => Load::Ready(p),
        Load::Error(e) => Load::Error(e),
        _ => Load::Loading,
    }
}

/// The pinned excerpt a `cd-code` block resolved at publish (D11).
fn document_excerpt(res: Option<&Value>, spec: &CodeSpec) -> Option<ExcerptView> {
    let list = res?.get("excerpts")?.as_array()?;
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).map(|x| x as u32);
    let e = list.iter().find(|e| {
        s(e, "path").as_deref() == Some(spec.path.as_str())
            && s(e, "commit") == spec.commit
            && n(e, "from") == Some(spec.from)
            && n(e, "to") == Some(spec.to)
            && s(e, "diff_from") == spec.diff_from
    })?;
    let x = e.get("excerpt")?;
    let lines = |v: Option<&Value>| -> Vec<(u32, String)> {
        v.and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|l| (n(l, "n").unwrap_or(0), s(l, "text").unwrap_or_default()))
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(ExcerptView {
        commit: s(x, "commit").unwrap_or_default(),
        head_commit: String::new(),
        lines: lines(x.get("lines")),
        head_lines: None,
        changed_at_head: false,
        exists_at_commit: x
            .get("exists_at_commit")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        exists_at_head: false,
        diff: x
            .get("diff")
            .and_then(|d| d.get("lines"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|l| {
                        let k = match l.get("kind").and_then(Value::as_str) {
                            Some("add") => LineKind::Add,
                            Some("remove") => LineKind::Del,
                            _ => LineKind::Context,
                        };
                        (k, n(l, "new_n"), s(l, "text").unwrap_or_default())
                    })
                    .collect()
            }),
    })
}

/// The lines a code block shows.
pub fn excerpt(ui: &Ui, d: &Draw, spec: &CodeSpec) -> Load<Arc<ExcerptView>> {
    if let Some(res) = document_resources(d) {
        return match document_excerpt(res, spec) {
            Some(e) => Load::Ready(Arc::new(e)),
            None => Load::Error(unavailable(&spec.path)),
        };
    }
    let Some(root) = d.host.worktree.clone() else {
        return Load::Error(no_workspace(&spec.path));
    };
    let key = format!("code\0{}\0{}", root.display(), hash_of(spec_key(spec)));
    let spec = spec.clone();
    let out = fetch(ui.ctx(), key, move |_| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let req = claudette::code_excerpt::CodeExcerptRequest {
            relative_path: &spec.path,
            commit: spec.commit.as_deref(),
            from: spec.from,
            to: spec.to,
            diff_from: spec.diff_from.as_deref(),
        };
        let worktree = root.to_string_lossy().to_string();
        rt.block_on(claudette::code_excerpt::read_code_excerpt(&worktree, &req))
            .map(|e| Res::Excerpt(Arc::new(e.into())))
            .map_err(|e| Fault::read(&spec.path, e))
    });
    match out {
        Load::Ready(Res::Excerpt(e)) => Load::Ready(e),
        Load::Error(e) => Load::Error(e),
        _ => Load::Loading,
    }
}

fn spec_key(s: &CodeSpec) -> (&str, Option<&str>, u32, u32, Option<&str>) {
    (
        &s.path,
        s.commit.as_deref(),
        s.from,
        s.to,
        s.diff_from.as_deref(),
    )
}

/// A table's rows from its `source` file.
pub fn table_rows(ui: &Ui, d: &Draw, path: &str, columns: &[TableColumn]) -> Load<Arc<SourceRows>> {
    let file = match text_file(ui, d, path) {
        Load::Ready(f) => f,
        Load::Loading => return Load::Loading,
        Load::Error(e) => return Load::Error(e),
    };
    let Some(content) = file.content.as_deref().filter(|_| !file.is_binary) else {
        return Load::Error(interpolate(
            word!("chat", "rich_block_source_binary"),
            &[("path", &path.trim())],
        ));
    };
    let cols: Vec<(&str, &str)> = columns
        .iter()
        .map(|c| (c.key.as_str(), c.label.as_str()))
        .collect();
    let key = format!(
        "rows\0{}",
        hash_of((path, hash_of(content), content.len(), &cols, file.truncated))
    );
    let truncated = file.truncated;
    match memo(ui.ctx(), key, || {
        Ok(Res::Rows(Arc::new(rows_from_source(
            path.trim(),
            content,
            columns,
            truncated,
        )?)))
    }) {
        Load::Ready(Res::Rows(r)) => Load::Ready(r),
        Load::Error(e) => Load::Error(e),
        _ => Load::Loading,
    }
}

#[cfg(test)]
mod trim_tests {
    use super::*;

    fn picture(ctx: &Context) -> Res {
        let texture = ctx.load_texture("t", ColorImage::example(), egui::TextureOptions::LINEAR);
        Res::Image(Picture {
            texture,
            size: [1, 1],
        })
    }

    #[test]
    fn replacing_a_watched_image_discards_an_inflight_decode_and_keeps_other_workspaces() {
        let ctx = Context::default();
        let s = store(&ctx);
        let key = "img\0/a\0logo.png".to_string();
        let other = "img\0/b\0logo.png".to_string();
        lock(&s).insert(key.clone(), Load::Loading, 1);
        lock(&s).insert(other.clone(), Load::Ready(picture(&ctx)), 1);
        invalidate(&ctx, "/a", "logo.png");
        lock(&s).finish(key.clone(), Load::Ready(picture(&ctx)), 2);
        assert!(lock(&s).get(&key, 3).is_none());
        assert!(matches!(lock(&s).get(&other, 3), Some(Load::Ready(_))));
        lock(&s).insert(key.clone(), Load::Ready(picture(&ctx)), 4);
        lock(&s).prune(5, 1);
        assert!(lock(&s).get(&other, 5).is_none());
        assert!(matches!(lock(&s).get(&key, 5), Some(Load::Ready(_))));
    }

    #[test]
    fn trim_drops_finished_loads_and_keeps_in_flight_and_pinned_documents() {
        let ctx = Context::default();
        assert_eq!(trim(&ctx, false), 0, "nothing loaded yet");
        {
            let s = store(&ctx);
            let mut m = lock(&s);
            let m = &mut m.entries;
            m.insert("img\0/w\0a.png".into(), Load::Ready(picture(&ctx)));
            m.insert("text\0/w\0a.txt".into(), Load::Error("e".into()));
            m.insert("code\0/w\0x1".into(), Load::Loading);
            m.insert("docimg\0x1".into(), Load::Ready(picture(&ctx)));
        }
        let keys = |ctx: &Context| {
            let mut k: Vec<String> = lock(&store(ctx)).entries.keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(trim(&ctx, true), 2);
        assert_eq!(keys(&ctx), ["code\0/w\0x1", "docimg\0x1"]);
        assert_eq!(trim(&ctx, false), 1);
        assert_eq!(keys(&ctx), ["code\0/w\0x1"]);
    }
}
