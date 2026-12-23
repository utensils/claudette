//! Rich blocks in a document: the `cd-*` custom elements, their JSON, and
//! the Rust half of the block schemas (rich blocks round two, D15). The
//! TypeScript schema draws; this one runs the publish checks. Both run the
//! shared cases in `src/tests/fixtures/blocks/<kind>.json` so they agree.
//!
//! A block's JSON comes from, in order:
//! 1. `src="#id"` naming a `<script type="application/json" id="id">`;
//! 2. a `data` attribute holding the JSON;
//! 3. for `cd-callout` only, its `kind` and `by` attributes and inner text.
//!
//! Validation follows the TypeScript parser's conventions (D18 to D20 on
//! #1211): `null` reads as absent, unknown keys are ignored, required text
//! must not be blank, lengths count UTF-16 code units like JS `.length`,
//! and a whole number written `1.0` is an integer. A failure names the
//! JSON path of the first failing value (`options[1].id`, `""` for the
//! block itself) and never repeats the value.

use std::collections::HashMap;
use std::fmt;

use serde::Serialize;
use serde_json::{Map, Value};

use super::html::{Token, decode_entities, tokenize_at};

/// The block kinds, by tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Callout,
    Choice,
    Decision,
    Plan,
    Compare,
    Annotate,
    Code,
    Metrics,
    Chart,
    Table,
    Status,
}

impl BlockKind {
    pub const ALL: [BlockKind; 11] = [
        Self::Callout,
        Self::Choice,
        Self::Decision,
        Self::Plan,
        Self::Compare,
        Self::Annotate,
        Self::Code,
        Self::Metrics,
        Self::Chart,
        Self::Table,
        Self::Status,
    ];

    /// `"callout"`, as in the fixture file name and the chat fence.
    pub fn name(self) -> &'static str {
        match self {
            Self::Callout => "callout",
            Self::Choice => "choice",
            Self::Decision => "decision",
            Self::Plan => "plan",
            Self::Compare => "compare",
            Self::Annotate => "annotate",
            Self::Code => "code",
            Self::Metrics => "metrics",
            Self::Chart => "chart",
            Self::Table => "table",
            Self::Status => "status",
        }
    }

    /// `"cd-callout"`.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Callout => "cd-callout",
            Self::Choice => "cd-choice",
            Self::Decision => "cd-decision",
            Self::Plan => "cd-plan",
            Self::Compare => "cd-compare",
            Self::Annotate => "cd-annotate",
            Self::Code => "cd-code",
            Self::Metrics => "cd-metrics",
            Self::Chart => "cd-chart",
            Self::Table => "cd-table",
            Self::Status => "cd-status",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The kind for a lower-cased tag name.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tag() == tag)
    }
}

/// Why a tag gave no JSON to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingJson {
    /// No `src`, no `data`.
    NoData,
    /// `src` is not `#id`.
    BadSrc { src: String },
    /// `src="#id"` names no JSON script in the document.
    NoScript { id: String },
}

/// Why a block's JSON is missing or does not match its schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockFault {
    /// JSON path of the first failing value, in the TypeScript parser's
    /// notation (`options[1].id`); `""` for the block as a whole.
    pub field: String,
    /// What is wrong, without the value, e.g. `is missing, expected text`.
    pub message: String,
    /// Set when there was no JSON to check, for a reader that words the
    /// fault itself. Not sent anywhere: `field` and `message` say the same
    /// in English.
    #[serde(skip)]
    pub missing: Option<MissingJson>,
}

impl BlockFault {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
            missing: None,
        }
    }

    fn missing(self, why: MissingJson) -> Self {
        Self {
            missing: Some(why),
            ..self
        }
    }
}

impl fmt::Display for BlockFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "the block {}", self.message)
        } else {
            write!(f, "{} {}", self.field, self.message)
        }
    }
}

/// Where a block's JSON was read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum JsonSource {
    /// `src="#id"`.
    Script { id: String },
    /// The `data` attribute.
    DataAttribute,
    /// `cd-callout`'s attributes and inner text.
    Attributes,
}

/// One `cd-*` block in a document.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    /// Byte offset of the tag's `<` in the HTML.
    pub offset: usize,
    /// 1-based line of the tag.
    pub line: u32,
    /// Where the JSON came from; `None` when the tag gave none.
    pub source: Option<JsonSource>,
    /// The parsed JSON; `None` when it is missing or not JSON.
    pub json: Option<Value>,
    /// The schema check of `json`.
    pub result: Result<(), BlockFault>,
}

