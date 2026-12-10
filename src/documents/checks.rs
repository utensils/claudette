//! Publish-time checks (rich blocks round two): run on every agent and CLI
//! content write (`doc_create`, `doc_edit`, `doc_replace`, `doc publish`)
//! before anything is stored.
//!
//! - A secret (D9) refuses the write with
//!   [`DocumentError::SecretDetected`], which names the kind and line only.
//! - Everything else is a [`DocumentWarning`] saved with the version, next
//!   to the host warnings from [`super::scan`]: `block_schema`,
//!   `raw_colour`, `stray_style`, `missing_source`, `code_unpinned`,
//!   `missing_alt`, `supersedes_mismatch` and `missing_theme`.
//!
//! Nothing here logs: a log line about a match could carry the secret.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::blocks::{self, Block, BlockKind, Extraction, Lines};
use super::error::DocumentError;
use super::html::{Token, decode_entities, tokenize_at};
use super::scan::strip_css_comments;
use crate::model::{DocumentWarning, WarningCode};
use crate::secrets::{self, EnvValues, SecretFinding};

/// Warnings of one per-occurrence code kept for a version; the rest are
/// counted in one last warning.
pub const MAX_WARNINGS_PER_CODE: usize = 10;
/// Lines listed in a `raw_colour` or `stray_style` warning.
const MAX_LINES_LISTED: usize = 5;

/// The workspace a write came from, as far as the checks need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Workspace {
    /// The write named no workspace (a CLI publish outside any worktree).
    None,
    /// The write named a workspace that has no worktree on disk now.
    Missing,
    /// The workspace's worktree.
    Root(PathBuf),
}

/// What a content write's checks run against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishContext {
    pub workspace: Workspace,
    /// Refuse the write when a secret is found. Off only for a restore,
    /// which copies a version already stored.
    pub refuse_secrets: bool,
    /// The document's `supersedes` metadata, which a decision block's
    /// `supersedes` should match. Empty for a new document.
    pub supersedes: SupersedesMeta,
}

/// A document's `supersedes` metadata, as the decision-block check needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupersedesMeta {
    pub value: Option<String>,
    /// It can no longer change: the document has been accepted or is
    /// superseded (D25), so `doc_update_meta` would refuse it.
    pub fixed: bool,
    /// The blocks' `supersedes` targets the metadata could be set to: other
    /// documents that exist. Only these are suggested in a warning.
    pub settable: std::collections::BTreeSet<String>,
}

impl SupersedesMeta {
    pub fn of(doc: &crate::model::Document) -> Self {
        Self {
            value: doc.supersedes.clone(),
            fixed: doc.accepted_at.is_some()
                || doc.status == crate::model::DocumentStatus::Superseded,
            settable: Default::default(),
        }
    }
}

/// The trimmed `supersedes` of each valid decision block, in order.
pub fn decision_supersedes(extraction: &Extraction) -> impl Iterator<Item = &str> {
    extraction
        .blocks
        .iter()
        .filter(|b| b.kind == BlockKind::Decision && b.is_valid())
        .filter_map(|b| b.json.as_ref()?.get("supersedes")?.as_str())
        .map(str::trim)
}

impl PublishContext {
    /// No workspace, secrets refused.
    pub fn without_workspace() -> Self {
        Self {
            workspace: Workspace::None,
            refuse_secrets: true,
            supersedes: SupersedesMeta::default(),
        }
    }

    /// For a workspace's worktree path, if it has one.
    pub fn for_worktree(path: Option<&str>) -> Self {
        let workspace = match path.map(str::trim) {
            Some(p) if !p.is_empty() && Path::new(p).is_dir() => Workspace::Root(PathBuf::from(p)),
            _ => Workspace::Missing,
        };
        Self {
            workspace,
            refuse_secrets: true,
            supersedes: SupersedesMeta::default(),
        }
    }
}

/// The commit a `cd-code` block without one will be pinned to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Commit(String),
    NoWorkspace,
    Unreadable,
}

