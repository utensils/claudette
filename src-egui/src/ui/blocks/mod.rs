//! Native rich blocks: the Claudette block kit (`components/blocks/`) drawn
//! with `egui::Painter`. A chat fence tagged with a block kind
//! (```` ```metrics ````, `chart`, `table`, `status`, `callout`, `choice`,
//! `decision`, `plan`, `compare`, `annotate`, `code`) draws as data UI when
//! a [`BlockHost`] is installed and `rich_blocks_enabled` is on; documents
//! draw their `cd-*` elements through [`document_block`].
//!
//! The schema check is the core crate's (`claudette::documents::blocks`),
//! so a block draws here exactly when the desktop app's kit would draw it.

mod chart;
mod decide;
mod files;
pub mod format;
mod frame;
pub mod geometry;
mod host;
pub mod json_repair;
pub(crate) mod loader;
mod metrics;
pub mod parse;
pub mod spec;
mod table;
pub mod table_data;
#[cfg(test)]
mod tests;

use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub use claudette::documents::blocks::BlockKind;
use claudette::documents::blocks::{Block, BlockFault, MissingJson};
use egui::{Id, Ui};
use serde_json::Value;

pub use host::{BlockHost, BlockIntent, current_host, push_intent, take_intents, with_host};
#[allow(
    unused_imports,
    reason = "public parse API, used by tests and the document pane"
)]
pub use parse::{ParseResult, parse_rich_block};
pub use spec::RichSpec;

use crate::i18n::{interpolate, word};
use crate::theme::ThemeTokens;
use frame::Source;

/// What a renderer needs besides the spec.
pub(crate) struct Draw<'a> {
    pub id: Id,
    pub kind: BlockKind,
    /// The fence body (or the document block's JSON), for View source.
    pub source: Source<'a>,
    pub host: &'a BlockHost,
    /// `Some` for a document block: the version's stored resources
    /// (`None` inside when the version has none).
    pub doc: Option<Option<&'a Value>>,
}

impl Draw<'_> {
    pub fn kind(&self) -> BlockKind {
        self.kind
    }
}

fn draw_spec(ui: &mut Ui, t: &ThemeTokens, spec: &RichSpec, d: &Draw) {
    match spec {
        RichSpec::Metrics(s) => metrics::metrics(ui, t, s, d),
        RichSpec::Status(s) => metrics::status(ui, t, s, d),
        RichSpec::Chart(s) => chart::chart(ui, t, s, d),
        RichSpec::Table(s) => table::table(ui, t, s, d),
        RichSpec::Callout(s) => decide::callout(ui, t, s),
        RichSpec::Choice(s) => decide::choice(ui, t, s, d),
        RichSpec::Decision(s) => decide::decision(ui, t, s, d),
        RichSpec::Plan(s) => decide::plan(ui, t, s, d),
        RichSpec::Code(s) => files::code(ui, t, s, d),
        RichSpec::Compare(s) => files::compare(ui, t, s, d),
        RichSpec::Annotate(s) => files::annotate(ui, t, s, d),
    }
}

/// The block kind a fence's info string names (its first word).
pub fn fence_kind(lang: &str) -> Option<BlockKind> {
    BlockKind::from_name(lang.split_whitespace().next().unwrap_or(""))
}

/// Draw a fenced code block as a rich block when `lang` is a rich kind and
/// the current host has `enabled`. Returns false when the caller must draw
/// the plain code block instead (no host, disabled, not a kind, or not a
/// block per D16).
pub fn fence(ui: &mut Ui, t: &ThemeTokens, lang: &str, source: &str, id_salt: impl Hash) -> bool {
    let Some(kind) = fence_kind(lang) else {
        return false;
    };
    let Some(host) = current_host(ui.ctx()) else {
        return false;
    };
    if !host.enabled {
        return false;
    }
    let parsed = parse::parse_cached(ui.ctx(), kind, source, !host.streaming);
    let id = ui.make_persistent_id(("rich-block", salt_hash(id_salt)));
    let src = Source {
        lang: kind.name(),
        text: source,
    };
    match &*parsed {
        ParseResult::NotABlock => false,
        ParseResult::Ok(spec) => {
            let d = Draw {
                id,
                kind,
                source: src,
                host: &host,
                doc: None,
            };
            draw_spec(ui, t, spec, &d);
            true
        }
        ParseResult::Error { .. } if host.streaming => {
            frame::skeleton(ui, t, kind);
            true
        }
        ParseResult::Error { error, .. } => {
            frame::error_frame(ui, t, kind, error, src, id);
            true
        }
    }
}

