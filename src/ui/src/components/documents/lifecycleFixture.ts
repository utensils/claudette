// Test fixture: the lifecycle fields of a document from before statuses
// existed, as the backend reads it (draft, no metadata).
import type { DocumentRecord } from "../../types/documents";

type Lifecycle = Pick<
  DocumentRecord,
  | "status"
  | "proposed_status"
  | "author"
  | "for"
  | "reviewers"
  | "links"
  | "supersedes"
  | "superseded_by"
  | "accepted_at"
  | "accepted_version"
>;

export const DRAFT_LIFECYCLE: Lifecycle = {
  status: "draft",
  proposed_status: null,
  author: null,
  for: null,
  reviewers: [],
  links: [],
  supersedes: null,
  superseded_by: null,
  accepted_at: null,
  accepted_version: null,
};
