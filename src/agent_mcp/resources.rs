//! MCP resources served by the Claudette stdio server. There is one:
//! [`RICH_BLOCKS_URI`], the full rich block schemas that
//! [`super::RICH_BLOCKS_NUDGE`] points at. It is offered only while rich blocks
//! are enabled: otherwise the list is empty and a read is refused as an
//! unknown resource.
//!
//! Shapes follow the MCP 2024-11-05 revision (the one
//! [`super::protocol::MCP_PROTOCOL_VERSION`] names), "Server Features >
//! Resources": `resources/list` returns `{ resources: [{ uri, name,
//! description, mimeType }] }`, `resources/read` returns `{ contents: [{ uri,
//! mimeType, text }] }`, and an unknown URI is error `-32002` with the URI in
//! `data`.

use serde_json::{Value, json};

use super::protocol::{JsonRpcResponse, error_codes};

/// The rich block schema resource.
pub const RICH_BLOCKS_URI: &str = "claudette://rich-blocks";

/// Its body: one section per block kind with the JSON shape, limits and a
/// valid example. Tests check every [`crate::documents::blocks::BlockKind`]
/// has a section and every example passes the Rust validator.
pub const RICH_BLOCKS_RESOURCE: &str = include_str!("rich_blocks.md");

const MIME_MARKDOWN: &str = "text/markdown";

/// `resources/list`.
pub fn list_result(rich_blocks_enabled: bool) -> Value {
    let resources = if rich_blocks_enabled {
        vec![json!({
            "uri": RICH_BLOCKS_URI,
            "name": "Rich blocks",
            "description": "Full JSON schemas, limits and an example for every \
                rich block (callout, choice, decision, plan, compare, annotate, \
                code, metrics, chart, table, status).",
            "mimeType": MIME_MARKDOWN,
        })]
    } else {
        Vec::new()
    };
    json!({ "resources": resources })
}

/// `resources/templates/list`: no templates.
pub fn templates_list_result() -> Value {
    json!({ "resourceTemplates": [] })
}

