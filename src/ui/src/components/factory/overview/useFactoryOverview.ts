import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { getFactoryOverview } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { FactoryOverview } from "../../../types/factory";

/** Poll cadence while shown; `factory-updated` refreshes sooner (through the status snapshot). */
export const OVERVIEW_POLL_MS = 30_000;
/** How often elapsed times re-render between reads. */
export const OVERVIEW_TICK_MS = 5_000;

export interface OverviewEntry {
  data: FactoryOverview | null;
  /** `Date.now()` when `data` was read: elapsed times tick from it. */
  fetchedAt: number;
  /** Why the latest read failed; `data` keeps the last good read. */
  error: string | null;
}

const entries = new Map<string, OverviewEntry>();
const listeners = new Set<() => void>();
/** Mounted loading readers per factory: while there are none, nothing refreshes the cache. */
const readers = new Map<string, number>();
const inflight = new Map<string, { dirty: boolean; done: Promise<void> }>();

function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

function put(factoryId: string, entry: OverviewEntry) {
  entries.set(factoryId, entry);
  for (const fn of listeners) fn();
}

function readerCount(factoryId: string): number {
  return readers.get(factoryId) ?? 0;
}

/** Whether a mounted screen is keeping this factory's cached overview fresh. */
export function useHasOverviewReader(factoryId: string): boolean {
  return useSyncExternalStore(
    subscribe,
    () => readerCount(factoryId) > 0,
    () => false,
  );
}

/** Forget what was read (tests, and a factory that went away). */
export function resetOverviewCache() {
  entries.clear();
  inflight.clear();
  readers.clear();
  for (const fn of listeners) fn();
}

/**
 * Reads the overview. One read per factory at a time, shared by the header,
 * the tab, the board and the tracks. Requests in the same tick make one read;
 * a request that arrives mid-read runs once more afterwards, so an answer is
 * never older than the latest request.
 */
export function refreshOverview(factoryId: string): Promise<void> {
  const running = inflight.get(factoryId);
  if (running) {
    running.dirty = true;
    return running.done;
  }
  const state = { dirty: false, done: Promise.resolve() };
  inflight.set(factoryId, state);
  state.done = (async () => {
    // Requests made in the same tick (the header, tab and board all mount
    // together) join this read; only one that arrives after it started re-runs.
    await Promise.resolve();
    try {
      do {
        state.dirty = false;
        try {
          const data = await getFactoryOverview(factoryId);
          put(factoryId, { data, fetchedAt: Date.now(), error: null });
        } catch (err) {
          const prev = entries.get(factoryId);
          put(factoryId, {
            data: prev?.data ?? null,
            fetchedAt: prev?.fetchedAt ?? Date.now(),
            error: factoryErrorMessage(err),
          });
        }
      } while (state.dirty);
    } finally {
      inflight.delete(factoryId);
    }
  })();
  return state.done;
}

const EMPTY: OverviewEntry = { data: null, fetchedAt: 0, error: null };

/**
 * The factory's overview for a screen that stays open. Re-reads when the
 * status snapshot changes (every `factory-updated` replaces it) and every
 * 30 s; while `active` is false it does neither.
 */
export function useFactoryOverview(factoryId: string, active = true) {
  const entry = useSyncExternalStore(
    subscribe,
    () => entries.get(factoryId) ?? EMPTY,
    () => EMPTY,
  );
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);

  useEffect(() => {
    if (active) void refreshOverview(factoryId);
  }, [factoryId, snapshot, active]);

  useEffect(() => {
    if (!active) return;
    readers.set(factoryId, readerCount(factoryId) + 1);
    for (const fn of listeners) fn();
    return () => {
      const left = readerCount(factoryId) - 1;
      if (left > 0) readers.set(factoryId, left);
      else readers.delete(factoryId);
      for (const fn of listeners) fn();
    };
  }, [factoryId, active]);

  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => void refreshOverview(factoryId), OVERVIEW_POLL_MS);
    return () => clearInterval(timer);
  }, [factoryId, active]);

  const refresh = useCallback(() => refreshOverview(factoryId), [factoryId]);
  return { ...entry, refresh };
}

/** `Date.now()`, re-read every few seconds while `active`. */
export function useNow(active = true, everyMs = OVERVIEW_TICK_MS): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(timer);
  }, [active, everyMs]);
  return now;
}
