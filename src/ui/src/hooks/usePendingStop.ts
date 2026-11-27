import { useCallback, useEffect, useRef, useState } from "react";

/** How long a stop must be in flight before the button shows it. */
export const STOP_PENDING_DELAY_MS = 200;

/**
 * Wrap the composer's Stop so the button can show that a stop is in flight.
 * A stop that lands during a factory run's first send can wait (up to two
 * minutes) for that send before the agent stops; without this the button
 * looked dead.
 *
 * - A second press while a stop for the same session is in flight does
 *   nothing (immediately).
 * - `pending` turns on only after [`STOP_PENDING_DELAY_MS`], so an ordinary
 *   stop renders exactly as before, and only for the session it was pressed
 *   in.
 * - Both clear when the stop settles or when that session stops running,
 *   whichever comes first (some interrupts never return).
 */
export function usePendingStop(
  sessionId: string,
  stop: () => void | Promise<void>,
  isRunning: boolean,
): { pending: boolean; run: () => Promise<void> } {
  const [pendingFor, setPendingFor] = useState<ReadonlySet<string>>(() => new Set());
  const inFlight = useRef(new Set<string>());
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    const pendingTimers = timers.current;
    return () => {
      mounted.current = false;
      for (const t of pendingTimers.values()) clearTimeout(t);
      pendingTimers.clear();
    };
  }, []);

  const clear = useCallback((sid: string) => {
    inFlight.current.delete(sid);
    const t = timers.current.get(sid);
    if (t !== undefined) clearTimeout(t);
    timers.current.delete(sid);
    if (!mounted.current) return;
    setPendingFor((cur) => {
      if (!cur.has(sid)) return cur;
      const next = new Set(cur);
      next.delete(sid);
      return next;
    });
  }, []);

  // The turn ended (or never ran): nothing is left to stop.
  useEffect(() => {
    if (!isRunning) clear(sessionId);
  }, [isRunning, sessionId, clear]);

  const run = useCallback(async () => {
    const sid = sessionId;
    if (inFlight.current.has(sid)) return;
    inFlight.current.add(sid);
    timers.current.set(
      sid,
      setTimeout(() => {
        timers.current.delete(sid);
        if (mounted.current && inFlight.current.has(sid)) {
          setPendingFor((cur) => new Set(cur).add(sid));
        }
      }, STOP_PENDING_DELAY_MS),
    );
    try {
      await stop();
    } finally {
      clear(sid);
    }
  }, [sessionId, stop, clear]);

  return { pending: pendingFor.has(sessionId), run };
}
