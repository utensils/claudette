//! `parseRichBlock`: the fence body to a typed spec, an error naming the
//! field, or "not a block" (D16). The schema check is the core crate's
//! [`validate`], the Rust twin of the TypeScript parsers that both run the
//! shared fixtures in `src/tests/fixtures/blocks/`.

use std::sync::Arc;

use claudette::documents::blocks::{BlockKind, validate};
use serde_json::Value;

use super::json_repair::repair_json;
use super::spec::{RichSpec, build, is_block_object};

#[derive(Debug, Clone, PartialEq)]
pub enum ParseResult {
    Ok(RichSpec),
    /// `field` is the JSON path of the failing value ("" for the block).
    Error {
        error: String,
        field: String,
    },
    /// Not a block at all: the chat draws the plain code block.
    NotABlock,
}

/// Kinds added in round two: an older transcript may hold one as code.
fn is_new_kind(kind: BlockKind) -> bool {
    !matches!(
        kind,
        BlockKind::Metrics | BlockKind::Chart | BlockKind::Table | BlockKind::Status
    )
}

/// Kinds no one tags real code with: a body that opens like an object but
/// fails to parse is a broken block, not code.
fn is_never_code(kind: BlockKind) -> bool {
    matches!(
        kind,
        BlockKind::Callout
            | BlockKind::Choice
            | BlockKind::Decision
            | BlockKind::Compare
            | BlockKind::Annotate
    )
}

/// Parse and validate a fence body. `repair` tries [`repair_json`] on a body
/// that is not valid JSON; it is off while a block is still streaming, where
/// an unfinished body would be "repaired" into a truncated block.
pub fn parse_rich_block(kind: BlockKind, source: &str, repair: bool) -> ParseResult {
    let data = match serde_json::from_str::<Value>(source) {
        Ok(v) => v,
        Err(e) => {
            let repaired = repair
                .then(|| repair_json(source))
                .flatten()
                .and_then(|r| serde_json::from_str::<Value>(&r).ok());
            match repaired {
                Some(v) => v,
                None => {
                    let looks_like_object = source.trim_start().starts_with('{');
                    if is_new_kind(kind) && !(is_never_code(kind) && looks_like_object) {
                        return ParseResult::NotABlock;
                    }
                    return ParseResult::Error {
                        error: format!("Not valid JSON: {e}"),
                        field: String::new(),
                    };
                }
            }
        }
    };
    if (kind == BlockKind::Code && !is_block_object(&data, "path"))
        || (kind == BlockKind::Plan && !is_block_object(&data, "steps"))
    {
        return ParseResult::NotABlock;
    }
    match validate(kind, &data) {
        Ok(()) => ParseResult::Ok(build(kind, &data)),
        Err(f) => ParseResult::Error {
            error: f.to_string(),
            field: f.field,
        },
    }
}

#[derive(Default)]
struct Parser;

impl egui::cache::ComputerMut<(BlockKind, &str, bool), Arc<ParseResult>> for Parser {
    fn compute(&mut self, (kind, source, repair): (BlockKind, &str, bool)) -> Arc<ParseResult> {
        Arc::new(parse_rich_block(kind, source, repair))
    }
}

/// [`parse_rich_block`], cached across frames while the block stays drawn.
pub fn parse_cached(
    ctx: &egui::Context,
    kind: BlockKind,
    source: &str,
    repair: bool,
) -> Arc<ParseResult> {
    ctx.memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Arc<ParseResult>, Parser>>()
            .get((kind, source, repair))
            .clone()
    })
}
