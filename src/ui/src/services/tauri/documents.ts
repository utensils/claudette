import { invoke } from "@tauri-apps/api/core";
import type {
  DiffKind,
  DocumentAcceptResult,
  DocumentDecision,
  DocumentDecisionFilter,
  DocumentDiff,
  DocumentFacets,
  DocumentMetaResult,
  DocumentMetaUpdate,
  DocumentRecord,
  DocumentSearch,
  DocumentSearchHit,
  DocumentVersion,
  DocumentVersionContent,
  DocumentWriteResult,
  DocumentsAvailability,
} from "../../types/documents";

/** Emitted after every document write: agent tools, the CLI, and the GUI. */
export const DOCUMENT_CHANGED_EVENT = "document-changed";

/** Whether this machine can show documents, and why not. */
export function getDocumentsAvailability(): Promise<DocumentsAvailability> {
  return invoke("documents_availability");
}

/** Search or list documents; most recently updated first without a query. */
export function searchDocuments(query: DocumentSearch): Promise<DocumentSearchHit[]> {
  return invoke("documents_search", { query });
}

/** How many documents `searchDocuments` would find with no limit. */
export function countDocuments(query: DocumentSearch): Promise<number> {
  return invoke("documents_count", { query });
}

/** The values the library's filters offer: only those the shown documents
 *  have (archived ones when `archived`, the rest otherwise). */
export function getDocumentFacets(archived = false): Promise<DocumentFacets> {
  return invoke("documents_facets", { archived });
}

/** The decisions of every document's current version, newest first. */
export function listDocumentDecisions(
  filter: DocumentDecisionFilter = {},
): Promise<DocumentDecision[]> {
  return invoke("documents_decisions", { filter });
}

export function getDocument(id: string): Promise<DocumentRecord> {
  return invoke("documents_get", { id });
}

/** One version with its HTML and text; no number means the current one. */
export function getDocumentVersion(
  id: string,
  number: number | null = null,
): Promise<DocumentVersionContent> {
  return invoke("documents_get_version", { id, number });
}

/** Every version, newest first, without HTML. */
export function listDocumentVersions(id: string): Promise<DocumentVersion[]> {
  return invoke("documents_versions", { id });
}

export function diffDocumentVersions(
  id: string,
  from: number,
  to: number,
  kind: DiffKind,
): Promise<DocumentDiff> {
  return invoke("documents_diff", { id, from, to, kind });
}

/** Copy version `number` into a new current version, authored by the user.
 *  `baseVersion` is the version the user saw as current. */
export function restoreDocumentVersion(
  id: string,
  number: number,
  baseVersion: number,
): Promise<DocumentWriteResult> {
  return invoke("documents_restore", { id, number, baseVersion });
}

export function setDocumentPinned(id: string, pinned: boolean): Promise<DocumentMetaResult> {
  return invoke("documents_set_pinned", { id, pinned });
}

export function setDocumentArchived(id: string, archived: boolean): Promise<DocumentMetaResult> {
  return invoke("documents_set_archived", { id, archived });
}

/** Title, description, tags, status or metadata; creates no version. Status
 *  follows the agent rules: `accepted` is only proposed. */
export function updateDocumentMeta(
  id: string,
  update: DocumentMetaUpdate,
): Promise<DocumentMetaResult> {
  return invoke("documents_update_meta", { id, update });
}

/** The user accepts the document (from `draft` or `in-review`).
 *  `expectedVersion` is the version the user is viewing; if another version
 *  became current since, the call fails with a version conflict and nothing
 *  changes. When the document supersedes another, that one becomes
 *  `superseded` in the same step. */
export function acceptDocument(
  id: string,
  expectedVersion: number,
): Promise<DocumentAcceptResult> {
  return invoke("documents_accept", { id, expectedVersion });
}

/** The file name a save dialog should offer, e.g. `weekly-report-v3.html`. */
export function getDocumentExportFileName(
  id: string,
  number: number | null = null,
): Promise<string> {
  return invoke("documents_export_file_name", { id, number });
}

/** Write the version, with the meta CSP, to `path`. */
export function exportDocumentHtml(
  id: string,
  number: number | null,
  path: string,
): Promise<void> {
  return invoke("documents_export_html", { id, number, path });
}

/** Open the version, with the meta CSP, in the default browser. */
export function openDocumentInBrowser(
  id: string,
  number: number | null = null,
): Promise<void> {
  return invoke("documents_open_in_browser", { id, number });
}