impl Block {
    pub fn is_valid(&self) -> bool {
        self.result.is_ok()
    }
}

/// A `cd-` tag that names no block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownTag {
    /// Lower-cased tag name.
    pub tag: String,
    pub offset: usize,
    pub line: u32,
}

/// Every `cd-*` tag in a document, in document order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extraction {
    pub blocks: Vec<Block>,
    pub unknown: Vec<UnknownTag>,
}

/// Byte offsets of line starts, for offset-to-line lookups.
pub(crate) struct Lines(Vec<usize>);

impl Lines {
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, b)| *b == b'\n')
                .map(|(i, _)| i + 1),
        );
        Self(starts)
    }

    /// 1-based line of byte `offset`.
    pub(crate) fn line(&self, offset: usize) -> u32 {
        self.0.partition_point(|&s| s <= offset) as u32
    }
}

struct Pending {
    kind: BlockKind,
    offset: usize,
    attrs: Vec<(String, String)>,
    /// Inner text, for a `cd-callout` read from attributes.
    text: Option<String>,
}

/// Find every `cd-*` tag in `html`, read its JSON and validate it.
pub fn extract(html: &str) -> Extraction {
    let lines = Lines::new(html);
    let mut pending: Vec<Pending> = Vec::new();
    let mut unknown = Vec::new();
    let mut scripts: HashMap<String, &str> = HashMap::new();
    let mut json_script: Option<String> = None;
    // Index into `pending` of the open callout collecting its text, and how
    // many nested `cd-callout` start tags are open inside it.
    let mut open_callout: Option<(usize, usize)> = None;

    tokenize_at(html, |token, at| match token {
        Token::Start(tag) => {
            json_script = None;
            let name = tag.name.as_str();
            if name == "script"
                && tag
                    .attr("type")
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
                && let Some(id) = tag.attr("id")
            {
                json_script = Some(id.to_string());
            }
            if let Some(rest) = name.strip_prefix("cd-") {
                match BlockKind::from_tag(name) {
                    Some(kind) => {
                        if let Some((_, depth)) = open_callout.as_mut()
                            && kind == BlockKind::Callout
                        {
                            *depth += 1;
                        }
                        let collects = kind == BlockKind::Callout
                            && !tag.self_closing
                            && open_callout.is_none();
                        pending.push(Pending {
                            kind,
                            offset: at,
                            attrs: tag.attrs,
                            text: collects.then(String::new),
                        });
                        if collects {
                            open_callout = Some((pending.len() - 1, 0));
                        }
                    }
                    None if !rest.is_empty() => unknown.push(UnknownTag {
                        tag: name.to_string(),
                        offset: at,
                        line: lines.line(at),
                    }),
                    None => {}
                }
            }
        }
        Token::Raw { name, text } if name == "script" => {
            if let Some(id) = json_script.take() {
                scripts.entry(id).or_insert(text);
            }
        }
        Token::Text(t) => {
            if let Some((i, _)) = open_callout
                && let Some(buf) = pending[i].text.as_mut()
            {
                buf.push_str(&decode_entities(t));
            }
        }
        Token::End(name) => {
            if name == "script" {
                json_script = None;
            }
            if name == "cd-callout"
                && let Some((_, depth)) = open_callout.as_mut()
            {
                if *depth == 0 {
                    open_callout = None;
                } else {
                    *depth -= 1;
                }
            }
        }
        Token::Raw { .. } => {}
    });

    let blocks = pending
        .into_iter()
        .map(|p| resolve(p, &scripts, &lines))
        .collect();
    Extraction { blocks, unknown }
}