/// `resources/read`.
pub fn read(id: Value, params: Option<&Value>, rich_blocks_enabled: bool) -> JsonRpcResponse {
    let Some(uri) = params.and_then(|p| p.get("uri")).and_then(Value::as_str) else {
        return JsonRpcResponse::error(id, error_codes::INVALID_PARAMS, "missing `uri`");
    };
    if rich_blocks_enabled && uri == RICH_BLOCKS_URI {
        return JsonRpcResponse::success(
            id,
            json!({
                "contents": [{
                    "uri": RICH_BLOCKS_URI,
                    "mimeType": MIME_MARKDOWN,
                    "text": RICH_BLOCKS_RESOURCE,
                }]
            }),
        );
    }
    JsonRpcResponse::error_with_data(
        id,
        error_codes::RESOURCE_NOT_FOUND,
        "Resource not found",
        json!({ "uri": uri }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::blocks::{BlockKind, validate};

    /// `## <kind>` sections of the resource, in order, with their bodies.
    fn sections() -> Vec<(&'static str, &'static str)> {
        let mut out = Vec::new();
        let mut rest = RICH_BLOCKS_RESOURCE;
        while let Some(start) = rest.find("\n## ") {
            let after = &rest[start + 4..];
            let name_end = after.find('\n').unwrap_or(after.len());
            let name = after[..name_end].trim();
            let body_end = after.find("\n## ").unwrap_or(after.len());
            out.push((name, &after[name_end..body_end]));
            rest = &after[body_end..];
        }
        out
    }

    /// The ```` ```json ```` fences in a section.
    fn examples(body: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut rest = body;
        while let Some(start) = rest.find("```json\n") {
            let after = &rest[start + 8..];
            let end = after.find("\n```").expect("unclosed json fence");
            out.push(&after[..end]);
            rest = &after[end + 4..];
        }
        out
    }

    #[test]
    fn every_block_kind_has_a_section_with_a_valid_example() {
        let sections = sections();
        for kind in BlockKind::ALL {
            let matching: Vec<_> = sections.iter().filter(|(n, _)| *n == kind.name()).collect();
            assert_eq!(
                matching.len(),
                1,
                "{RICH_BLOCKS_URI} needs exactly one `## {}` section",
                kind.name()
            );
            let examples = examples(matching[0].1);
            assert_eq!(
                examples.len(),
                1,
                "`## {}` needs one ```json example",
                kind.name()
            );
            let json: Value = serde_json::from_str(examples[0])
                .unwrap_or_else(|e| panic!("`{}` example is not JSON: {e}", kind.name()));
            if let Err(fault) = validate(kind, &json) {
                panic!(
                    "`{}` example fails the validator at `{}`: {}",
                    kind.name(),
                    fault.field,
                    fault.message
                );
            }
        }
    }

    fn section(kind: BlockKind) -> &'static str {
        sections()
            .into_iter()
            .find(|(n, _)| *n == kind.name())
            .map(|(_, body)| body)
            .unwrap_or_else(|| panic!("no `## {}` section", kind.name()))
    }

    fn ok(kind: BlockKind, json: &Value) -> bool {
        validate(kind, json).is_ok()
    }

    /// The largest `n` from `from` for which `make(n)` validates: the limit
    /// the validator enforces, measured rather than copied.
    fn max_valid(kind: BlockKind, make: impl Fn(usize) -> Value, from: usize) -> usize {
        assert!(
            ok(kind, &make(from)),
            "{} probe base is invalid",
            kind.name()
        );
        let mut n = from;
        while n < 5000 && ok(kind, &make(n + 1)) {
            n += 1;
        }
        n
    }

    /// The smallest `n` up to `upto` for which `make(n)` validates.
    fn min_valid(kind: BlockKind, make: impl Fn(usize) -> Value, upto: usize) -> usize {
        (0..=upto)
            .find(|&n| ok(kind, &make(n)))
            .unwrap_or_else(|| panic!("{} probe never validates", kind.name()))
    }

    fn texts(n: usize, s: &str) -> Vec<String> {
        (0..n).map(|i| format!("{s}{i}")).collect()
    }

    fn choice(criteria: usize, options: usize, id_len: usize) -> Value {
        let opts: Vec<Value> = (0..options)
            .map(|i| {
                json!({
                    "id": format!("{i}{}", "a".repeat(id_len.saturating_sub(1))),
                    "name": "n",
                    "cells": vec!["-"; criteria],
                })
            })
            .collect();
        json!({ "caption": "c", "criteria": texts(criteria, "k"), "options": opts })
    }

    fn plan(unit: &str, steps: usize, len: usize) -> Value {
        let key = if unit == "day" { "days" } else { "weeks" };
        let steps: Vec<Value> = (0..steps)
            .map(|_| json!({ "name": "s", "start": 0, key: len }))
            .collect();
        json!({ "caption": "c", "unit": unit, "steps": steps })
    }

    fn tiles(n: usize, series: usize) -> Vec<Value> {
        (0..n)
            .map(|_| json!({ "label": "l", "value": 1, "series": vec![1; series] }))
            .collect()
    }

    fn chart(x: usize, series: usize) -> Value {
        let s: Vec<Value> = (0..series)
            .map(|i| json!({ "name": format!("s{i}"), "values": vec![1; x] }))
            .collect();
        json!({ "type": "bar", "x": texts(x, "x"), "series": s })
    }

    fn table(columns: usize, rows: usize) -> Value {
        let cols: Vec<Value> = texts(columns, "c")
            .iter()
            .map(|k| json!({ "key": k }))
            .collect();
        json!({ "columns": cols, "rows": vec![json!({ "c0": 1 }); rows] })
    }

    /// Every limit the validator enforces for a kind, measured by probing
    /// it, paired with the kind. Changing a limit in `documents::blocks`
    /// changes the measured number.
    fn measured_limits() -> Vec<(BlockKind, &'static str, usize)> {
        use BlockKind as K;
        let a = |n: usize| "a".repeat(n);
        vec![
            (
                K::Callout,
                "text length",
                max_valid(K::Callout, |n| json!({ "kind": "ask", "text": a(n) }), 1),
            ),
            (
                K::Callout,
                "by length",
                max_valid(
                    K::Callout,
                    |n| json!({ "kind": "ask", "text": "t", "by": a(n) }),
                    1,
                ),
            ),
            (
                K::Choice,
                "criteria max",
                max_valid(K::Choice, |n| choice(n, 2, 1), 1),
            ),
            (
                K::Choice,
                "criteria min",
                min_valid(K::Choice, |n| choice(n, 2, 1), 2),
            ),
            (
                K::Choice,
                "options max",
                max_valid(K::Choice, |n| choice(1, n, 1), 2),
            ),
            (
                K::Choice,
                "options min",
                min_valid(K::Choice, |n| choice(1, n, 1), 3),
            ),
            (
                K::Choice,
                "id length",
                max_valid(K::Choice, |n| choice(1, 2, n), 1),
            ),
            (
                K::Decision,
                "rejected max",
                max_valid(
                    K::Decision,
                    |n| json!({ "decided": "d", "because": "b", "rejected": texts(n, "r") }),
                    0,
                ),
            ),
            (
                K::Decision,
                "supersedes length",
                max_valid(
                    K::Decision,
                    |n| json!({ "decided": "d", "because": "b", "supersedes": a(n) }),
                    1,
                ),
            ),
            (
                K::Plan,
                "steps max",
                max_valid(K::Plan, |n| plan("day", n, 1), 1),
            ),
            (
                K::Plan,
                "steps min",
                min_valid(K::Plan, |n| plan("day", n, 1), 2),
            ),
            (
                K::Plan,
                "days max",
                max_valid(K::Plan, |n| plan("day", 1, n), 1),
            ),
            (
                K::Plan,
                "days min",
                min_valid(K::Plan, |n| plan("day", 1, n), 2),
            ),
            (
                K::Plan,
                "weeks max",
                max_valid(K::Plan, |n| plan("week", 1, n), 1),
            ),
            (
                K::Compare,
                "labels max",
                max_valid(
                    K::Compare,
                    |n| json!({ "before": "a.txt", "after": "b.txt", "labels": texts(n, "l") }),
                    2,
                ),
            ),
            (
                K::Compare,
                "labels min",
                min_valid(
                    K::Compare,
                    |n| json!({ "before": "a.txt", "after": "b.txt", "labels": texts(n, "l") }),
                    3,
                ),
            ),
            (
                K::Annotate,
                "pins max",
                max_valid(
                    K::Annotate,
                    |n| json!({ "image": "a.png", "pins": vec![json!({ "x": 1, "y": 1, "text": "t" }); n] }),
                    1,
                ),
            ),
            (
                K::Annotate,
                "pins min",
                min_valid(
                    K::Annotate,
                    |n| json!({ "image": "a.png", "pins": vec![json!({ "x": 1, "y": 1, "text": "t" }); n] }),
                    2,
                ),
            ),
            (
                K::Annotate,
                "pin x max",
                max_valid(
                    K::Annotate,
                    |n| json!({ "image": "a.png", "pins": [{ "x": n, "y": 1, "text": "t" }] }),
                    0,
                ),
            ),
            (
                K::Code,
                "lines span",
                max_valid(K::Code, |n| json!({ "path": "a.rs", "lines": [1, n] }), 1),
            ),
            (
                K::Code,
                "commit min",
                min_valid(
                    K::Code,
                    |n| json!({ "path": "a.rs", "lines": [1, 1], "commit": a(n) }),
                    41,
                ),
            ),
            (
                K::Code,
                "commit max",
                max_valid(
                    K::Code,
                    |n| json!({ "path": "a.rs", "lines": [1, 1], "commit": a(n) }),
                    7,
                ),
            ),
            (
                K::Metrics,
                "tiles max",
                max_valid(K::Metrics, |n| json!({ "tiles": tiles(n, 1) }), 1),
            ),
            (
                K::Metrics,
                "tiles min",
                min_valid(K::Metrics, |n| json!({ "tiles": tiles(n, 1) }), 2),
            ),
            (
                K::Metrics,
                "series max",
                max_valid(K::Metrics, |n| json!({ "tiles": tiles(1, n) }), 1),
            ),
            (
                K::Metrics,
                "as_of length",
                max_valid(
                    K::Metrics,
                    |n| json!({ "tiles": tiles(1, 1), "as_of": a(n) }),
                    1,
                ),
            ),
            (
                K::Chart,
                "series max",
                max_valid(K::Chart, |n| chart(1, n), 1),
            ),
            (
                K::Chart,
                "points max",
                max_valid(K::Chart, |n| chart(n, 1), 1),
            ),
            (
                K::Chart,
                "as_of length",
                max_valid(
                    K::Chart,
                    |n| {
                        let mut c = chart(1, 1);
                        c["as_of"] = json!(a(n));
                        c
                    },
                    1,
                ),
            ),
            (
                K::Table,
                "columns max",
                max_valid(K::Table, |n| table(n, 1), 1),
            ),
            (
                K::Table,
                "rows max",
                max_valid(K::Table, |n| table(1, n), 0),
            ),
            (
                K::Table,
                "limit min",
                min_valid(
                    K::Table,
                    |n| {
                        let mut t = table(1, 1);
                        t["limit"] = json!(n);
                        t
                    },
                    2,
                ),
            ),
            (
                K::Table,
                "as_of length",
                max_valid(
                    K::Table,
                    |n| {
                        let mut t = table(1, 1);
                        t["as_of"] = json!(a(n));
                        t
                    },
                    1,
                ),
            ),
            (
                K::Status,
                "items max",
                max_valid(
                    K::Status,
                    |n| json!({ "items": vec![json!({ "name": "n", "state": "done" }); n] }),
                    1,
                ),
            ),
            (
                K::Status,
                "items min",
                min_valid(
                    K::Status,
                    |n| json!({ "items": vec![json!({ "name": "n", "state": "done" }); n] }),
                    2,
                ),
            ),
        ]
    }

    fn has_number(text: &str, n: usize) -> bool {
        let n = n.to_string();
        text.match_indices(&n).any(|(i, _)| {
            let before = text[..i].chars().next_back();
            let after = text[i + n.len()..].chars().next();
            !before.is_some_and(|c| c.is_ascii_digit())
                && !after.is_some_and(|c| c.is_ascii_digit())
        })
    }

    /// The prose cannot drift from the validator: every limit it enforces
    /// for a kind appears as a number in that kind's section.
    #[test]
    fn every_enforced_limit_appears_in_its_section() {
        let limits = measured_limits();
        for kind in BlockKind::ALL {
            assert!(
                limits.iter().any(|(k, _, _)| *k == kind),
                "no limit probes for {}",
                kind.name()
            );
        }
        for (kind, what, n) in limits {
            assert!(
                has_number(section(kind), n),
                "`## {}` does not state its {what} limit, {n}",
                kind.name()
            );
        }
    }

    /// Every top-level key the shared fixtures fail on is named in its kind's
    /// section, so a new required key cannot go undocumented.
    #[test]
    fn every_fixture_fault_key_is_named_in_its_section() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tests/fixtures/blocks");
        for kind in BlockKind::ALL {
            let raw = std::fs::read_to_string(dir.join(format!("{}.json", kind.name()))).unwrap();
            let fixtures: Value = serde_json::from_str(&raw).unwrap();
            for case in fixtures["invalid"].as_array().unwrap() {
                let field = case["field"].as_str().unwrap();
                let key = field.split(['.', '[']).next().unwrap_or("");
                if key.is_empty() {
                    continue;
                }
                assert!(
                    section(kind).contains(&format!("\"{key}\"")),
                    "`## {}` does not name `{key}` (fixture field `{field}`)",
                    kind.name()
                );
            }
        }
    }

    #[test]
    fn every_section_names_a_block_kind() {
        for (name, _) in sections() {
            assert!(
                BlockKind::from_name(name).is_some(),
                "section `## {name}` is not a block kind"
            );
        }
    }

    #[test]
    fn resource_states_the_block_limit() {
        assert!(RICH_BLOCKS_RESOURCE.contains(
            "One block per answer is the default. A decision answer may carry a callout, \
             a choice and one supporting block. Four is the ceiling."
        ));
    }

    #[test]
    fn list_offers_the_resource_only_when_enabled() {
        let on = list_result(true);
        let listed = on["resources"].as_array().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["uri"], RICH_BLOCKS_URI);
        assert_eq!(listed[0]["mimeType"], "text/markdown");
        assert!(listed[0]["name"].is_string());

        assert_eq!(list_result(false), json!({ "resources": [] }));
    }

    #[test]
    fn read_returns_the_body_only_when_enabled() {
        let params = json!({ "uri": RICH_BLOCKS_URI });
        let ok = serde_json::to_value(read(json!(1), Some(&params), true)).unwrap();
        assert_eq!(ok["result"]["contents"][0]["uri"], RICH_BLOCKS_URI);
        assert_eq!(ok["result"]["contents"][0]["mimeType"], "text/markdown");
        assert_eq!(ok["result"]["contents"][0]["text"], RICH_BLOCKS_RESOURCE);

        let off = serde_json::to_value(read(json!(2), Some(&params), false)).unwrap();
        assert!(off.get("result").is_none());
        assert_eq!(off["error"]["code"], -32002);
        assert_eq!(off["error"]["data"]["uri"], RICH_BLOCKS_URI);
    }

    #[test]
    fn read_of_an_unknown_uri_is_resource_not_found() {
        let params = json!({ "uri": "claudette://nope" });
        let r = serde_json::to_value(read(json!(3), Some(&params), true)).unwrap();
        assert_eq!(r["error"]["code"], -32002);
        assert_eq!(r["error"]["message"], "Resource not found");
        assert_eq!(r["error"]["data"]["uri"], "claudette://nope");
    }

    #[test]
    fn read_without_a_uri_is_invalid_params() {
        let r = serde_json::to_value(read(json!(4), Some(&json!({})), true)).unwrap();
        assert_eq!(r["error"]["code"], -32602);
        let r = serde_json::to_value(read(json!(5), None, true)).unwrap();
        assert_eq!(r["error"]["code"], -32602);
    }
}
