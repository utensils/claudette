//! Documents: self-contained HTML pages agents publish, stored as
//! insert-only versions. IO-free types shared by the store
//! (`crate::documents`), the MCP sink, the CLI IPC handler and the Tauri
//! commands. Every type serializes to the JSON those callers return.

use serde::{Deserialize, Serialize};

/// Who wrote a version and where. Callers build this from their own context
/// (bridge sink, IPC caller, GUI); it never comes from tool arguments.
///
/// Only ids are passed in. The store snapshots the repository and workspace
/// names itself, so a document keeps its provenance after those rows are
/// deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DocumentAuthor {
    /// Harness that wrote the version (`claude_code`, `codex`, `CLI`, ...).
    /// `None` means the user (a restore from the GUI).
    pub harness: Option<String>,
    pub workspace_id: Option<String>,
    /// Filled from the workspace when absent.
    pub repository_id: Option<String>,
    pub chat_session_id: Option<String>,
    pub chat_message_id: Option<String>,
}

impl DocumentAuthor {
    /// The user, with no agent context.
    pub fn user() -> Self {
        Self::default()
    }
}

/// Provenance as stored: the ids the author passed plus the names they had
/// when the version was written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentProvenance {
    pub harness: Option<String>,
    pub repository_id: Option<String>,
    pub repository_name: Option<String>,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    pub chat_session_id: Option<String>,
    pub chat_message_id: Option<String>,
}

/// How a version was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentSource {
    Mcp,
    Cli,
    Restore,
}

impl DocumentSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Cli => "cli",
            Self::Restore => "restore",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "mcp" => Some(Self::Mcp),
            "cli" => Some(Self::Cli),
            "restore" => Some(Self::Restore),
            _ => None,
        }
    }
}

/// The surfaces that create or revise content. A restore has its own
/// operation, so callers cannot claim it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteSource {
    Mcp,
    Cli,
}

impl From<WriteSource> for DocumentSource {
    fn from(s: WriteSource) -> Self {
        match s {
            WriteSource::Mcp => Self::Mcp,
            WriteSource::Cli => Self::Cli,
        }
    }
}

/// The surface and author of a content write.
/// Not `Deserialize`: authorship is never parsed from a payload (D13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WriteOrigin {
    pub source: WriteSource,
    pub author: DocumentAuthor,
}

/// A new document. Without a title, the HTML `<title>` is used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewDocument {
    pub title: Option<String>,
    pub html: String,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub change_summary: Option<String>,
}

/// A document's metadata and pointer to its current version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub current_version: u32,
    pub pinned: bool,
    pub archived: bool,
    /// Where version 1 was written.
    pub provenance: DocumentProvenance,
    pub created_at: String,
    pub updated_at: String,
}

/// One version without its HTML. Versions are never updated or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentVersion {
    pub id: String,
    pub document_id: String,
    pub number: u32,
    pub source: DocumentSource,
    /// The version a restore copied.
    pub restored_from: Option<u32>,
    pub change_summary: Option<String>,
    pub author: DocumentProvenance,
    pub byte_size: u64,
    pub word_count: u64,
    /// Remote hosts the HTML loads scripts, styles, fonts or images from,
    /// sorted, allowlisted or not.
    pub hosts: Vec<String>,
    /// The warnings computed when this version was saved.
    pub warnings: Vec<DocumentWarning>,
    pub created_at: String,
}

/// A version with its HTML and extracted visible text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentVersionContent {
    pub version: DocumentVersion,
    pub html: String,
    pub text: String,
}

/// A static-scan finding about a saved version (D6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentWarning {
    pub code: WarningCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    BlockedScriptHost,
    BlockedStylesheetHost,
    BlockedFontHost,
    BlockedImageHost,
}

/// Result of every content write (create, edit, replace, restore).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentWriteResult {
    pub document: Document,
    pub version: DocumentVersion,
    /// `claudette-doc://<id>/v<number>`.
    pub url: String,
    /// Same as `version.warnings`; always present, possibly empty.
    pub warnings: Vec<DocumentWarning>,
    /// HTML line diff from the previous version; `None` for version 1.
    pub diff_from_previous: Option<DiffStats>,
}

/// Result of a metadata, pin or archive change. Creates no version (D17).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentMetaResult {
    pub document: Document,
    /// Always empty today; present so every result has `warnings` (D6).
    pub warnings: Vec<DocumentWarning>,
}

/// One find-and-replace in an edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentEdit {
    pub old_string: String,
    pub new_string: String,
}

/// A version listed in a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictVersion {
    pub number: u32,
    pub source: DocumentSource,
    pub author: DocumentProvenance,
    pub change_summary: Option<String>,
    pub created_at: String,
}

/// `base_version` was not the current version. Nothing was saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentConflict {
    pub base_version: u32,
    pub current_version: u32,
    /// Versions after `base_version`, oldest first. Empty when the base is
    /// newer than the current version.
    pub changes_since: Vec<ConflictVersion>,
    /// HTML line diff base -> current; `None` when the base does not exist.
    pub diff: Option<DiffStats>,
    /// `"+N −M"` (U+2212), or `None` with `diff`.
    pub diff_summary: Option<String>,
}

/// Lines added and removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffStats {
    pub added: u64,
    pub removed: u64,
}