fn resolve(p: Pending, scripts: &HashMap<String, &str>, lines: &Lines) -> Block {
    let attr = |n: &str| {
        p.attrs
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.as_str())
    };
    let (source, json): (Option<JsonSource>, Result<Value, BlockFault>) =
        if let Some(src) = attr("src") {
            match js_trim(src).strip_prefix('#') {
                Some(id) if !id.is_empty() => (
                    Some(JsonSource::Script { id: id.to_string() }),
                    match scripts.get(id) {
                        Some(text) => parse_json(text, "src"),
                        None => Err(BlockFault::new(
                            "src",
                            "names no <script type=\"application/json\"> with that id in the \
                             document",
                        )
                        .missing(MissingJson::NoScript { id: id.to_string() })),
                    },
                ),
                _ => (
                    None,
                    Err(BlockFault::new(
                        "src",
                        "must be \"#\" followed by the id of a <script type=\"application/json\">",
                    )
                    .missing(MissingJson::BadSrc {
                        src: src.to_string(),
                    })),
                ),
            }
        } else if let Some(data) = attr("data") {
            (Some(JsonSource::DataAttribute), parse_json(data, "data"))
        } else if p.kind == BlockKind::Callout {
            let mut o = Map::new();
            if let Some(kind) = attr("kind") {
                o.insert("kind".into(), Value::String(kind.to_string()));
            }
            if let Some(by) = attr("by") {
                o.insert("by".into(), Value::String(by.to_string()));
            }
            let text = js_trim(p.text.as_deref().unwrap_or(""));
            o.insert("text".into(), Value::String(text.to_string()));
            (Some(JsonSource::Attributes), Ok(Value::Object(o)))
        } else {
            (
                None,
                Err(BlockFault::new(
                    "",
                    "has no JSON: give src=\"#id\" naming a <script type=\"application/json\">, \
                     or a data attribute",
                )
                .missing(MissingJson::NoData)),
            )
        };
    let (json, result) = match json {
        Ok(v) => {
            let r = validate(p.kind, &v);
            (Some(v), r)
        }
        Err(e) => (None, Err(e)),
    };
    Block {
        kind: p.kind,
        offset: p.offset,
        line: lines.line(p.offset),
        source,
        json,
        result,
    }
}

fn parse_json(text: &str, field: &str) -> Result<Value, BlockFault> {
    serde_json::from_str(text).map_err(|e| {
        // serde_json's message names the position, never the input.
        BlockFault::new(field, format!("is not valid JSON ({e})"))
    })
}

/// Validate a block's JSON against its kind's schema.
pub fn validate(kind: BlockKind, json: &Value) -> Result<(), BlockFault> {
    match kind {
        BlockKind::Callout => callout(json),
        BlockKind::Choice => choice(json),
        BlockKind::Decision => decision(json),
        BlockKind::Plan => plan(json),
        BlockKind::Compare => compare(json),
        BlockKind::Annotate => annotate(json),
        BlockKind::Code => code(json),
        BlockKind::Metrics => metrics(json),
        BlockKind::Chart => chart(json),
        BlockKind::Table => table(json),
        BlockKind::Status => status(json),
    }
}

// ---- Limits shared with `parse.ts` ----

pub const MAX_METRIC_TILES: usize = 4;
pub const MAX_SPARKLINE_POINTS: usize = 60;
pub const MAX_CHART_SERIES: usize = 3;
pub const MAX_CHART_POINTS: usize = 400;
pub const MAX_TABLE_COLUMNS: usize = 20;
pub const MAX_TABLE_ROWS: usize = 500;
pub const MAX_STATUS_ITEMS: usize = 100;
pub const MAX_AS_OF: usize = 40;
pub const MAX_CALLOUT_TEXT: usize = 400;
pub const MAX_CALLOUT_BY: usize = 40;
pub const MAX_CHOICE_ID: usize = 8;
pub const MAX_SUPERSEDES: usize = 64;
pub const MAX_CODE_LINES: i64 = 200;
pub const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

type R<T> = Result<T, BlockFault>;

// ---- Field helpers, after `fields.ts` ----

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn index(path: &str, i: usize) -> String {
    format!("{path}[{i}]")
}

fn describe(v: Option<&Value>) -> &'static str {
    match v {
        None => "missing",
        Some(Value::Null) => "null",
        Some(Value::Array(_)) => "a list",
        Some(Value::Object(_)) => "an object",
        Some(Value::String(s)) if js_trim(s).is_empty() => "blank",
        Some(Value::String(_)) => "text",
        Some(Value::Number(_)) => "a number",
        Some(Value::Bool(_)) => "true or false",
    }
}

fn fail<T>(path: &str, v: Option<&Value>, expected: &str) -> R<T> {
    let what = match v {
        None => "is missing".to_string(),
        Some(_) => format!("is {}", describe(v)),
    };
    Err(BlockFault::new(
        path,
        format!("{what}, expected {expected}"),
    ))
}

/// A key's value; `null` reads as absent.
fn get<'a>(o: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    o.get(key).filter(|v| !v.is_null())
}

fn obj<'a>(v: Option<&'a Value>, path: &str) -> R<&'a Map<String, Value>> {
    match v {
        Some(Value::Object(o)) => Ok(o),
        _ => fail(path, v, "an object"),
    }
}

