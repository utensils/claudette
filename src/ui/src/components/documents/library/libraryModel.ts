import type {
  DocumentFacetEntry,
  DocumentFacets,
  DocumentProvenance,
  MatchRange,
} from "../../../types/documents";
import type { DocumentsFilters } from "../../../stores/slices/documentsSlice";
import { DEFAULT_DOCUMENTS_FILTERS } from "../../../stores/slices/documentsSlice";

export interface TextSegment {
  text: string;
  match: boolean;
}

/**
 * Split snippet text into plain and matched runs from the core's ranges
 * (UTF-16 offsets, so `slice` lines up even after non-ASCII text). The
 * result is rendered as React text nodes and `<mark>` elements; the text
 * is never treated as markup. Ranges that are out of order, overlapping,
 * empty or outside the text are clamped or dropped rather than trusted.
 */
export function snippetSegments(text: string, ranges: readonly MatchRange[]): TextSegment[] {
  const sorted = [...ranges]
    .filter((r) => Number.isFinite(r.start) && Number.isFinite(r.end))
    .map((r) => ({
      start: Math.max(0, Math.min(text.length, Math.trunc(r.start))),
      end: Math.max(0, Math.min(text.length, Math.trunc(r.end))),
    }))
    .filter((r) => r.end > r.start)
    .sort((a, b) => a.start - b.start || a.end - b.end);

  // Overlapping ranges become one match.
  const merged: { start: number; end: number }[] = [];
  for (const range of sorted) {
    const last = merged[merged.length - 1];
    if (last && range.start <= last.end) last.end = Math.max(last.end, range.end);
    else merged.push({ ...range });
  }

  const segments: TextSegment[] = [];
  let cursor = 0;
  for (const range of merged) {
    if (range.start > cursor) segments.push({ text: text.slice(cursor, range.start), match: false });
    segments.push({ text: text.slice(range.start, range.end), match: true });
    cursor = range.end;
  }
  if (cursor < text.length) segments.push({ text: text.slice(cursor), match: false });
  return segments;
}

/** Display names for the harness values the core stores; anything else is
 *  shown as the stored text. */
const HARNESS_NAMES: Record<string, string> = {
  claude_code: "Claude Code",
  codex: "Codex",
  antigravity: "Antigravity",
  copilot: "Copilot",
  CLI: "CLI",
};

export function harnessLabel(harness: string): string {
  return HARNESS_NAMES[harness] ?? harness;
}

/** "repository / workspace" from the names recorded when the document was
 *  written, so it still reads right after either is deleted. Falls back to
 *  nothing when the document had no workspace. */
export function provenanceLabel(p: DocumentProvenance): string {
  return [p.repository_name, p.workspace_name].filter((n): n is string => !!n).join(" / ");
}

export function entryLabel(entry: DocumentFacetEntry): string {
  return entry.name || entry.id;
}

/** Workspaces to offer: those in the chosen repository when one is chosen
 *  (and the workspace's repository is known), otherwise all. */
export function workspaceChoices(
  facets: DocumentFacets,
  repositoryId: string | null,
): DocumentFacetEntry[] {
  if (!repositoryId) return facets.workspaces;
  return facets.workspaces.filter(
    (w) => w.repository_id === null || w.repository_id === repositoryId,
  );
}

export function hasActiveFilters(filters: DocumentsFilters): boolean {
  const d = DEFAULT_DOCUMENTS_FILTERS;
  return (
    filters.query.trim() !== "" ||
    filters.repositoryId !== d.repositoryId ||
    filters.workspaceId !== d.workspaceId ||
    filters.harness !== d.harness ||
    filters.tag !== d.tag ||
    filters.status !== d.status ||
    filters.updated !== d.updated ||
    filters.archived !== d.archived ||
    filters.pinned !== d.pinned
  );
}

/** Columns a grid of `minCard`-wide cards fits in `width` px. Always at
 *  least one, so keyboard movement works where nothing is laid out. */
export function gridColumns(width: number, minCard: number, gap: number): number {
  if (!(width > 0)) return 1;
  return Math.max(1, Math.floor((width + gap) / (minCard + gap)));
}

/** Where arrow keys, Home and End move focus. `columns` is 1 in the list.
 *  Returns null for keys that do not move. */
export function nextItemIndex(
  key: string,
  index: number,
  count: number,
  columns: number,
): number | null {
  if (count <= 0) return null;
  const last = count - 1;
  switch (key) {
    case "ArrowRight":
      return columns > 1 ? Math.min(last, index + 1) : null;
    case "ArrowLeft":
      return columns > 1 ? Math.max(0, index - 1) : null;
    case "ArrowDown":
      return Math.min(last, index + columns);
    case "ArrowUp":
      return Math.max(0, index - columns);
    case "Home":
      return 0;
    case "End":
      return last;
    default:
      return null;
  }
}
