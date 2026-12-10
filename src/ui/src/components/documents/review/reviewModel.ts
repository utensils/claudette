import type {
  DiffRow,
  DocumentProvenance,
  DocumentVersion,
} from "../../../types/documents";
import type { ChatSession } from "../../../types/chat";
import type { OpenDocument } from "../../../stores/slices/documentsSlice";

/** The most diff rows the review view draws. The core stops sending rows
 *  past the same number (`MAX_DIFF_ROWS` in `src/documents/diff.rs`); this
 *  is the view's own guard for a reply that ignores it. Over it the view
 *  shows counts and a message. */
export const MAX_RENDER_ROWS = 4000;

/** A row's text is cut to this many characters on screen. A minified page
 *  is one line, and one huge text node would freeze the layout. */
export const MAX_LINE_CHARS = 2000;

/** Longest tag the core accepts (`MAX_TAG_CHARS` in `src/documents/rules.rs`). */
export const MAX_TAG_CHARS = 40;

export type CompareMode = "text" | "html" | "side";

/** What the review view is showing, from the open-document state and the
 *  versions that exist. */
export interface ReviewSelection {
  /** The version on screen, or the newer side of a comparison. */
  to: number;
  /** The older side of a comparison, or `null` when one version is shown. */
  from: number | null;
}

/**
 * Resolve the open-document request against what exists. `version: null`
 * follows the current version. A version or comparison that does not exist
 * falls back to the current version rather than an empty view. A comparison
 * is always older → newer, whichever order the caller named them in.
 */
export function resolveSelection(
  open: Pick<OpenDocument, "version" | "compareTo">,
  current: number,
  versions: readonly DocumentVersion[],
): ReviewSelection {
  const exists = (n: number | null): n is number =>
    n !== null && versions.some((v) => v.number === n);
  const shown = exists(open.version) ? open.version : current;
  const other = exists(open.compareTo) && open.compareTo !== shown ? open.compareTo : null;
  if (other === null) return { to: shown, from: null };
  return { to: Math.max(shown, other), from: Math.min(shown, other) };
}

/** The `{version, compareTo}` to open after the user toggles version `n`
 *  in the comparison (Space, or Shift-click). */
export function toggleCompare(
  selection: ReviewSelection,
  n: number,
): { version: number; compareTo: number | null } {
  if (selection.from === null) {
    // One shown: a second pick starts a comparison; the same one is a no-op.
    return n === selection.to
      ? { version: n, compareTo: null }
      : { version: selection.to, compareTo: n };
  }
  if (n === selection.from) return { version: selection.to, compareTo: null };
  if (n === selection.to) return { version: selection.from, compareTo: null };
  // A third pick replaces the older side.
  return { version: selection.to, compareTo: n };
}

/** The version "Restore" would copy: the one on screen, or the newer side
 *  of a comparison. `null` when that is already the current version, which
 *  the core refuses and the UI never offers. */
export function restoreTarget(selection: ReviewSelection, current: number): number | null {
  return selection.to === current ? null : selection.to;
}

/** One version's author line parts. A restore is the user's, never an agent's. */
export function versionAuthor(version: DocumentVersion): {
  who: "you" | "cli" | "agent";
  harness: string | null;
  workspace: string | null;
} {
  if (version.source === "restore") return { who: "you", harness: null, workspace: null };
  const author = version.author;
  if (version.source === "cli" || author.harness === "CLI") {
    return { who: "cli", harness: null, workspace: author.workspace_name };
  }
  return { who: "agent", harness: author.harness, workspace: author.workspace_name };
}

/** How many rows the hunks hold, or `null` when that is more than the view
 *  draws (`MAX_RENDER_ROWS`). */
export function renderableRows(hunks: readonly (readonly DiffRow[])[]): number | null {
  let total = 0;
  for (const hunk of hunks) total += hunk.length;
  return total > MAX_RENDER_ROWS ? null : total;
}

/** The text of a diff row as drawn: cut to `MAX_LINE_CHARS`, with how many
 *  characters were left out. */
export function clipLine(text: string): { shown: string; omitted: number } {
  if (text.length <= MAX_LINE_CHARS) return { shown: text, omitted: 0 };
  // Do not split a surrogate pair.
  let end = MAX_LINE_CHARS;
  const code = text.charCodeAt(end - 1);
  if (code >= 0xd800 && code <= 0xdbff) end -= 1;
  return { shown: text.slice(0, end), omitted: text.length - end };
}

/** Unchanged lines between one hunk and the next, from the new-side line
 *  numbers of the rows that border the gap. `0` when they cannot be told. */