fn list<'a>(v: Option<&'a Value>, path: &str, min: usize, max: usize) -> R<&'a Vec<Value>> {
    let Some(Value::Array(a)) = v else {
        return fail(path, v, "a list");
    };
    if a.len() < min {
        return Err(BlockFault::new(
            path,
            format!("has {} entries, expected at least {min}", a.len()),
        ));
    }
    if a.len() > max {
        return Err(BlockFault::new(
            path,
            format!("has {} entries, the most is {max}", a.len()),
        ));
    }
    Ok(a)
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Non-blank text.
fn text<'a>(v: Option<&'a Value>, path: &str) -> R<&'a str> {
    match v {
        Some(Value::String(s)) if !js_trim(s).is_empty() => Ok(s),
        _ => fail(path, v, "text"),
    }
}

fn opt_text<'a>(v: Option<&'a Value>, path: &str) -> R<Option<&'a str>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        _ => text(v, path).map(Some),
    }
}

fn max_len(s: &str, path: &str, max: usize) -> R<()> {
    let n = utf16_len(s);
    if n > max {
        return Err(BlockFault::new(
            path,
            format!("is {n} characters, the most is {max}"),
        ));
    }
    Ok(())
}

/// Text or a finite number, kept as display text.
fn label(v: Option<&Value>, path: &str) -> R<String> {
    match v {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => {
            Ok(js_number(n.as_f64().unwrap_or(0.0)))
        }
        _ => fail(path, v, "text or a number"),
    }
}

/// `String(n)` in JS for the numbers a block holds.
/// JS `String(n)` for a finite number (ECMA-262 Number::toString): the
/// shortest round-trip digits, in plain notation for exponents from -6 to
/// 20 and in `1.5e-7` form outside them. `-0` prints as `0`.
pub(crate) fn js_number(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    if !n.is_finite() {
        return if n.is_nan() {
            "NaN".into()
        } else if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let sign = if n < 0.0 { "-" } else { "" };
    // Rust's `{:e}` is the shortest round-trip form: `d.ddde±x`.
    let sci = format!("{:e}", n.abs());
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    // The value is 0.digits × 10^point.
    let point = exp.parse::<i32>().unwrap_or(0) + 1;
    let body = if k <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - k) as usize))
    } else if 0 < point && point <= 21 {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let e = point - 1;
        let e = if e >= 0 {
            format!("+{e}")
        } else {
            e.to_string()
        };
        if k == 1 {
            format!("{digits}e{e}")
        } else {
            format!("{}.{}e{e}", &digits[..1], &digits[1..])
        }
    };
    format!("{sign}{body}")
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Whitespace as JS `String.prototype.trim` sees it: Rust's set without
/// U+0085, plus U+FEFF.
fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

/// JS `s.trim()`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

fn num(v: Option<&Value>, path: &str) -> R<f64> {
    match v.and_then(Value::as_f64) {
        Some(n) if n.is_finite() => Ok(n),
        _ => fail(path, v, "a number"),
    }
}

/// A whole number, `1.0` included (JS `Number.isInteger`).
fn int(v: Option<&Value>, path: &str, expected: &str) -> R<i64> {
    match v.and_then(Value::as_f64) {
        // `Number.isInteger`, within the safe range as the TS `int` caps it.
        Some(n) if n.is_finite() && n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER => Ok(n as i64),
        _ => fail(path, v, expected),
    }
}

fn int_in(v: Option<&Value>, path: &str, lo: i64, hi: i64) -> R<i64> {
    let expected = format!("a whole number from {lo} to {hi}");
    let n = int(v, path, &expected)?;
    if n < lo || n > hi {
        return fail(path, v, &expected);
    }
    Ok(n)
}

fn opt_bool(v: Option<&Value>, path: &str) -> R<Option<bool>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => fail(path, v, "true or false"),
    }
}

fn one_of<'a>(v: Option<&'a Value>, path: &str, allowed: &[&str]) -> R<&'a str> {
    match v {
        Some(Value::String(s)) if allowed.contains(&s.as_str()) => Ok(s),
        _ => fail(
            path,
            v,
            &format!(
                "one of {}",
                allowed
                    .iter()
                    .map(|a| format!("\"{a}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
    }
}

fn opt_one_of<'a>(v: Option<&'a Value>, path: &str, allowed: &[&str]) -> R<Option<&'a str>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        _ => one_of(v, path, allowed).map(Some),
    }
}

