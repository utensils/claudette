/**
 * Choose inside a document (rich blocks D2). The kit cannot reach the
 * app itself: it dispatches `CHOICE_EVENT` on the document, and the injected
 * bridge (`src/documents/bridge.js`), which holds the document id and
 * version, posts it to the app as a `choice` message. The app validates it
 * again (`documentFrameMessages.ts`) and puts a pill in the chat composer;
 * nothing is ever sent without the user.
 *
 * The page's own scripts can dispatch the same event or post the message
 * directly, so the worst a document can do is put a pill the user can see
 * and remove in the composer of the chat beside it.
 */
import type { ChooseRequest } from "../host";

/** The DOM event the bridge listens for. Keep in sync with `bridge.js`. */
export const CHOICE_EVENT = "claudette-doc-choice";

/** Longest fields the app accepts, in UTF-16 code units. The composer's own
 *  caps (`composerRefs.ts`) are the same; a test keeps them equal. */
export const MAX_CHOICE_ID_LENGTH = 16;
export const MAX_CHOICE_NAME_LENGTH = 200;
export const MAX_CHOICE_CAPTION_LENGTH = 200;

// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/g;

/** `text` without control characters, trimmed and cut to `max` code units
 *  (an ellipsis marks a cut; never half a surrogate pair). */
export function clipChoiceText(text: string, max: number): string {
  const clean = text.replace(CONTROL, " ").trim();
  if (clean.length <= max) return clean;
  let cut = clean.slice(0, max - 1);
  const last = cut.charCodeAt(cut.length - 1);
  if (last >= 0xd800 && last <= 0xdbff) cut = cut.slice(0, -1);
  return `${cut}…`;
}

/** Hand a pick to the bridge of `doc`. */
export function dispatchChoice(doc: Document, request: ChooseRequest): void {
  const detail = {
    optionId: clipChoiceText(request.optionId, MAX_CHOICE_ID_LENGTH),
    optionName: clipChoiceText(request.optionName, MAX_CHOICE_NAME_LENGTH),
    caption: clipChoiceText(request.caption, MAX_CHOICE_CAPTION_LENGTH),
  };
  doc.dispatchEvent(new CustomEvent(CHOICE_EVENT, { detail }));
}

/** Whether `win` is a frame with a parent to post to (a served document),
 *  rather than a top-level page (an exported copy opened in a browser). */
export function hasParentFrame(win: Window | null): boolean {
  return win !== null && win.parent !== null && win.parent !== win;
}
