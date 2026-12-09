import type { DocumentChangedPayload } from "../../../types/documents";

export interface PaneVersionState {
  /** The pane's requested version; `null` follows the current version. */
  paneVersion: number | null;
  /** The newest version the pane knows of, or `null` before the first load. */
  latest: number | null;
  /**
   * The version the pane was held on because a reload reported a newer
   * current version than any accepted event (command replies and events are
   * not ordered, so that newer version may belong to another session). A
   * later event from this session may still move a held pane.
   */
  held: number | null;
}

/**
 * What the pane does when `document-changed` reports a new version of the
 * open document.
 *
 * - The pane shows the latest version (or is held, see `held`) and the write
 *   came from the chat session selected in the pane's workspace: it moves
 *   to the new version (`paneVersion` becomes `null`, "follow the current
 *   one").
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

  const shown = state.paneVersion ?? state.latest;
  const showingLatest =
    state.paneVersion === null ||
    state.paneVersion === state.latest ||
    (state.held !== null && state.paneVersion === state.held);
  const fromThisSession = sessionId !== null && event.chat_session_id === sessionId;

  if (fromThisSession && showingLatest && (shown === null || event.version > shown)) {
    return {
      paneVersion: null,
      latest: Math.max(state.latest ?? event.version, event.version),
      held: null,
    };
  }
  if (state.latest !== null && event.version <= state.latest) return state;
  return { paneVersion: shown, latest: event.version, held: null };
}

/**
 * What the pane does with the current version a reload of the record
 * reports. Only the first load (or an event from this session) may advance
 * a following pane: a newer version seen by a later reload holds the pane on
 * the version it shows, and the header offers the newer one.
 */
export function planReload(state: PaneVersionState, currentVersion: number): PaneVersionState {
  if (state.latest === null) return { ...state, latest: currentVersion };
  if (currentVersion <= state.latest) return state;
  if (state.paneVersion === null) {
    return { paneVersion: state.latest, latest: currentVersion, held: state.latest };
  }
  return { ...state, latest: currentVersion };
}

/** The version number on screen, or `null` until it is known. */
export function shownVersion(state: PaneVersionState): number | null {
  return state.paneVersion ?? state.latest;
}
