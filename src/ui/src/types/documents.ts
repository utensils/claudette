// Shapes returned by the `documents_*` Tauri commands. They mirror
// `src/model/document.rs`: fields keep the Rust snake_case names.

export type DocumentSource = "mcp" | "cli" | "restore";

/** Where a version was written, with the names the repository and workspace
 *  had at the time (documents outlive both). */
export interface DocumentProvenance {
  harness: string | null;
  repository_id: string | null;
  repository_name: string | null;
  workspace_id: string | null;
  workspace_name: string | null;
  chat_session_id: string | null;
  chat_message_id: string | null;
}

/** Lifecycle status (D5). Agents and the CLI set `draft` or `in-review` and
 *  may propose `accepted`; only the user accepts (`acceptDocument`), and
 *  only an accept marks another document `superseded`. */
export type DocumentStatus = "draft" | "in-review" | "accepted" | "superseded";

export type DocumentLinkKind = "document" | "workspace" | "url";

/** A related document (by id), workspace file (relative path) or
 *  `https://` page. */
export interface DocumentLink {
  kind: DocumentLinkKind;
  target: string;
  label?: string;
}

export interface DocumentRecord {
  id: string;
  title: string;
  description: string;
  tags: string[];
  current_version: number;
  pinned: boolean;
  archived: boolean;
  /** Where version 1 was written. */
  provenance: DocumentProvenance;
  created_at: string;
  updated_at: string;
  /** `draft` for documents from before statuses existed. */
  status: DocumentStatus;
  /** `accepted` when an agent or the CLI asked for acceptance. */
  proposed_status: DocumentStatus | null;
  /** Author override; fall back to `provenance.harness`. */
  author: string | null;
  /** Who the document is for. */
  for: string | null;
  reviewers: string[];
  links: DocumentLink[];
  /** Id of the document this one replaces once accepted. */
  supersedes: string | null;
  /** Id of the accepted document that replaced this one. */
  superseded_by: string | null;
  accepted_at: string | null;
  /** The version that was current when the user accepted. */
  accepted_version: number | null;
}

export type WarningCode =
  | "blocked_script_host"
  | "blocked_stylesheet_host"
  | "blocked_font_host"
  | "blocked_image_host"
  /** The publish checks (D28): advice, not a blocked state. */
  | "block_schema"
  | "raw_colour"
  | "stray_style"
  | "missing_source"
  | "code_unpinned"
  | "missing_alt"
  /** A `cd-decision` block's `supersedes` differs from the document's
   *  `supersedes` metadata. */
  | "supersedes_mismatch"
  /** The page's CSS reads a `var(--cd-…)` token, with no fallback, that it never defines. */
  | "missing_theme"
  /** A file-backed block whose file could not be stored with the version
   *  at publish; the block draws "not available in this document". */
  | "resource_unavailable";

export interface DocumentWarning {
  code: WarningCode;
  message: string;
  host?: string;
}

export interface DocumentVersion {
  id: string;
  document_id: string;
  number: number;
  source: DocumentSource;
  /** The version a restore copied. */
  restored_from: number | null;
  change_summary: string | null;
  author: DocumentProvenance;
  byte_size: number;
  word_count: number;
  hosts: string[];
  warnings: DocumentWarning[];
  created_at: string;
}

export interface DocumentVersionContent {
  version: DocumentVersion;
  html: string;
  /** Extracted visible text. */
  text: string;
}

export interface DiffStats {
  added: number;
  removed: number;
}

export interface DocumentWriteResult {
  document: DocumentRecord;
  version: DocumentVersion;
  /** `claudette-doc://<id>/v<number>`. */
  url: string;
  warnings: DocumentWarning[];
  diff_from_previous: DiffStats | null;
  /** The document was accepted and this write moved it back to `in-review`. */
  returned_to_review: boolean;
}

export interface DocumentMetaResult {
  document: DocumentRecord;
  warnings: DocumentWarning[];
  /** Set when a request for `accepted` was recorded as a proposal. */
  notice?: string;
}

export interface DocumentAcceptResult {
  document: DocumentRecord;
  /** The older document this one superseded, when it still exists. */
  superseded: DocumentRecord | null;
  warnings: DocumentWarning[];
}

export type DiffKind = "text" | "html";
export type DiffOp = "eq" | "ins" | "del";

export interface DiffRow {
  op: DiffOp;
  old_line: number | null;
  new_line: number | null;
  text: string;
}

export interface DocumentDiff {
  kind: DiffKind;
  from: number;
  to: number;
  stats: DiffStats;
  /** `+N −M` (U+2212). */
  summary: string;
  too_large: boolean;
  hunks: DiffRow[][];
  /** Lines in `from` and in `to`. */
  old_lines: number;
  new_lines: number;
}

