//! The eight `doc_*` tools (#1089): schemas, argument parsing and the
//! pre-checks the MCP child can make without a database. The work happens in
//! the parent through [`crate::agent_mcp::documents`]; this module only turns
//! a `tools/call` into a [`BridgePayload`] and the bridge's answer into a
//! tool result ([`reply`]).
//!
//! Identity (harness, workspace, session, chat message) never comes from
//! here: every argument struct denies unknown fields, and the payloads carry
//! no identity fields at all (D13). The bridge sink supplies it.

pub mod reply;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_mcp::protocol::BridgePayload;
use crate::agent_mcp::tools::serde_helpers::{
    has_null_array_element, null_array_element_hint, null_as_default, option_vec_or_json_string,
    vec_or_json_string,
};
use crate::documents::error::DocumentError;
use crate::documents::rules;
use crate::model::{DocumentEdit, DocumentLink, DocumentMetaUpdate, DocumentStatus};

pub const DOC_SEARCH: &str = "doc_search";
pub const DOC_GUIDE: &str = "doc_guide";
pub const DOC_CREATE: &str = "doc_create";
pub const DOC_EDIT: &str = "doc_edit";
pub const DOC_REPLACE: &str = "doc_replace";
pub const DOC_GET: &str = "doc_get";
pub const DOC_VERSIONS: &str = "doc_versions";
pub const DOC_UPDATE_META: &str = "doc_update_meta";

/// Every document tool, in the order `tools/list` shows them.
pub const NAMES: [&str; 8] = [
    DOC_SEARCH,
    DOC_GUIDE,
    DOC_CREATE,
    DOC_EDIT,
    DOC_REPLACE,
    DOC_GET,
    DOC_VERSIONS,
    DOC_UPDATE_META,
];

/// Bytes of HTML `doc_get` returns when `max_bytes` is omitted. Chosen to
/// stay inline in every harness: Claude Code moves text results over 50,000
/// characters to a file, Gemini CLI over 40,000, and Codex cuts tool output
/// to about 10,000 tokens from the middle.
pub const DEFAULT_GET_BYTES: usize = 30_000;

pub fn is_document_tool(name: &str) -> bool {
    NAMES.contains(&name)
}

/// The doc tools to pre-approve in Claude Code's `--settings`, as Claude
/// names them (`mcp__claudette__doc_*`): all eight when the `claudette` entry
/// in `mcp_config` was launched with documents enabled, else none. Turning
/// documents on in Settings is the user's consent, so the tools must not
/// prompt on every call.
///
/// Call only after [`super::progress::has_trusted_claude_entry`] accepted the
/// entry as Claudette's own; this reads only its documents gate.
pub(crate) fn claude_preapproved(mcp_config: Option<&str>) -> Vec<String> {
    use crate::agent_mcp::server::{ENV_DOCUMENTS_ENABLED, SERVER_NAME};
    let enabled = mcp_config
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .is_some_and(|c| c["mcpServers"][SERVER_NAME]["env"][ENV_DOCUMENTS_ENABLED] == "true");
    if !enabled {
        return Vec::new();
    }
    NAMES
        .iter()
        .map(|n| format!("mcp__{SERVER_NAME}__{n}"))
        .collect()
}

/// `doc_search` scope, relative to the calling chat session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocScope {
    /// Documents with a version written in this chat session.
    Session,
    /// Documents with a version written in this workspace.
    Workspace,
    /// Documents with a version written in this workspace's repository.
    Repo,
    /// Every document.
    All,
}