fn texts(v: Option<&Value>, path: &str, min: usize, max: usize) -> R<usize> {
    let a = list(v, path, min, max)?;
    for (i, item) in a.iter().enumerate() {
        text(Some(item), &index(path, i))?;
    }
    Ok(a.len())
}

/// Whether `s` reads as a URL: `scheme://`, `data:`, `file:` or `mailto:`.
pub fn looks_like_url(s: &str) -> bool {
    let t = js_trim(s);
    let lower = t.to_ascii_lowercase();
    if ["data:", "file:", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return true;
    }
    match t.find("://") {
        Some(p) if p > 0 => {
            let scheme = &t.as_bytes()[..p];
            scheme[0].is_ascii_alphabetic()
                && scheme
                    .iter()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
        }
        _ => false,
    }
}

/// Why a workspace path is refused (`sourcePath.ts`), or `None`.
pub fn path_problem(path: &str) -> Option<&'static str> {
    let t = js_trim(path);
    if t.is_empty() {
        return Some("is empty");
    }
    if t.contains('\0') {
        return Some("contains an invalid character");
    }
    if looks_like_url(t) {
        return Some("is a URL; use a path inside the workspace");
    }
    let n = t.replace('\\', "/");
    let b = n.as_bytes();
    if n.starts_with('/')
        || n.starts_with('~')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
    {
        return Some("is absolute; use a path relative to the workspace");
    }
    if n.split('/').any(|s| s == "..") {
        return Some("leaves the workspace (\"..\")");
    }
    None
}

/// A workspace-relative path.
fn path(v: Option<&Value>, at: &str) -> R<String> {
    let s = match v {
        Some(Value::String(s)) => js_trim(s),
        _ => return fail(at, v, "a path inside the workspace"),
    };
    if let Some(problem) = path_problem(s) {
        return Err(BlockFault::new(at, problem));
    }
    Ok(s.to_string())
}

