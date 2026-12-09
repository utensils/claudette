import type { DocumentChangedPayload } from "../../../types/documents";

export interface PaneVersionState {
  /** The pane's requested version; `null` follows the current version. */
  paneVersion: number | null;
  /** The newest version the pane knows of, or `null` before the first load. */
  latest: number | null;
}

/**
 * What the pane does when `document-changed` reports a new version of the
 * open document.
 *
 * - The pane shows the latest version and the write came from the chat
 *   session selected in the pane's workspace: it moves to the new version
 *   (`paneVersion` becomes `null`, "follow the current one").
 * - Anything else (an older version on screen, another session, or a write
 *   with no session such as the CLI or a restore): the pane stays on the
 *   version it shows, so `paneVersion` is pinned to it, and the header offers
 *   the quiet "newer version" control because `latest` moved past it.
 *
 * `meta` events and events for other documents change nothing here.
 */
export function planVersionChange(
  state: PaneVersionState,
  event: DocumentChangedPayload,
  documentId: string,
  sessionId: string | null,
): PaneVersionState {
  if (event.document_id !== documentId || event.kind === "meta") return state;
  if (state.latest !== null && event.version <= state.latest) return state;

  const shown = state.paneVersion ?? state.latest;
  const showingLatest = state.paneVersion === null || state.paneVersion === state.latest;
  const fromThisSession = sessionId !== null && event.chat_session_id === sessionId;

  if (showingLatest && fromThisSession) {
    return { paneVersion: null, latest: event.version };
  }
  return { paneVersion: shown, latest: event.version };
}

/** The version number on screen, or `null` until it is known. */
export function shownVersion(state: PaneVersionState): number | null {
  return state.paneVersion ?? state.latest;
}