/// What `doc_search` looks through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocSearchKind {
    /// Documents (the default; the reply is unchanged from before `kind`).
    Documents,
    /// The decision blocks of each document's current version (#1221).
    Decisions,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocSearchArgs {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub tags: Vec<String>,
    /// Defaults to [`DocScope::Repo`].
    #[serde(default)]
    pub scope: Option<DocScope>,
    /// Defaults to [`DocSearchKind::Documents`]. The tool argument is
    /// `kind`; on the bridge it travels as `search_kind`, because `kind` is
    /// [`BridgePayload`]'s own tag.
    #[serde(
        default,
        rename(serialize = "search_kind", deserialize = "kind"),
        alias = "search_kind",
        skip_serializing_if = "Option::is_none"
    )]
    pub kind: Option<DocSearchKind>,
    /// With `kind: "decisions"` only: decisions in documents with this
    /// status. Refused for a document search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<DocumentStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocCreateArgs {
    pub title: String,
    pub html: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocEditArgs {
    pub id: String,
    pub base_version: u32,
    #[serde(deserialize_with = "vec_or_json_string")]
    pub edits: Vec<DocumentEdit>,
    pub change_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocReplaceArgs {
    pub id: String,
    pub base_version: u32,
    pub html: String,
    pub change_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocGetArgs {
    pub id: String,
    /// Omit for the current version.
    #[serde(default)]
    pub version: Option<u32>,
    /// Byte offset into the HTML; a `next_offset` from an earlier call.
    #[serde(default)]
    pub offset: Option<usize>,
    /// Defaults to [`DEFAULT_GET_BYTES`]; at most [`rules::MAX_HTML_BYTES`].
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocVersionsArgs {
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocUpdateMetaArgs {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// Replaces the whole list.
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// `draft` or `in-review`; `accepted` is recorded as a proposal.
    #[serde(default)]
    pub status: Option<DocumentStatus>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default, rename = "for")]
    pub audience: Option<String>,
    /// Replaces the whole list.
    #[serde(default)]
    pub reviewers: Option<Vec<String>>,
    /// Replaces the whole list.
    #[serde(default, deserialize_with = "option_vec_or_json_string")]
    pub links: Option<Vec<DocumentLink>>,
    #[serde(default)]
    pub supersedes: Option<String>,
}

impl DocUpdateMetaArgs {
    /// The store's update: every field but `id`.
    pub fn into_update(self) -> (String, DocumentMetaUpdate) {
        (
            self.id,
            DocumentMetaUpdate {
                title: self.title,
                description: self.description,
                tags: self.tags,
                status: self.status,
                author: self.author,
                audience: self.audience,
                reviewers: self.reviewers,
                links: self.links,
                supersedes: self.supersedes,
            },
        )
    }
}

/// `doc_guide` takes no arguments; anything passed is refused.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

/// Turn a `tools/call` into the bridge payload, or the error body to return
/// without a round trip. `name` must satisfy [`is_document_tool`].
pub fn parse(name: &str, args: Value) -> Result<BridgePayload, DocumentError> {
    // Some clients send no `arguments` for a tool without required ones.
    let args = if args.is_null() { json!({}) } else { args };
    let payload = match name {
        DOC_SEARCH => {
            let a: DocSearchArgs = from_args(name, args)?;
            if a.status.is_some() && a.kind != Some(DocSearchKind::Decisions) {
                return Err(DocumentError::Invalid {
                    field: "status",
                    message: "filters decisions only: pass kind \"decisions\" with it".into(),
                });
            }
            BridgePayload::DocSearch(a)
        }
        DOC_GUIDE => {
            let NoArgs {} = from_args(name, args)?;
            BridgePayload::DocGuide
        }
        DOC_CREATE => {
            let a: DocCreateArgs = from_args(name, args)?;
            rules::check_html(&a.html)?;
            BridgePayload::DocCreate(a)
        }
        DOC_EDIT => {
            let a: DocEditArgs = from_args(name, args)?;
            rules::check_edit_count(&a.edits)?;
            BridgePayload::DocEdit(a)
        }
        DOC_REPLACE => {
            let a: DocReplaceArgs = from_args(name, args)?;
            rules::check_html(&a.html)?;
            BridgePayload::DocReplace(a)
        }
        DOC_GET => {
            let a: DocGetArgs = from_args(name, args)?;
            if let Some(n) = a.max_bytes
                && !(1..=rules::MAX_HTML_BYTES).contains(&n)
            {
                return Err(DocumentError::Invalid {
                    field: "max_bytes",
                    message: format!("must be between 1 and {}", rules::MAX_HTML_BYTES),
                });
            }
            BridgePayload::DocGet(a)
        }
        DOC_VERSIONS => BridgePayload::DocVersions(from_args(name, args)?),
        DOC_UPDATE_META => BridgePayload::DocUpdateMeta(from_args(name, args)?),
        other => {
            return Err(DocumentError::Invalid {
                field: "name",
                message: format!("{other:?} is not a document tool"),
            });
        }
    };
    Ok(payload)
}

fn from_args<T: serde::de::DeserializeOwned>(tool: &str, args: Value) -> Result<T, DocumentError> {
    let null_array_field = match tool {
        DOC_EDIT if has_null_array_element(&args, "edits") => Some("edits"),
        DOC_UPDATE_META if has_null_array_element(&args, "links") => Some("links"),
        _ => None,
    };
    serde_json::from_value(args).map_err(|e| {
        let hint = null_array_field
            .map(null_array_element_hint)
            .unwrap_or_default();
        DocumentError::Invalid {
            field: "arguments",
            message: format!("{tool}: {e}.{hint} Check the tool's input schema and call it again."),
        }
    })
}

/// The `tools/list` entries.
pub fn definitions() -> Vec<Value> {
    let string = |description: &str| json!({ "type": "string", "description": description });
    let integer = |description: &str| json!({ "type": "integer", "description": description });
    let tags = |description: &str| json!({ "type": "array", "items": { "type": "string" }, "description": description });
    let base_version = || {
        integer(
            "The version you read (doc_get's `version`, or `version` from your last write). \
         Must equal the document's current version, or nothing is saved.",
        )
    };
    let change_summary =
        || string("What you changed and why, in one sentence (at most 255 characters).");
    let doc_id = || string("The document's id.");
    // MCP tool annotations. Codex prompts for an unannotated tool unless
    // its approval policy is `never`; these tell it the reads are read-only
    // and the content writes only add a version (history is kept) and touch
    // nothing outside Claudette.
    let read_only = || json!({ "readOnlyHint": true, "openWorldHint": false });
    let adds_a_version = || json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false });
    // Overwrites title, description or tags with no version to go back to.
    let changes_metadata = || json!({ "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false });

    vec![
        json!({
            "name": DOC_SEARCH,
            "annotations": read_only(),
            "description": "Find Claudette documents by words in their title, description, tags or \
                visible text. With no query, lists the most recently updated. Search before \
                creating a document, so you revise an existing one instead of duplicating it. \
                Results carry each document's id and current version; call doc_get for the HTML. \
                With kind \"decisions\", searches the decision blocks (cd-decision) of every \
                document's current version instead, newest first: each result has the decision, \
                its reasons, the document's status and who superseded it. Check there before \
                proposing a decision that may already be settled.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": string("Words to look for. Omit to list recent documents."),
                    "tags": tags("Only documents that carry all of these tags."),
                    "scope": {
                        "type": "string",
                        "enum": ["session", "workspace", "repo", "all"],
                        "description": "Where the documents were written: this chat session, \
                            this workspace, this repository (the default), or anywhere."
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["documents", "decisions"],
                        "description": "documents (the default) or decisions: the query then \
                            matches the decided, because, rejected and revisit_if text."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["draft", "in-review", "accepted", "superseded"],
                        "description": "With kind decisions only: decisions in documents with \
                            this status, e.g. accepted for settled decisions."
                    }
                }
            }
        }),
        json!({
            "name": DOC_GUIDE,
            "annotations": read_only(),
            "description": "Read how to write a Claudette document: the writing guide, the theme \
                stylesheet to inline, and the CDN hosts scripts, styles, fonts and images may \
                load from. Call it once before your first doc_create in a session.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": DOC_CREATE,
            "annotations": adds_a_version(),
            "description": "Publish a new Claudette document: one self-contained HTML page (inline \
                CSS and JS; external resources only from the CDN hosts doc_guide lists). The user \
                sees it beside the chat. Returns the id, version 1, its URL and any warnings. To \
                change an existing document use doc_edit or doc_replace instead.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": string("Short human title (at most 200 characters)."),
                    "html": string("The complete HTML document (at most 5,000,000 bytes)."),
                    "description": string("One or two sentences on what it is and who it is for."),
                    "tags": tags("Tags (each at most 40 characters).")
                },
                "required": ["title", "html"]
            }
        }),
        json!({
            "name": DOC_EDIT,
            "annotations": adds_a_version(),
            "description": "The preferred way to revise a document: exact find-and-replace edits \
                on its HTML, saved as a new version on top of `base_version`. Each old_string must \
                appear exactly once in the whole document (not just one doc_get page) as it stands \
                after the previous edits; copy it from doc_get's HTML and add surrounding text \
                until it is unique. Use an empty \
                new_string to delete. Edits are all or nothing. If the document moved on since \
                `base_version`, nothing is saved and the error says what changed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": doc_id(),
                    "base_version": base_version(),
                    "edits": {
                        "type": "array",
                        "description": "Replacements, applied in order (1 to 200).",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_string": string("Exact text to find; must match once."),
                                "new_string": string("Replacement text; empty deletes.")
                            },
                            "required": ["old_string", "new_string"]
                        }
                    },
                    "change_summary": change_summary()
                },
                "required": ["id", "base_version", "edits", "change_summary"]
            }
        }),
        json!({
            "name": DOC_REPLACE,
            "annotations": adds_a_version(),
            "description": "Replace a document's whole HTML, saved as a new version on top of \
                `base_version`. Prefer doc_edit for targeted changes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": doc_id(),
                    "base_version": base_version(),
                    "html": string("The complete new HTML document (at most 5,000,000 bytes)."),
                    "change_summary": change_summary()
                },
                "required": ["id", "base_version", "html", "change_summary"]
            }
        }),
        json!({
            "name": DOC_GET,
            "annotations": read_only(),
            "description": "Read a document: its metadata, current version and HTML. The HTML comes \
                as a separate text block, byte for byte, so you can copy old_string from it. Long \
                documents come in pages of 30000 bytes: while `next_offset` is set, call again \
                with `offset` set to it AND `version` set to the version the first page returned \
                (`next_call` spells out the arguments) until you have the whole HTML; an offset \
                without a version is refused, so pages never mix versions. Read every page before \
                editing: doc_edit's old_string must match exactly once in the full HTML, not just \
                in the page you read. Always read right before changing a document, and pass its \
                `current_version` as base_version.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": doc_id(),
                    "version": integer("An older version to read; omit for the current one."),
                    "offset": integer("Byte offset to start the HTML at (a previous next_offset). Default 0. Requires version."),
                    "max_bytes": integer("Most HTML bytes to return. Default 30000, at most 5000000.")
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": DOC_VERSIONS,
            "annotations": read_only(),
            "description": "List a document's versions, newest first: number, who wrote it, how \
                (mcp, cli or restore), the change summary and when.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": doc_id() },
                "required": ["id"]
            }
        }),
        json!({
            "name": DOC_UPDATE_META,
            "annotations": changes_metadata(),
            "description": "Change a document's title, description, tags, status or metadata \
                without creating a version. Lists replace the whole list; an empty string clears \
                author, for or supersedes. Status: you may set draft or in-review. Asking for \
                accepted records proposed_status = accepted and leaves the status alone, because \
                only the user accepts. superseded is never settable, and an accepted or superseded \
                document's status cannot change. Needs no base_version.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": doc_id(),
                    "title": string("New title (at most 200 characters)."),
                    "description": string("New description (at most 2000 characters)."),
                    "tags": tags("The new full list of tags."),
                    "status": {
                        "type": "string",
                        "enum": ["draft", "in-review", "accepted"],
                        "description": "draft or in-review; accepted only proposes acceptance to the user."
                    },
                    "author": string("Who wrote it, if not the agent (at most 80 characters)."),
                    "for": string("Who it is for (at most 200 characters)."),
                    "reviewers": tags("The new full list of reviewers (at most 10)."),
                    "links": {
                        "type": "array",
                        "description": "The new full list of related links (at most 10).",
                        "items": {
                            "type": "object",
                            "properties": {
                                "kind": { "type": "string", "enum": ["document", "workspace", "url"] },
                                "target": string("A document id, a path relative to the workspace, or an https:// URL."),
                                "label": string("Optional text to show.")
                            },
                            "required": ["kind", "target"]
                        }
                    },
                    "supersedes": string("Id of the document this one replaces once the user accepts it.")
                },
                "required": ["id"]
            }
        }),
    ]
}