/// Run every check on `html`. A secret is an error; the rest are returned
/// as warnings, in a stable order (by code, then by position).
pub fn run(html: &str, ctx: &PublishContext) -> Result<Vec<DocumentWarning>, DocumentError> {
    run_extracted(html, &blocks::extract(html), ctx)
}

/// [`run`] on blocks the caller already extracted from `html`.
pub fn run_extracted(
    html: &str,
    extraction: &Extraction,
    ctx: &PublishContext,
) -> Result<Vec<DocumentWarning>, DocumentError> {
    if ctx.refuse_secrets {
        let env = match &ctx.workspace {
            Workspace::Root(root) => EnvValues::load(root),
            _ => EnvValues::empty(),
        };
        if let Some(found) = find_secret(html, extraction, &env) {
            return Err(DocumentError::SecretDetected(found));
        }
    }
    let mut head = None;
    let mut head = || {
        head.get_or_insert_with(|| match &ctx.workspace {
            Workspace::Root(root) => head_commit(root),
            Workspace::None | Workspace::Missing => Head::NoWorkspace,
        })
        .clone()
    };
    let mut out = Warnings::default();
    block_warnings(extraction, &mut head, &mut out);
    supersedes_warnings(extraction, &ctx.supersedes, &mut out);
    page_warnings(html, &mut out);
    Ok(out.finish())
}

/// `git rev-parse HEAD` in `root`.
pub fn head_commit(root: &Path) -> Head {
    let mut cmd = crate::process::std_command("git");
    crate::env::enriched_env().apply_std(&mut cmd);
    let out = cmd
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "HEAD"])
        .stdin(std::process::Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let hash = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if hash.len() >= 7 && hash.bytes().all(|c| c.is_ascii_hexdigit()) {
                Head::Commit(hash)
            } else {
                Head::Unreadable
            }
        }
        _ => Head::Unreadable,
    }
}

// ---- Secrets ----

/// The first secret in the raw HTML; then in entity-decoded text and
/// attribute values; then in block JSON string values (which may be
/// escaped in the HTML). Kind and line only.
pub fn find_secret(html: &str, extraction: &Extraction, env: &EnvValues) -> Option<SecretFinding> {
    if let Some(found) = secrets::find(html, env) {
        return Some(found);
    }
    let lines = Lines::new(html);
    let mut found = None;
    tokenize_at(html, |token, at| {
        if found.is_some() {
            return;
        }
        let shift = |f: SecretFinding| SecretFinding {
            kind: f.kind,
            line: lines.line(at) + f.line - 1,
        };
        match token {
            Token::Text(t) if t.contains('&') => {
                found = secrets::find(&decode_entities(t), env).map(shift);
            }
            Token::Start(tag) => {
                found = tag
                    .attrs
                    .iter()
                    .find_map(|(_, v)| secrets::find(v, env))
                    .map(|f| SecretFinding {
                        kind: f.kind,
                        line: lines.line(at),
                    });
            }
            _ => {}
        }
    });
    if found.is_some() {
        return found;
    }
    extraction.blocks.iter().find_map(|b| {
        let json = b.json.as_ref()?;
        json_strings(json)
            .find_map(|s| secrets::find(s, env))
            .map(|f| SecretFinding {
                kind: f.kind,
                line: b.line,
            })
    })
}

/// Every string in a JSON value, keys included.
fn json_strings(v: &Value) -> Box<dyn Iterator<Item = &str> + '_> {
    match v {
        Value::String(s) => Box::new(std::iter::once(s.as_str())),
        Value::Array(a) => Box::new(a.iter().flat_map(json_strings)),
        Value::Object(o) => Box::new(
            o.iter()
                .flat_map(|(k, v)| std::iter::once(k.as_str()).chain(json_strings(v))),
        ),
        _ => Box::new(std::iter::empty()),
    }
}

// ---- Warnings ----