pub(crate) fn is_image_path(p: &str) -> bool {
    p.rsplit_once('.')
        .is_some_and(|(_, ext)| IMAGE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// 7 to 40 hex digits.
fn commit(v: Option<&Value>, path: &str) -> R<()> {
    match v {
        Some(Value::String(s))
            if (7..=40).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit()) =>
        {
            Ok(())
        }
        _ => fail(path, v, "a commit hash of 7 to 40 hex digits"),
    }
}

/// A `source` label: shown, never fetched, so not a URL.
fn source_label(v: Option<&Value>, path: &str) -> R<()> {
    if let Some(s) = opt_text(v, path)?
        && looks_like_url(s)
    {
        return Err(BlockFault::new(
            path,
            "looks like a URL; a source is a label that is shown, never fetched",
        ));
    }
    Ok(())
}

fn as_of(o: &Map<String, Value>) -> R<()> {
    if let Some(s) = opt_text(get(o, "as_of"), "as_of")? {
        max_len(s, "as_of", MAX_AS_OF)?;
    }
    Ok(())
}

/// `[from, to]`: 1-based, `from <= to`.
fn range(v: Option<&Value>, path: &str) -> R<(i64, i64)> {
    let a = list(v, path, 2, 2)?;
    let expected = "a whole number from 1";
    let from = int(a.first(), &index(path, 0), expected)?;
    let to = int(a.get(1), &index(path, 1), expected)?;
    if from < 1 {
        return fail(&index(path, 0), a.first(), expected);
    }
    if to < 1 {
        return fail(&index(path, 1), a.get(1), expected);
    }
    if from > to {
        return Err(BlockFault::new(index(path, 1), "is before the start"));
    }
    Ok((from, to))
}

// ---- Schemas ----

fn callout(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    one_of(get(o, "kind"), "kind", &["ask", "risk", "note", "caveat"])?;
    max_len(text(get(o, "text"), "text")?, "text", MAX_CALLOUT_TEXT)?;
    if let Some(by) = opt_text(get(o, "by"), "by")? {
        max_len(by, "by", MAX_CALLOUT_BY)?;
    }
    Ok(())
}

fn choice(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    text(get(o, "caption"), "caption")?;
    let criteria = texts(get(o, "criteria"), "criteria", 1, 8)?;
    let options = list(get(o, "options"), "options", 2, 4)?;
    let mut ids: Vec<&str> = Vec::new();
    let mut recommended = false;
    for (i, raw) in options.iter().enumerate() {
        let p = index("options", i);
        let opt = obj(Some(raw), &p)?;
        let id_path = join(&p, "id");
        let id = text(get(opt, "id"), &id_path)?;
        max_len(id, &id_path, MAX_CHOICE_ID)?;
        if ids.contains(&id) {
            return Err(BlockFault::new(id_path, "is used by an earlier option"));
        }
        ids.push(id);
        text(get(opt, "name"), &join(&p, "name"))?;
        let cells_path = join(&p, "cells");
        let cells = texts(get(opt, "cells"), &cells_path, 0, usize::MAX)?;
        if cells != criteria {
            return Err(BlockFault::new(
                cells_path,
                format!("has {cells} entries, expected {criteria} (one per criterion)"),
            ));
        }
        let rec_path = join(&p, "recommended");
        if opt_bool(get(opt, "recommended"), &rec_path)? == Some(true) {
            if recommended {
                return Err(BlockFault::new(
                    rec_path,
                    "is set on an earlier option; at most one option is recommended",
                ));
            }
            recommended = true;
        }
    }
    Ok(())
}

fn decision(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    text(get(o, "decided"), "decided")?;
    text(get(o, "because"), "because")?;
    if get(o, "rejected").is_some() {
        texts(get(o, "rejected"), "rejected", 0, 6)?;
    }
    opt_text(get(o, "revisit_if"), "revisit_if")?;
    if let Some(id) = opt_text(get(o, "supersedes"), "supersedes")? {
        max_len(id, "supersedes", MAX_SUPERSEDES)?;
    }
    Ok(())
}

fn plan(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    text(get(o, "caption"), "caption")?;
    let unit = one_of(get(o, "unit"), "unit", &["day", "week"])?;
    let (own, own_max, other) = if unit == "day" {
        ("days", 14, "weeks")
    } else {
        ("weeks", 12, "days")
    };
    let steps = list(get(o, "steps"), "steps", 1, 12)?;
    let mut visible = false;
    for (i, raw) in steps.iter().enumerate() {
        let p = index("steps", i);
        let step = obj(Some(raw), &p)?;
        text(get(step, "name"), &join(&p, "name"))?;
        let start_path = join(&p, "start");
        match get(step, "start") {
            Some(Value::String(s)) if WEEKDAYS.contains(&s.as_str()) => {
                if unit != "day" {
                    return Err(BlockFault::new(
                        start_path,
                        "is a weekday, which needs unit \"day\"",
                    ));
                }
            }
            s @ Some(Value::Number(_)) => {
                let expected = "a whole number from 0";
                if int(s, &start_path, expected)? < 0 {
                    return fail(&start_path, s, expected);
                }
            }
            s => {
                return fail(
                    &start_path,
                    s,
                    "a whole number from 0, or a weekday (Mon to Sun)",
                );
            }
        }
        if get(step, other).is_some() {
            return Err(BlockFault::new(
                join(&p, other),
                format!("does not apply to unit \"{unit}\"; use \"{own}\""),
            ));
        }
        int_in(get(step, own), &join(&p, own), 1, own_max)?;
        let vis_path = join(&p, "visible");
        if opt_bool(get(step, "visible"), &vis_path)? == Some(true) {
            if visible {
                return Err(BlockFault::new(
                    vis_path,
                    "is set on an earlier step; at most one step is visible",
                ));
            }
            visible = true;
        }
    }
    Ok(())
}

fn compare(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    let before = path(get(o, "before"), "before")?;
    let after = path(get(o, "after"), "after")?;
    if is_image_path(&before) != is_image_path(&after) {
        return Err(BlockFault::new(
            "after",
            "must be the same kind of file as before: both images (png, jpg, jpeg, gif, webp) \
             or both text",
        ));
    }
    for key in ["labels", "alt"] {
        if get(o, key).is_some() {
            texts(get(o, key), key, 2, 2)?;
        }
    }
    opt_one_of(get(o, "mode"), "mode", &["side", "slider"])?;
    Ok(())
}

fn annotate(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    path(get(o, "image"), "image")?;
    opt_text(get(o, "alt"), "alt")?;
    let pins = list(get(o, "pins"), "pins", 1, 12)?;
    for (i, raw) in pins.iter().enumerate() {
        let p = index("pins", i);
        let pin = obj(Some(raw), &p)?;
        for axis in ["x", "y"] {
            let ap = join(&p, axis);
            let n = num(get(pin, axis), &ap)?;
            if !(0.0..=100.0).contains(&n) {
                return fail(&ap, get(pin, axis), "a number from 0 to 100");
            }
        }
        text(get(pin, "text"), &join(&p, "text"))?;
    }
    Ok(())
}

fn code(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    path(get(o, "path"), "path")?;
    if get(o, "commit").is_some() {
        commit(get(o, "commit"), "commit")?;
    }
    let (from, to) = range(get(o, "lines"), "lines")?;
    if to - from + 1 > MAX_CODE_LINES {
        return Err(BlockFault::new(
            "lines[1]",
            format!(
                "makes the range {} lines, the most is {MAX_CODE_LINES}",
                to - from + 1
            ),
        ));
    }
    if get(o, "highlight").is_some() {
        let (hf, ht) = range(get(o, "highlight"), "highlight")?;
        if hf < from {
            return Err(BlockFault::new("highlight[0]", "is outside lines"));
        }
        if ht > to {
            return Err(BlockFault::new("highlight[1]", "is outside lines"));
        }
    }
    if let Some(d) = get(o, "diff") {
        let d = obj(Some(d), "diff")?;
        commit(get(d, "from"), "diff.from")?;
    }
    Ok(())
}

/// What [`items_of`] finds: the list, its path, and the enclosing object.
type ItemsOf<'a> = (
    Option<&'a Value>,
    &'static str,
    Option<&'a Map<String, Value>>,
);

