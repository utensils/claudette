// Lifecycle status helpers shared by the viewer, the library and the chat
// card. Pure, so each rule has a direct test.

import type { DocumentRecord, DocumentStatus } from "../../../types/documents";

/** Lifecycle order. */
export const DOCUMENT_STATUSES: readonly DocumentStatus[] = [
  "draft",
  "in-review",
  "accepted",
  "superseded",
];

/** The locale key for a status word (`lifecycle.status_in_review`). */
export type StatusKey =
  | "lifecycle.status_draft"
  | "lifecycle.status_in_review"
  | "lifecycle.status_accepted"
  | "lifecycle.status_superseded";

export function statusKey(status: DocumentStatus): StatusKey {
  switch (status) {
    case "in-review":
      return "lifecycle.status_in_review";
    case "accepted":
      return "lifecycle.status_accepted";
    case "superseded":
      return "lifecycle.status_superseded";
    default:
      return "lifecycle.status_draft";
  }
}

/** Mark accepted is offered only for the current version of a document that
 *  is still Draft or In review. This is the one place a document becomes
 *  Accepted, so every other state and every older version gets no button. */
export function canAccept(
  record: DocumentRecord | null,
  shown: number | null,
  documentId: string,
): boolean {
  // A record left over from the previous document is never accepted as this one.
  if (record === null || shown === null || record.id !== documentId) return false;
  if (record.status !== "draft" && record.status !== "in-review") return false;
  return shown === record.current_version;
}

/** Agent-written metadata is untrusted: cap what is drawn. */
export const MAX_META_TEXT = 60;
export const MAX_REVIEWERS_SHOWN = 4;

export function clipText(text: string, max = MAX_META_TEXT): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}

/** An agent or the CLI asked for acceptance and the user has not decided. */
export function isAcceptanceProposed(record: DocumentRecord | null): boolean {
  return (
    record !== null &&
    record.proposed_status === "accepted" &&
    (record.status === "draft" || record.status === "in-review")
  );
}