/// The warnings that depend on `html` alone (not `supersedes_mismatch`,
/// which needs the document's metadata). `head` is called at most once,
/// and only when a `cd-code` block has no commit.
pub fn warnings(
    html: &str,
    extraction: &Extraction,
    head: &mut dyn FnMut() -> Head,
) -> Vec<DocumentWarning> {
    let mut out = Warnings::default();
    block_warnings(extraction, head, &mut out);
    page_warnings(html, &mut out);
    out.finish()
}

/// Warnings being collected: sorted by code then position, and capped at
/// [`MAX_WARNINGS_PER_CODE`] per code, by [`Warnings::finish`].
#[derive(Default)]
pub(crate) struct Warnings {
    items: Vec<(WarningCode, usize, String)>,
}

impl Warnings {
    pub(crate) fn push(&mut self, code: WarningCode, offset: usize, message: String) {
        self.items.push((code, offset, message));
    }

    pub(crate) fn finish(mut self) -> Vec<DocumentWarning> {
        self.items.sort_by_key(|(code, offset, _)| (*code, *offset));
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.items.len() {
            let code = self.items[i].0;
            let end = self.items[i..]
                .iter()
                .position(|(c, _, _)| *c != code)
                .map_or(self.items.len(), |p| i + p);
            for (_, _, message) in &self.items[i..end.min(i + MAX_WARNINGS_PER_CODE)] {
                out.push(DocumentWarning {
                    code,
                    message: message.clone(),
                    host: None,
                });
            }
            if end - i > MAX_WARNINGS_PER_CODE {
                out.push(DocumentWarning {
                    code,
                    message: format!(
                        "…and {} more like the above.",
                        end - i - MAX_WARNINGS_PER_CODE
                    ),
                    host: None,
                });
            }
            i = end;
        }
        out
    }
}