/// A bare list or `{ <key>: [...] }`: the list, its path, and the object.
fn items_of<'a>(v: &'a Value, keys: &[&'static str]) -> R<ItemsOf<'a>> {
    if v.is_array() {
        return Ok((Some(v), "items", None));
    }
    let o = obj(Some(v), "")?;
    let present: Vec<&'static str> = keys
        .iter()
        .copied()
        .filter(|k| get(o, k).is_some())
        .collect();
    match present.as_slice() {
        [] => Ok((None, keys[0], Some(o))),
        [one] => Ok((get(o, one), one, Some(o))),
        [first, _, ..] => Err(BlockFault::new(
            *first,
            format!("give {} or {}, not both", keys[0], keys[1]),
        )),
    }
}

fn metrics(v: &Value) -> R<()> {
    // The object form takes `tiles` (round two) or `items` (today's).
    let (items, at, root) = items_of(v, &["tiles", "items"])?;
    for (i, raw) in list(items, at, 1, MAX_METRIC_TILES)?.iter().enumerate() {
        let p = index(at, i);
        let t = obj(Some(raw), &p)?;
        text(get(t, "label"), &join(&p, "label"))?;
        label(t.get("value"), &join(&p, "value"))?;
        if get(t, "delta").is_some() {
            label(get(t, "delta"), &join(&p, "delta"))?;
        }
        opt_one_of(
            get(t, "tone"),
            &join(&p, "tone"),
            &["better", "worse", "neutral"],
        )?;
        if get(t, "series").is_some() {
            numbers(
                get(t, "series"),
                &join(&p, "series"),
                1,
                MAX_SPARKLINE_POINTS,
            )?;
        }
    }
    if let Some(o) = root {
        opt_text(get(o, "caption"), "caption")?;
        source_label(get(o, "source"), "source")?;
        as_of(o)?;
    }
    Ok(())
}

fn numbers(v: Option<&Value>, path: &str, min: usize, max: usize) -> R<usize> {
    let a = list(v, path, min, max)?;
    for (i, n) in a.iter().enumerate() {
        num(Some(n), &index(path, i))?;
    }
    Ok(a.len())
}

fn chart(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    one_of(get(o, "type"), "type", &["bar", "line"])?;
    let xs = list(get(o, "x"), "x", 1, MAX_CHART_POINTS)?;
    let x: Vec<String> = xs
        .iter()
        .enumerate()
        .map(|(i, v)| label(Some(v), &index("x", i)))
        .collect::<R<_>>()?;
    let series = list(get(o, "series"), "series", 1, MAX_CHART_SERIES)?;
    if x.len() * series.len() > MAX_CHART_POINTS {
        return Err(BlockFault::new(
            "series",
            format!(
                "has {} points in all, the most is {MAX_CHART_POINTS}",
                x.len() * series.len()
            ),
        ));
    }
    for (i, raw) in series.iter().enumerate() {
        let p = index("series", i);
        let s = obj(Some(raw), &p)?;
        let vp = join(&p, "values");
        let n = numbers(get(s, "values"), &vp, 0, MAX_CHART_POINTS)?;
        if n != x.len() {
            return Err(BlockFault::new(
                vp,
                format!("has {n} values, expected {} (one per x)", x.len()),
            ));
        }
        text(get(s, "name"), &join(&p, "name"))?;
        opt_text(get(s, "unit"), &join(&p, "unit"))?;
    }
    if let Some(h) = get(o, "highlight") {
        let h = obj(Some(h), "highlight")?;
        let target = label(h.get("x"), "highlight.x")?;
        if !x.contains(&target) {
            return fail("highlight.x", h.get("x"), "one of the x values");
        }
        opt_text(get(h, "label"), "highlight.label")?;
    }
    opt_text(get(o, "caption"), "caption")?;
    opt_text(get(o, "title"), "title")?;
    source_label(get(o, "source"), "source")?;
    as_of(o)
}

fn cell(v: Option<&Value>, path: &str) -> R<()> {
    match v {
        None | Some(Value::Null | Value::String(_) | Value::Bool(_)) => Ok(()),
        Some(Value::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => Ok(()),
        _ => fail(path, v, "text, a number, true/false or null"),
    }
}

fn table(v: &Value) -> R<()> {
    let o = obj(Some(v), "")?;
    let columns = list(get(o, "columns"), "columns", 1, MAX_TABLE_COLUMNS)?;
    let mut keys: Vec<&str> = Vec::new();
    for (i, raw) in columns.iter().enumerate() {
        let p = index("columns", i);
        let c = obj(Some(raw), &p)?;
        let kp = join(&p, "key");
        let key = text(get(c, "key"), &kp)?;
        if keys.contains(&key) {
            return Err(BlockFault::new(kp, "is used twice"));
        }
        keys.push(key);
        opt_text(get(c, "label"), &join(&p, "label"))?;
        opt_text(get(c, "unit"), &join(&p, "unit"))?;
        opt_bool(get(c, "mono"), &join(&p, "mono"))?;
        opt_one_of(get(c, "align"), &join(&p, "align"), &["left", "right"])?;
        opt_one_of(
            get(c, "tone"),
            &join(&p, "tone"),
            &["higher-is-better", "lower-is-better"],
        )?;
    }
    let rows = get(o, "rows");
    let rows_from_file = match get(o, "source") {
        None => false,
        Some(Value::String(_)) => {
            if rows.is_some() {
                return Err(BlockFault::new(
                    "source",
                    "is a file and rows are inline: give rows or a source path, not both",
                ));
            }
            path(get(o, "source"), "source")?;
            true
        }
        Some(Value::Object(s)) => {
            text(get(s, "label"), "source.label")?;
            source_label(get(s, "label"), "source.label")?;
            false
        }
        other => return fail("source", other, "a path, or { \"label\": text }"),
    };
    if !rows_from_file {
        let rows = list(rows, "rows", 0, MAX_TABLE_ROWS)?;
        for (i, raw) in rows.iter().enumerate() {
            let p = index("rows", i);
            let r = obj(Some(raw), &p)?;
            for key in &keys {
                cell(r.get(*key), &join(&p, key))?;
            }
        }
    }
    if let Some(s) = get(o, "sort") {
        let s = obj(Some(s), "sort")?;
        let key = text(get(s, "key"), "sort.key")?;
        if !keys.contains(&key) {
            return fail("sort.key", get(s, "key"), "one of the column keys");
        }
        opt_one_of(get(s, "dir"), "sort.dir", &["asc", "desc"])?;
    }
    if let Some(limit) = get(o, "limit") {
        // `Number.isInteger(limit) && limit >= 1`, uncapped as in parse.ts.
        let n = num(Some(limit), "limit")?;
        if n.fract() != 0.0 || n < 1.0 {
            return fail("limit", Some(limit), "a whole number above 0");
        }
    }
    opt_text(get(o, "caption"), "caption")?;
    as_of(o)
}

fn status(v: &Value) -> R<()> {
    let (items, at, root) = items_of(v, &["items"])?;
    for (i, raw) in list(items, at, 1, MAX_STATUS_ITEMS)?.iter().enumerate() {
        let p = index(at, i);
        let s = obj(Some(raw), &p)?;
        text(get(s, "name"), &join(&p, "name"))?;
        text(get(s, "state"), &join(&p, "state"))?;
        if get(s, "meta").is_some() {
            label(get(s, "meta"), &join(&p, "meta"))?;
        }
    }
    if let Some(o) = root {
        opt_text(get(o, "caption"), "caption")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
