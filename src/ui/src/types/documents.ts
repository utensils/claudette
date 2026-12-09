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
}

export type WarningCode =
  | "blocked_script_host"
  | "blocked_stylesheet_host"
  | "blocked_font_host"
  | "blocked_image_host";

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
}

export interface DocumentMetaResult {
  document: DocumentRecord;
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
  /** Default 20, at most 200. */
  limit?: number | null;
  offset?: number | null;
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

/** A field left out stays as it is; `tags` replaces the whole list. */
export interface DocumentMetaUpdate {
  title?: string;
  description?: string;
  tags?: string[];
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