fn block_warnings(extraction: &Extraction, head: &mut dyn FnMut() -> Head, out: &mut Warnings) {
    for u in &extraction.unknown {
        out.push(
            WarningCode::BlockSchema,
            u.offset,
            format!(
                "<{}> on line {} is not a block. The block tags are {}.",
                u.tag,
                u.line,
                BlockKind::ALL
                    .iter()
                    .map(|k| k.tag())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    for b in &extraction.blocks {
        let tag = b.kind.tag();
        let line = b.line;
        let json = match (&b.result, &b.json) {
            (Err(fault), _) => {
                out.push(
                    WarningCode::BlockSchema,
                    b.offset,
                    format!("<{tag}> on line {line}: {fault}. It will draw an error in place."),
                );
                continue;
            }
            (Ok(()), Some(json)) => json,
            (Ok(()), None) => continue,
        };
        match b.kind {
            BlockKind::Metrics | BlockKind::Chart | BlockKind::Table if !has_source(json) => {
                out.push(
                    WarningCode::MissingSource,
                    b.offset,
                    format!(
                        "<{tag}> on line {line} has no source; add \"source\" so readers can \
                         see where the numbers come from."
                    ),
                );
            }
            // A compare of text files shows no image, so it needs no alt.
            BlockKind::Compare | BlockKind::Annotate
                if json.get("alt").is_none_or(Value::is_null) && shows_image(b.kind, json) =>
            {
                out.push(
                    WarningCode::MissingAlt,
                    b.offset,
                    format!("<{tag}> on line {line} has no alt text; add \"alt\"."),
                );
            }
            BlockKind::Code if json.get("commit").is_none_or(Value::is_null) => {
                out.push(WarningCode::CodeUnpinned, b.offset, unpinned(b, head()));
            }
            _ => {}
        }
    }
}

/// `supersedes_mismatch`: a valid decision block names a document its
/// `supersedes` metadata does not. The lifecycle reads the metadata only,
/// so the block alone replaces nothing.
fn supersedes_warnings(extraction: &Extraction, meta: &SupersedesMeta, out: &mut Warnings) {
    let current = meta
        .value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    for b in &extraction.blocks {
        if b.kind != BlockKind::Decision || !b.is_valid() {
            continue;
        }
        let Some(named) = b
            .json
            .as_ref()
            .and_then(|j| j.get("supersedes"))
            .and_then(Value::as_str)
            .map(str::trim)
        else {
            continue;
        };
        if current == Some(named) {
            continue;
        }
        let line = b.line;
        let has = match current {
            Some(c) => format!("is \"{c}\""),
            None => "is not set".to_string(),
        };
        let fix = if meta.fixed {
            "The metadata can no longer change, because the document has been accepted or is \
             superseded, so correct or remove the block's supersedes."
                .to_string()
        } else if meta.settable.contains(named) {
            format!(
                "Only the metadata decides what this document replaces. To make it replace \
                 \"{named}\", set its supersedes metadata (doc_update_meta, or claudette doc \
                 meta <id> --supersedes {named}); otherwise correct the block."
            )
        } else {
            "The block and the metadata disagree, and only the metadata decides what this \
             document replaces; the block names no other existing document."
                .to_string()
        };
        out.push(
            WarningCode::SupersedesMismatch,
            b.offset,
            format!(
                "<cd-decision> on line {line} supersedes \"{named}\", but the document's \
                 supersedes metadata {has}. {fix}"
            ),
        );
    }
}

/// Whether a valid compare or annotate block draws an image. A compare's two
/// sides are the same kind of file (the schema checks it), so `before`
/// decides.
fn shows_image(kind: BlockKind, json: &Value) -> bool {
    match kind {
        BlockKind::Compare => json
            .get("before")
            .and_then(Value::as_str)
            .is_some_and(blocks::is_image_path),
        _ => true,
    }
}

fn has_source(json: &Value) -> bool {
    json.get("source").is_some_and(|s| !s.is_null())
}

fn unpinned(b: &Block, head: Head) -> String {
    let what = format!("<cd-code> on line {} has no commit", b.line);
    match head {
        Head::Commit(hash) => format!(
            "{what}; it will be pinned to the workspace's HEAD, {hash}. Add \"commit\" to pin \
             it yourself."
        ),
        Head::NoWorkspace => format!(
            "{what}, and this write has no workspace, so there is no HEAD to pin it to. Add \
             \"commit\"."
        ),
        Head::Unreadable => format!(
            "{what}, and the workspace's HEAD could not be read, so there is nothing to pin it \
             to. Add \"commit\"."
        ),
    }
}

/// `missing_alt` for `<img>`, the CSS colour checks over `<style>` blocks
/// and `style` attributes, and `missing_theme`.
fn page_warnings(html: &str, out: &mut Warnings) {
    let lines = Lines::new(html);
    let mut hex = Vec::new();
    let mut stray = Vec::new();
    let mut theme = ThemeUse::default();
    tokenize_at(html, |token, at| match token {
        Token::Start(tag) => {
            if tag.name == "img" && tag.attr("alt").is_none() {
                out.push(
                    WarningCode::MissingAlt,
                    at,
                    format!(
                        "<img> on line {} has no alt text; add alt=\"…\" (alt=\"\" if it is \
                         decorative).",
                        lines.line(at)
                    ),
                );
            }
            if let Some(style) = tag.attr("style") {
                for d in declarations(style) {
                    colour_check(&d, at, &mut hex, &mut stray);
                    theme.read(&d, at);
                }
            }
        }
        Token::Raw { name, text } if name == "style" => {
            for d in declarations(text) {
                colour_check(&d, at + d.offset, &mut hex, &mut stray);
                theme.read(&d, at + d.offset);
            }
        }
        _ => {}
    });
    if let Some(&first) = hex.first() {
        out.push(
            WarningCode::RawColour,
            first,
            format!(
                "{} hex colour{} in CSS outside the --cd-* tokens ({}). Use var(--cd-…) so \
                 the document follows light and dark mode.",
                hex.len(),
                if hex.len() == 1 { "" } else { "s" },
                listed_lines(&lines, &hex)
            ),
        );
    }
    if let Some(&first) = stray.first() {
        out.push(
            WarningCode::StrayStyle,
            first,
            format!(
                "{} CSS colour{} not from the --cd-* tokens, such as a named colour or rgb() \
                 ({}). Use var(--cd-…) instead.",
                stray.len(),
                if stray.len() == 1 { "" } else { "s" },
                listed_lines(&lines, &stray)
            ),
        );
    }
    // `cd-*` blocks theme themselves (the kit carries the theme's defaults),
    // so only the page's own `var(--cd-…)` uses depend on the pasted theme.
    if let Some((first, token)) = theme.first_undefined() {
        out.push(
            WarningCode::MissingTheme,
            first,
            format!(
                "The page uses var({token}) on line {} but never defines {token}, so the \
                 value is empty and its text can be unreadable in dark mode. Paste theme_css \
                 from doc_guide at the top of your <style>.",
                lines.line(first)
            ),
        );
    }
}

/// What the page's CSS does with the document theme, for `missing_theme`.
#[derive(Default)]
struct ThemeUse {
    /// Each `var(--cd-…)` without a fallback, by offset, in page order.
    uses: Vec<(usize, String)>,
    /// Every `--cd-*` custom property the page declares.
    defined: std::collections::HashSet<String>,
}

impl ThemeUse {
    fn read(&mut self, d: &Declaration, at: usize) {
        if d.property.starts_with("--cd-") {
            self.defined.insert(d.property.clone());
        }
        for token in cd_tokens_without_fallback(&d.value) {
            self.uses.push((at, token));
        }
    }

    /// The first use of a token the page never declares.
    fn first_undefined(&self) -> Option<(usize, &str)> {
        self.uses
            .iter()
            .find(|(_, t)| !self.defined.contains(t))
            .map(|(at, t)| (*at, t.as_str()))
    }
}

/// The `--cd-*` names a CSS value reads with `var(` and no fallback
/// (`var(--cd-x, …)` still draws when `--cd-x` is missing). Strings and
/// `url()` do not count.
fn cd_tokens_without_fallback(value: &str) -> Vec<String> {
    let b = plain_value(value);
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = b[i..].windows(4).position(|w| w == b"var(") {
        let at = i + p;
        i = at + 4;
        if at > 0 && is_ident(b[at - 1]) {
            continue;
        }
        let skip_ws = |from: usize| {
            from + b[from..]
                .iter()
                .position(|c| !c.is_ascii_whitespace())
                .unwrap_or(b.len() - from)
        };
        let start = skip_ws(i);
        if !b[start..].starts_with(b"--cd-") {
            continue;
        }
        let end = start
            + b[start..]
                .iter()
                .position(|&c| !is_ident(c))
                .unwrap_or(b.len() - start);
        if b.get(skip_ws(end)) == Some(&b',') {
            continue;
        }
        out.push(String::from_utf8_lossy(&b[start..end]).into_owned());
    }
    out
}

fn listed_lines(lines: &Lines, offsets: &[usize]) -> String {
    let mut ns: Vec<u32> = offsets.iter().map(|&o| lines.line(o)).collect();
    ns.dedup();
    let shown: Vec<String> = ns
        .iter()
        .take(MAX_LINES_LISTED)
        .map(u32::to_string)
        .collect();
    let more = ns.len().saturating_sub(MAX_LINES_LISTED);
    let word = if ns.len() == 1 { "line" } else { "lines" };
    if more > 0 {
        format!("{word} {} and {more} more", shown.join(", "))
    } else {
        format!("{word} {}", shown.join(", "))
    }
}

/// One CSS declaration.
pub(crate) struct Declaration {
    /// Byte offset of the declaration in the CSS it came from.
    pub offset: usize,
    /// Lower-cased property name.
    pub property: String,
    pub value: String,
}

/// The declarations of a stylesheet or a `style` attribute. Selectors and
/// at-rule preludes (anything before a `{`) are skipped, so `#id` selectors
/// are never read as colours. Linear in the input.
pub(crate) fn declarations(css: &str) -> Vec<Declaration> {
    let css = strip_css_comments(css);
    let b = css.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut quote: Option<u8> = None;
    let mut depth = 0usize;
    let mut i = 0;
    let emit = |s: usize, e: usize, out: &mut Vec<Declaration>| {
        let seg = &css[s..e];
        let Some(colon) = seg.find(':') else {
            return;
        };
        let property = seg[..colon].trim().to_ascii_lowercase();
        if property.is_empty()
            || property.starts_with('@')
            || property.contains(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '(' | ')'))
        {
            return;
        }
        out.push(Declaration {
            offset: s + (seg.len() - seg.trim_start().len()),
            property,
            value: seg[colon + 1..].to_string(),
        });
    };
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' {
                i += 1;
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                b'"' | b'\'' => quote = Some(c),
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b'{' if depth == 0 => start = i + 1,
                b';' | b'}' if depth == 0 => {
                    emit(start, i, &mut out);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    emit(start, b.len(), &mut out);
    out
}

/// Properties whose value may set a colour, besides any `*-color` and the
/// `border*`, `outline*` and `background*` families.
const COLOUR_PROPERTIES: &[&str] = &[
    "color",
    "fill",
    "stroke",
    "box-shadow",
    "text-shadow",
    "text-decoration",
    "column-rule",
    "text-emphasis",
];

fn sets_colour(property: &str) -> bool {
    COLOUR_PROPERTIES.contains(&property)
        || property.ends_with("-color")
        || property.starts_with("border")
        || property.starts_with("outline")
        || property.starts_with("background")
        // A custom property can carry a colour to a var() use.
        || property.starts_with("--")
}

fn colour_check(d: &Declaration, at: usize, hex: &mut Vec<usize>, stray: &mut Vec<usize>) {
    // Defining a theme token is the one place raw colours belong.
    if d.property.starts_with("--cd-") {
        return;
    }
    let value = plain_value(&d.value);
    if has_hex_colour(&value) {
        hex.push(at);
    } else if sets_colour(&d.property) && has_stray_colour(&value) {
        stray.push(at);
    }
}

/// A CSS value's bytes, ASCII lower-cased, with quoted strings and `url(…)`
/// arguments blanked out. Works on bytes only: a value may hold any UTF-8,
/// and every delimiter looked for is ASCII.
fn plain_value(value: &str) -> Vec<u8> {
    let lower = value.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' || c == b'\'' {
            let end = b[i + 1..]
                .iter()
                .position(|&x| x == c)
                .map_or(b.len(), |p| i + 1 + p);
            out.extend(std::iter::repeat_n(b' ', end.min(b.len() - 1) + 1 - i));
            i = end + 1;
            continue;
        }
        if b[i..].starts_with(b"url(") && (i == 0 || !is_ident(b[i - 1])) {
            let end = b[i..]
                .iter()
                .position(|&x| x == b')')
                .map_or(b.len(), |p| i + p);
            out.extend(std::iter::repeat_n(b' ', end.min(b.len() - 1) + 1 - i));
            i = end + 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

/// `#` plus 3, 4, 6 or 8 hex digits, not part of a longer name.
fn has_hex_colour(b: &[u8]) -> bool {
    b.iter().enumerate().any(|(i, &c)| {
        if c != b'#' {
            return false;
        }
        let n = b[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_hexdigit())
            .count();
        matches!(n, 3 | 4 | 6 | 8) && b.get(i + 1 + n).is_none_or(|&c| !is_ident(c))
    })
}

/// Colour functions other than through `var(--cd-*)`.
const COLOUR_FUNCTIONS: &[&str] = &[
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color",
];

/// A named colour or a colour function in a value (already lower-cased).
fn has_stray_colour(b: &[u8]) -> bool {
    let mut i = 0;
    while i < b.len() {
        if !is_ident(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_ident(b[i]) {
            i += 1;
        }
        let word = &b[start..i];
        let after_hash = start > 0 && b[start - 1] == b'#';
        if after_hash {
            continue;
        }
        if b.get(i) == Some(&b'(') {
            if COLOUR_FUNCTIONS.iter().any(|f| f.as_bytes() == word) {
                return true;
            }
        } else if NAMED_COLOURS
            .binary_search_by(|n| n.as_bytes().cmp(word))
            .is_ok()
        {
            return true;
        }
    }
    false
}

/// CSS named colours (CSS Color 4), sorted. `transparent` and
/// `currentcolor` are not colours of their own and are left out.
const NAMED_COLOURS: &[&str] = &[
    "aliceblue",
    "antiquewhite",
    "aqua",
    "aquamarine",
    "azure",
    "beige",
    "bisque",
    "black",
    "blanchedalmond",
    "blue",
    "blueviolet",
    "brown",
    "burlywood",
    "cadetblue",
    "chartreuse",
    "chocolate",
    "coral",
    "cornflowerblue",
    "cornsilk",
    "crimson",
    "cyan",
    "darkblue",
    "darkcyan",
    "darkgoldenrod",
    "darkgray",
    "darkgreen",
    "darkgrey",
    "darkkhaki",
    "darkmagenta",
    "darkolivegreen",
    "darkorange",
    "darkorchid",
    "darkred",
    "darksalmon",
    "darkseagreen",
    "darkslateblue",
    "darkslategray",
    "darkslategrey",
    "darkturquoise",
    "darkviolet",
    "deeppink",
    "deepskyblue",
    "dimgray",
    "dimgrey",
    "dodgerblue",
    "firebrick",
    "floralwhite",
    "forestgreen",
    "fuchsia",
    "gainsboro",
    "ghostwhite",
    "gold",
    "goldenrod",
    "gray",
    "green",
    "greenyellow",
    "grey",
    "honeydew",
    "hotpink",
    "indianred",
    "indigo",
    "ivory",
    "khaki",
    "lavender",
    "lavenderblush",
    "lawngreen",
    "lemonchiffon",
    "lightblue",
    "lightcoral",
    "lightcyan",
    "lightgoldenrodyellow",
    "lightgray",
    "lightgreen",
    "lightgrey",
    "lightpink",
    "lightsalmon",
    "lightseagreen",
    "lightskyblue",
    "lightslategray",
    "lightslategrey",
    "lightsteelblue",
    "lightyellow",
    "lime",
    "limegreen",
    "linen",
    "magenta",
    "maroon",
    "mediumaquamarine",
    "mediumblue",
    "mediumorchid",
    "mediumpurple",
    "mediumseagreen",
    "mediumslateblue",
    "mediumspringgreen",
    "mediumturquoise",
    "mediumvioletred",
    "midnightblue",
    "mintcream",
    "mistyrose",
    "moccasin",
    "navajowhite",
    "navy",
    "oldlace",
    "olive",
    "olivedrab",
    "orange",
    "orangered",
    "orchid",
    "palegoldenrod",
    "palegreen",
    "paleturquoise",
    "palevioletred",
    "papayawhip",
    "peachpuff",
    "peru",
    "pink",
    "plum",
    "powderblue",
    "purple",
    "rebeccapurple",
    "red",
    "rosybrown",
    "royalblue",
    "saddlebrown",
    "salmon",
    "sandybrown",
    "seagreen",
    "seashell",
    "sienna",
    "silver",
    "skyblue",
    "slateblue",
    "slategray",
    "slategrey",
    "snow",
    "springgreen",
    "steelblue",
    "tan",
    "teal",
    "thistle",
    "tomato",
    "turquoise",
    "violet",
    "wheat",
    "white",
    "whitesmoke",
    "yellow",
    "yellowgreen",
];

#[cfg(test)]
mod tests;