impl DiffStats {
    /// `"+N −M"`, with U+2212 as the minus (D7).
    pub fn summary(&self) -> String {
        format!("+{} \u{2212}{}", self.added, self.removed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    /// Over the extracted visible text (the review view's default).
    Text,
    /// Over the HTML source.
    Html,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffOp {
    Eq,
    Ins,
    Del,
}

/// One line of a diff. The line number for the side a row is not on is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffRow {
    pub op: DiffOp,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

/// A diff between two versions, cut to hunks with context around changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDiff {
    pub kind: DiffKind,
    pub from: u32,
    pub to: u32,
    pub stats: DiffStats,
    /// `"+N −M"`.
    pub summary: String,
    /// True when the inputs were too large for a line diff. `hunks` is then
    /// empty and `stats` counts lines as multisets (moves are ignored).
    pub too_large: bool,
    pub hunks: Vec<Vec<DiffRow>>,
    /// Lines in `from` and in `to`, so a reader can say how many unchanged
    /// lines are collapsed before the first hunk and after the last.
    #[serde(default)]
    pub old_lines: u32,
    #[serde(default)]
    pub new_lines: u32,
}

/// Which documents a search may return, relative to the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum SearchScope {
    #[default]
    All,
    /// Documents with a version written in this repository.
    Repository(String),
    /// Documents with a version written in this workspace.
    Workspace(String),
    /// Documents with a version written in this chat session.
    Session(String),
}

/// A search or list request. Every filter is optional; with no query the
/// results are most recently updated first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentSearch {
    /// Words to match in title, description, tags and visible text. The last
    /// word also matches as a prefix.
    pub query: Option<String>,
    /// Documents must carry every one of these tags (case-insensitive).
    pub tags: Vec<String>,
    pub scope: SearchScope,
    /// Documents with a version written in this repository.
    pub repository_id: Option<String>,
    /// Documents with a version written in this workspace.
    pub workspace_id: Option<String>,
    /// Documents with a version written by this harness.
    pub harness: Option<String>,
    /// RFC 3339 bounds on `updated_at`, inclusive.
    pub updated_after: Option<String>,
    pub updated_before: Option<String>,
    pub pinned: Option<bool>,
    /// `None` and `Some(false)` exclude archived documents; `Some(true)`
    /// returns only archived ones.
    pub archived: Option<bool>,
    /// Default 20, at most 200.
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// A search result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSearchHit {
    pub document: Document,
    /// Present when the search had a query.
    pub snippet: Option<SearchSnippet>,
    /// Where the current version was written, with the names recorded then.
    /// `document.provenance` is version 1's; the library shows this one, so
    /// it agrees with the filter choices ([`DocumentFacets`]).
    #[serde(default)]
    pub current: DocumentProvenance,
}

/// Plain text (never HTML) with the ranges that matched the query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSnippet {
    pub text: String,
    /// Offsets in UTF-16 code units, so `text.slice(start, end)` in JS is
    /// the matched word.
    pub ranges: Vec<MatchRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchRange {
    pub start: u32,
    pub end: u32,
}

/// Metadata change. `None` leaves a field as it is; `tags` replaces the
/// whole list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentMetaUpdate {
    pub title: Option<String>,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
}

/// Whether Claude Code's own artifacts stay available beside documents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeArtifactsMode {
    #[default]
    PreferDocuments,
    AgentChooses,
    ArtifactsOff,
}

impl ClaudeArtifactsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreferDocuments => "prefer_documents",
            Self::AgentChooses => "agent_chooses",
            Self::ArtifactsOff => "artifacts_off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "prefer_documents" => Some(Self::PreferDocuments),
            "agent_chooses" => Some(Self::AgentChooses),
            "artifacts_off" => Some(Self::ArtifactsOff),
            _ => None,
        }
    }
}

/// Why documents cannot run in this process (D18).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentsUnavailableReason {
    /// Not supported on this platform yet (Windows in v1).
    Platform,
    /// The app webview could not be hardened (macOS WebRTC switch-off).
    WebviewHardening,
}

/// What `doc_guide` returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideBundle {
    pub guide_markdown: String,
    pub theme_css: String,
    pub cdn_allowlist: Vec<String>,
}

/// A repository or workspace a document was written in, named as it was at
/// the time (documents outlive both).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentFacetEntry {
    pub id: String,
    pub name: Option<String>,
    /// For a workspace, the repository it was written in, when known.
    pub repository_id: Option<String>,
}

/// The values the library's filters can take: only those some document has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentFacets {
    pub repositories: Vec<DocumentFacetEntry>,
    pub workspaces: Vec<DocumentFacetEntry>,
    pub harnesses: Vec<String>,
    pub tags: Vec<String>,
    /// Pinned documents that are not archived.
    pub pinned_count: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_summary_uses_unicode_minus() {
        let s = DiffStats {
            added: 3,
            removed: 1,
        };
        assert_eq!(s.summary(), "+3 \u{2212}1");
    }

    #[test]
    fn search_scope_serializes_tagged() {
        let json = serde_json::to_value(SearchScope::Workspace("w1".into())).unwrap();
        assert_eq!(json, serde_json::json!({"kind": "workspace", "id": "w1"}));
        let all = serde_json::to_value(SearchScope::All).unwrap();
        assert_eq!(all, serde_json::json!({"kind": "all"}));
    }
}
