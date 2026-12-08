import { useState, useSyncExternalStore } from "react";

/**
 * The current time, re-rendering once a second while `active`.
 *
 * Every caller shares one interval, so a group of ten running agents ticks
 * once, not ten times. When nothing is active the interval stops and the
 * value freezes at the last tick (callers only read it while active, or for
 * a one-off render).
 */
const listeners = new Set<() => void>();
let current = Date.now();
let timer: ReturnType<typeof setInterval> | null = null;

function tick() {
  current = Date.now();
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (timer === null) {
    current = Date.now();
    timer = setInterval(tick, 1000);
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  };
}

const noopSubscribe = () => () => {};
const snapshot = () => current;

export function useNow(active: boolean): number {
  // Inactive callers get the time they mounted at: stable, so React's
  // external-store snapshot check never sees it change between reads.
  const [mountedAt] = useState(Date.now);
  const live = useSyncExternalStore(active ? subscribe : noopSubscribe, snapshot);
  return active ? live : Math.max(mountedAt, live);
}
