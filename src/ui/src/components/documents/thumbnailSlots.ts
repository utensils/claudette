/**
 * How many document thumbnails may hold a live frame at once. Each one runs
 * the document's scripts, so a library of 200 must not mount 200. A
 * thumbnail asks for a slot when it scrolls near the viewport, waits in
 * order if all are taken, and gives its slot back when it leaves.
 */
export const MAX_LIVE_THUMBNAILS = 8;

type Grant = () => void;

let live = 0;
const waiting: Grant[] = [];

function grantWaiting(): void {
  while (live < MAX_LIVE_THUMBNAILS && waiting.length > 0) {
    const grant = waiting.shift();
    if (!grant) break;
    live += 1;
    grant();
  }
}

/** Ask for a slot. `onGrant` runs once, now or after another thumbnail
 *  releases one. The returned function cancels the request or returns the
 *  slot; call it exactly when the thumbnail stops needing a frame. */
export function requestThumbnailSlot(onGrant: Grant): () => void {
  let state: "waiting" | "held" | "done" = "waiting";
  const grant: Grant = () => {
    state = "held";
    onGrant();
  };
  waiting.push(grant);
  grantWaiting();
  return () => {
    if (state === "waiting") {
      const at = waiting.indexOf(grant);
      if (at >= 0) waiting.splice(at, 1);
    } else if (state === "held") {
      live -= 1;
    }
    state = "done";
    grantWaiting();
  };
}

/** Test hook: how many frames are live, and how many are queued. */
export function thumbnailSlotStats(): { live: number; waiting: number } {
  return { live, waiting: waiting.length };
}
