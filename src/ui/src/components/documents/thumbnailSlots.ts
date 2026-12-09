/**
 * How many document thumbnails may hold a live frame at once. Each one runs
 * the document's scripts, so a library of 200 must not mount 200. The cap is
 * sized for a normal window: a grid of 4 columns shows about 16 cards and a
 * list about 10 rows, so every card actually on screen can have a frame.
 */
export const MAX_LIVE_THUMBNAILS = 24;

/** `visible`: intersecting the viewport. `margin`: only inside the preload
 *  margin around it. A visible thumbnail takes a slot from a margin one. */
export type ThumbnailPriority = "visible" | "margin";

export interface ThumbnailSlotRequest {
  onGrant: () => void;
  /** The slot was taken for a visible thumbnail. The request stays queued
   *  and is granted again when a slot frees. */
  onRevoke: () => void;
  priority: ThumbnailPriority;
}

export interface ThumbnailSlotHandle {
  setPriority: (priority: ThumbnailPriority) => void;
  /** Cancel the request or return the slot. Safe to call twice. */
  release: () => void;
}

interface Entry extends ThumbnailSlotRequest {
  held: boolean;
  seq: number;
}

const entries = new Set<Entry>();
let seq = 0;

const rank = (p: ThumbnailPriority) => (p === "visible" ? 1 : 0);

function liveCount(): number {
  let n = 0;
  for (const e of entries) if (e.held) n += 1;
  return n;
}

/** Grant slots to waiters, best first (visible before margin, then in
 *  request order), reclaiming a slot from a margin holder for a visible
 *  waiter when none is free. */
function rebalance(): void {
  for (;;) {
    let waiter: Entry | null = null;
    for (const e of entries) {
      if (e.held) continue;
      if (
        waiter === null ||
        rank(e.priority) > rank(waiter.priority) ||
        (rank(e.priority) === rank(waiter.priority) && e.seq < waiter.seq)
      ) {
        waiter = e;
      }
    }
    if (waiter === null) return;

    if (liveCount() >= MAX_LIVE_THUMBNAILS) {
      if (waiter.priority !== "visible") return;
      // Take the newest margin holder's slot: the oldest have been loading longest.
      let victim: Entry | null = null;
      for (const e of entries) {
        if (e.held && e.priority === "margin" && (victim === null || e.seq > victim.seq)) {
          victim = e;
        }
      }
      if (victim === null) return;
      victim.held = false;
      victim.onRevoke();
    }
    waiter.held = true;
    waiter.onGrant();
  }
}

/** Ask for a slot. `onGrant` runs now or when one frees; `onRevoke` when a
 *  visible thumbnail takes it. Call `release` when the thumbnail stops
 *  needing a frame. */
export function requestThumbnailSlot(request: ThumbnailSlotRequest): ThumbnailSlotHandle {
  const entry: Entry = { ...request, held: false, seq: seq++ };
  entries.add(entry);
  rebalance();
  return {
    setPriority(priority) {
      if (!entries.has(entry) || entry.priority === priority) return;
      entry.priority = priority;
      rebalance();
    },
    release() {
      if (!entries.delete(entry)) return;
      rebalance();
    },
  };
}

/** Test hook: how many frames are live, and how many requests are waiting. */
export function thumbnailSlotStats(): { live: number; waiting: number } {
  const live = liveCount();
  return { live, waiting: entries.size - live };
}