export type SearchScope =
  | { kind: "all" }
  | { kind: "repository"; id: string }
  | { kind: "workspace"; id: string }
  | { kind: "session"; id: string };

/** A search or list request. Every field is optional; with no query the
 *  results are most recently updated first. */
export interface DocumentSearch {
  query?: string | null;
  /** The document must carry every one of these. */
  tags?: string[];
  scope?: SearchScope;
  repository_id?: string | null;
  workspace_id?: string | null;
  harness?: string | null;
  /** RFC 3339, inclusive. */
  updated_after?: string | null;
  updated_before?: string | null;
  pinned?: boolean | null;
  /** Unset or false excludes archived documents; true returns only them. */
  archived?: boolean | null;
  /** Only documents in this lifecycle status. */
  status?: DocumentStatus | null;
  /** Default 20, at most 200. */
  limit?: number | null;
  offset?: number | null;
}

/** Which decisions `listDocumentDecisions` returns. Every field is
 *  optional; results are newest first. */
export interface DocumentDecisionFilter {
  /** Words that must each appear in `decided`, `because`, `rejected` or
   *  `revisit_if` (ASCII case-insensitive). */
  query?: string | null;
  /** Only decisions in documents with this status. */
  status?: DocumentStatus | null;
  /** Only documents with a version written in this repository. */
  repository_id?: string | null;
  scope?: SearchScope;
  /** The document must carry every one of these. */
  tags?: string[];
  /** Unset or false excludes archived documents; true returns only them. */
  archived?: boolean | null;
  /** Default 50, at most 500. */
  limit?: number | null;
  offset?: number | null;
}

/** A document by id and title. */
export interface DocumentRef {
  id: string;
  title: string;
}

/** One `cd-decision` block of a document's current version. */
export interface DocumentDecision {
  document: DocumentRef;
  /** The document's status; decisions have none of their own. */
  status: DocumentStatus;
  /** The document's current version, which holds the block. */
  version: number;
  /** 0-based position among the document's decision blocks. */
  position: number;
  decided: string;
  because: string;
  rejected: string[];
  revisit_if: string | null;
  /** The block's own `supersedes`, display only. */
  supersedes: string | null;
  /** The author override, else the harness that wrote version 1. */
  written_by: string | null;
  /** When `version` was written (RFC 3339). */
  written_at: string;
  /** The accepted document that replaced this one. */
  superseded_by: DocumentRef | null;
}

export interface MatchRange {
  /** UTF-16 offsets, so `text.slice(start, end)` is the matched word. */
  start: number;
  end: number;
}

export interface SearchSnippet {
  text: string;
  ranges: MatchRange[];
}

export interface DocumentSearchHit {
  document: DocumentRecord;
  snippet: SearchSnippet | null;
  /** Where the current version was written, with the names recorded then.
   *  `document.provenance` is version 1's. */
  current: DocumentProvenance;
}

/** A repository or workspace a document was written in, named as it was
 *  at the time (documents outlive both). */
export interface DocumentFacetEntry {
  id: string;
  name: string | null;
  /** For a workspace, the repository it was written in. */
  repository_id: string | null;
}

/** The values the library's filters can take: only those some document has. */
export interface DocumentFacets {
  repositories: DocumentFacetEntry[];
  workspaces: DocumentFacetEntry[];
  harnesses: string[];
  tags: string[];
  /** Pinned documents that are not archived. */
  pinned_count: number;
}

/** A field left out stays as it is; `tags`, `reviewers` and `links` replace
 *  the whole list; an empty `author`, `for` or `supersedes` clears it.
 *  `status: "accepted"` only proposes acceptance; use `acceptDocument`. */
export interface DocumentMetaUpdate {
  title?: string;
  description?: string;
  tags?: string[];
  status?: Exclude<DocumentStatus, "superseded">;
  author?: string;
  for?: string;
  reviewers?: string[];
  links?: DocumentLink[];
  supersedes?: string;
}

export type DocumentsUnavailableReason =
  | "unsupported_platform"
  | "webrtc_not_disabled"
  | "ping_not_blocked"
  | "not_initialized";

export interface DocumentsAvailability {
  available: boolean;
  reason: DocumentsUnavailableReason | null;
}

export type DocumentChangeKind =
  | "created"
  | "edited"
  | "replaced"
  | "restored"
  | "meta";

/** Payload of the `document-changed` event. */
export interface DocumentChangedPayload {
  document_id: string;
  /** The current version after the write. */
  version: number;
  kind: DocumentChangeKind;
  chat_session_id: string | null;
  workspace_id: string | null;
}
