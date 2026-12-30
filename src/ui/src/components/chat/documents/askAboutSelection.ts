import type { DocumentSelection } from "../../documents/DocumentFrame";
import type { AppState } from "../../../stores/useAppStore";
import type { AddComposerDocRefResult } from "../../../stores/slices/composerDocRefsSlice";

/** What the pane has on screen when a selection arrives. */
export interface ShownDocument {
  documentId: string;
  /** Null while the pane is still loading. */
  version: number | null;
  title: string | null;
}

/**
 * Whether a selection belongs to the document and version on screen. The
 * frame already binds its messages to the id and version it was mounted
 * with; this check makes "Ask about this" refuse anything else even if a
 * stale selection outlives a version switch.
 */
export function selectionMatchesShown(
  selection: DocumentSelection,
  shown: ShownDocument,
): boolean {
  return (
    shown.version !== null &&
    selection.quote !== "" &&
    selection.documentId === shown.documentId &&
    selection.version === shown.version
  );
}

/** The chat session "Ask about this" adds to: the one selected in the pane's
 *  workspace. None for a remote workspace, whose agent cannot read this
 *  machine's documents. */
export function askTargetSession(state: AppState): string | null {
  const workspaceId = state.documentPaneWorkspaceId;
  if (!workspaceId) return null;
  const workspace = state.workspaces.find((w) => w.id === workspaceId);
  if (!workspace || workspace.remote_connection_id) return null;
  return state.selectedSessionIdByWorkspaceId[workspaceId] ?? null;
}

/** Adds the selection as a quoted pill to a session's composer: the pane's
 *  target unless the caller names one. */
export function askAboutSelection(
  state: AppState,
  selection: DocumentSelection,
  shown: ShownDocument,
  sessionId: string | null = askTargetSession(state),
): AddComposerDocRefResult | "no_session" | "mismatch" {
  if (!selectionMatchesShown(selection, shown)) return "mismatch";
  if (!sessionId) return "no_session";
  return state.addComposerDocRef(sessionId, {
    documentId: selection.documentId,
    version: selection.version,
    title: shown.title ?? "",
    quote: selection.quote,
  });
}
