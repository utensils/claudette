// What the card buttons do. Kept out of the component so each action can be
// tested against the store and the service mocks directly.

import {
  getDocumentsSettings,
  setDocumentsCdnAllowlist,
  stopAgent,
} from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { checkCdnHost } from "../../settings/sections/documentsSettingsLogic";
import { isDocumentId, isVersionNumber } from "./docToolCall";

/**
 * Stop the running turn of one session: the same per-session stop the chat's
 * Stop button uses (`stop_agent`, routed to a paired remote when the session
 * lives there). Like that button, a manual stop pauses the queued-message
 * auto-drain so the next queued prompt does not start straight away.
 */
export async function stopSessionTurn(sessionId: string): Promise<void> {
  const state = useAppStore.getState();
  if ((state.queuedMessages[sessionId]?.length ?? 0) > 0) {
    state.setQueuedMessageAutoDispatchPaused(sessionId, true);
    state.setQueuedMessageEditing(sessionId, false);
  }
  await stopAgent(sessionId);
}

/** Show a version beside the chat. Ignores ids and versions that did not
 *  come from a well-formed tool result. */
export function openDocumentBesideChat(documentId: string, version: number | null): void {
  if (!isDocumentId(documentId)) return;
  useAppStore
    .getState()
    .openDocumentPane(documentId, isVersionNumber(version) ? version : null);
}

/** Open the document in the library's review view with its history panel
 *  showing, optionally comparing `compareTo` against `version`. */
export function openDocumentHistory(
  documentId: string,
  version: number | null,
  compareTo: number | null = null,
): void {
  if (!isDocumentId(documentId)) return;
  const state = useAppStore.getState();
  state.openDocuments();
  state.openDocumentInLibrary(
    documentId,
    isVersionNumber(version) ? version : null,
    isVersionNumber(compareTo) ? compareTo : null,
  );
  state.openDocumentReviewPanel("history");
}

export type AllowHostCheck = { ok: true; host: string } | { ok: false };

/** Whether a warning's host may be offered for the allowlist at all. The
 *  host comes from the agent's HTML, so it is checked against the core's
 *  rule (D5) before any dialog shows it. */
export function checkAllowableHost(host: string | null): AllowHostCheck {
  if (host === null) return { ok: false };
  const check = checkCdnHost(host, []);
  return check.ok ? { ok: true, host: check.host } : { ok: false };
}

/**
 * Add `host` to the documents CDN allowlist through the same core-validated
 * setter as Settings → Agents → Documents. Reads the stored list first, since
 * the setter replaces the whole list. Already allowed is success. Rejects
 * with the core's message when it refuses the host.
 */
export async function allowDocumentHost(host: string): Promise<void> {
  const check = checkAllowableHost(host);
  if (!check.ok) throw new Error("invalid host");
  const settings = await getDocumentsSettings();
  if (settings.cdn_allowlist.includes(check.host)) return;
  await setDocumentsCdnAllowlist([...settings.cdn_allowlist, check.host]);
}