fn salt_hash(salt: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    salt.hash(&mut h);
    h.finish()
}

fn hash_value(v: &Value, h: &mut impl Hasher) {
    match v {
        Value::Null => 0u8.hash(h),
        Value::Bool(b) => (1u8, b).hash(h),
        Value::Number(n) => (2u8, n.to_string()).hash(h),
        Value::String(s) => (3u8, s).hash(h),
        Value::Array(a) => {
            (4u8, a.len()).hash(h);
            a.iter().for_each(|x| hash_value(x, h));
        }
        Value::Object(o) => {
            (5u8, o.len()).hash(h);
            for (k, x) in o {
                k.hash(h);
                hash_value(x, h);
            }
        }
    }
}

/// A document block's spec and pretty JSON, built once per distinct JSON.
#[derive(Clone)]
struct DocParsed {
    fingerprint: u64,
    spec: Option<Arc<RichSpec>>,
    pretty: Arc<String>,
}

/// Why a document's block has no JSON, in the interface language. A schema
/// fault keeps the core's English, which names JSON fields.
fn fault_text(kind: BlockKind, fault: &BlockFault) -> String {
    match &fault.missing {
        Some(MissingJson::NoData) => interpolate(
            word!("chat", "rich_block_doc_no_data"),
            &[("tag", &kind.tag())],
        ),
        Some(MissingJson::BadSrc { src }) => {
            interpolate(word!("chat", "rich_block_doc_bad_src"), &[("src", src)])
        }
        Some(MissingJson::NoScript { id }) => {
            interpolate(word!("chat", "rich_block_doc_src_missing"), &[("id", id)])
        }
        None => fault.to_string(),
    }
}

/// Draw a block extracted from a document's HTML. Valid: the block;
/// invalid or without JSON: the error frame naming the fault. `resources`
/// is the version's resources sidecar (`DocumentStore::version_resources`,
/// parsed); `None` makes every file-backed block "not available in this
/// document".
pub fn document_block(
    ui: &mut Ui,
    t: &ThemeTokens,
    block: &Block,
    resources: Option<&Value>,
    id_salt: impl Hash,
) {
    let id = ui.make_persistent_id(("doc-block", salt_hash(id_salt)));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (block.kind, block.offset).hash(&mut hasher);
    if let Some(v) = &block.json {
        hash_value(v, &mut hasher);
    }
    let fingerprint = hasher.finish();
    let cache_id = id.with("parsed");
    let cached: Option<DocParsed> = ui
        .data(|m| m.get_temp::<DocParsed>(cache_id))
        .filter(|c| c.fingerprint == fingerprint);
    let parsed = cached.unwrap_or_else(|| {
        let p = DocParsed {
            fingerprint,
            spec: match (&block.json, &block.result) {
                (Some(v), Ok(())) => Some(Arc::new(spec::build(block.kind, v))),
                _ => None,
            },
            pretty: Arc::new(
                block
                    .json
                    .as_ref()
                    .and_then(|v| serde_json::to_string_pretty(v).ok())
                    .unwrap_or_default(),
            ),
        };
        ui.data_mut(|m| m.insert_temp(cache_id, p.clone()));
        p
    });
    let host = current_host(ui.ctx()).unwrap_or(BlockHost {
        enabled: true,
        ..BlockHost::default()
    });
    let src = Source {
        lang: "json",
        text: &parsed.pretty,
    };
    match (&parsed.spec, &block.result) {
        (Some(spec), _) => {
            let d = Draw {
                id,
                kind: block.kind,
                source: src,
                host: &host,
                doc: Some(resources),
            };
            draw_spec(ui, t, spec, &d);
        }
        (None, Err(fault)) => {
            frame::error_frame(ui, t, block.kind, &fault_text(block.kind, fault), src, id)
        }
        (None, Ok(())) => frame::error_frame(
            ui,
            t,
            block.kind,
            &interpolate(
                word!("chat", "rich_block_doc_no_data"),
                &[("tag", &block.kind.tag())],
            ),
            src,
            id,
        ),
    }
}
