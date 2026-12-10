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