export function gapBetween(prev: readonly DiffRow[], next: readonly DiffRow[]): number {
  let last: number | null = null;
  for (let i = prev.length - 1; i >= 0; i--) {
    const n = prev[i].new_line;
    if (n !== null) {
      last = n;
      break;
    }
  }
  let first: number | null = null;
  for (const row of next) {
    if (row.new_line !== null) {
      first = row.new_line;
      break;
    }
  }
  if (last === null || first === null) return 0;
  return Math.max(0, first - last - 1);
}

/** Unchanged lines collapsed before the first hunk: the lines above its
 *  first row, which are the same on both sides. */
export function gapBefore(first: readonly DiffRow[]): number {
  const row = first[0];
  if (!row) return 0;
  const line = row.new_line ?? row.old_line;
  return line === null ? 0 : Math.max(0, line - 1);
}

/** Unchanged lines collapsed after the last hunk, from the file's line
 *  counts. `0` when the counts are missing (an older core). */
export function gapAfter(
  last: readonly DiffRow[],
  oldLines: number,
  newLines: number,
): number {
  const row = last[last.length - 1];
  if (!row) return 0;
  const rest = row.new_line !== null ? newLines - row.new_line : oldLines - (row.old_line ?? oldLines);
  return Math.max(0, rest);
}

export type ChatTargetReason =
  | "session_elsewhere"
  | "restore"
  | "cli"
  | "none"
  | "workspace_gone"
  | "workspace_archived"
  | "session_gone"
  | "session_archived"
  | "check_failed";

export type ChatTarget =
  | { kind: "checking" }
  | { kind: "ok"; workspaceId: string; session: ChatSession }
  | { kind: "unavailable"; reason: ChatTargetReason };

/** The shape of a workspace the check needs. */
export interface WorkspaceLike {
  id: string;
  status: "Active" | "Archived";
}

/** What can be learned about the session without asking again. */
export type SessionProbe =
  | { kind: "unknown" }
  | { kind: "found"; session: ChatSession }
  | { kind: "missing" }
  | { kind: "failed" };

/**
 * Whether "Open chat" can go anywhere. The ids come from the version's own
 * provenance; a restore has none. The workspace is read from the store, the
 * session from `probe` (the store only has the sessions it has loaded).
 */
export function chatTarget(
  version: Pick<DocumentVersion, "source">,
  provenance: Pick<DocumentProvenance, "workspace_id" | "chat_session_id">,
  workspaces: readonly WorkspaceLike[],
  probe: SessionProbe,
): ChatTarget {
  if (version.source === "restore") return { kind: "unavailable", reason: "restore" };
  const { workspace_id: workspaceId, chat_session_id: sessionId } = provenance;
  if (!workspaceId || !sessionId) {
    return { kind: "unavailable", reason: version.source === "cli" ? "cli" : "none" };
  }
  const workspace = workspaces.find((w) => w.id === workspaceId);
  if (!workspace) return { kind: "unavailable", reason: "workspace_gone" };
  if (workspace.status !== "Active") return { kind: "unavailable", reason: "workspace_archived" };
  // A session id that now belongs to another workspace is not the chat the
  // version was made in.
  if (probe.kind === "found" && probe.session.workspace_id !== workspaceId) {
    return { kind: "unavailable", reason: "session_elsewhere" };
  }
  switch (probe.kind) {
    case "unknown":
      return { kind: "checking" };
    case "missing":
      return { kind: "unavailable", reason: "session_gone" };
    case "failed":
      return { kind: "unavailable", reason: "check_failed" };
    case "found":
      return probe.session.status === "Active"
        ? { kind: "ok", workspaceId, session: probe.session }
        : { kind: "unavailable", reason: "session_archived" };
  }
}

/** Whether a failed `getChatSession` means the session is gone (the core's
 *  "Session not found") rather than the lookup failing. */
export function isSessionMissingError(err: unknown): boolean {
  const message = err instanceof Error ? err.message : String(err);
  return /not found/i.test(message);
}

/** Add `tag` to `tags` (the document's latest list), or say why not.
 *  Case-insensitive like the core; the core stays the authority. */
export function addTag(
  tags: readonly string[],
  raw: string,
): { ok: true; tags: string[] } | { ok: false; reason: "empty" | "exists" | "too_long"; tag: string } {
  const tag = raw.trim();
  if (tag === "") return { ok: false, reason: "empty", tag };
  if ([...tag].length > MAX_TAG_CHARS) return { ok: false, reason: "too_long", tag };
  if (tags.some((t) => t.toLowerCase() === tag.toLowerCase())) {
    return { ok: false, reason: "exists", tag };
  }
  return { ok: true, tags: [...tags, tag] };
}

export function removeTag(tags: readonly string[], tag: string): string[] {
  return tags.filter((t) => t !== tag);
}

/** `38 KB`, `1.2 MB`; bytes under 1 KB as `512 B`. */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
