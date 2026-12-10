// What the viewer's metadata row shows, as plain data. Every string comes
// from an agent, so it is clipped here and drawn as text by the component.

import type { DocumentLink, DocumentRecord } from "../../../types/documents";
import { harnessLabel } from "../library/libraryModel";
import { clipText, MAX_REVIEWERS_SHOWN } from "../status/statusModel";

export interface MetaRowModel {
  author: string | null;
  audience: string | null;
  reviewers: string[];
  /** Reviewers beyond the ones shown. */
  moreReviewers: number;
  links: DocumentLink[];
}

export function metaRowModel(record: DocumentRecord): MetaRowModel {
  const author =
    record.author?.trim() || (record.provenance.harness ? harnessLabel(record.provenance.harness) : "");
  const reviewers = record.reviewers.map((r) => clipText(r)).filter((r) => r !== "");
  return {
    author: author ? clipText(author) : null,
    audience: record.for?.trim() ? clipText(record.for) : null,
    reviewers: reviewers.slice(0, MAX_REVIEWERS_SHOWN),
    moreReviewers: Math.max(0, reviewers.length - MAX_REVIEWERS_SHOWN),
    links: record.links,
  };
}

/** Whether the row has anything to show. */
export function hasMeta(record: DocumentRecord): boolean {
  const m = metaRowModel(record);
  return (
    m.author !== null ||
    m.audience !== null ||
    m.reviewers.length > 0 ||
    m.links.length > 0 ||
    record.supersedes !== null ||
    record.superseded_by !== null ||
    record.accepted_at !== null ||
    record.proposed_status === "accepted"
  );
}
