import { useCallback, useEffect, useRef, useState } from "react";

/** How long a stop must be in flight before the button shows it. */
export const STOP_PENDING_DELAY_MS = 200;

/** How long the pending state shows before a press sends another stop. */
export const STOP_RESEND_AFTER_MS = 3000;

/**
 * Wrap the composer's Stop so the button can show that a stop is in flight.
 * A stop that lands during a factory run's first send can wait (up to two
 * minutes) for that send before the agent stops; without this the button
 * looked dead.
 *
 * - A second press while a stop for the same session is in flight does
 *   nothing, until the pending state has shown for
 *   [`STOP_RESEND_AFTER_MS`]: from then on every press sends another stop
 *   (as every press did before this hook), and the spinner stays. `blocked`
 *   says whether a press would be ignored right now.
 * - `pending` turns on only after [`STOP_PENDING_DELAY_MS`], so an ordinary
 *   stop renders exactly as before, and only for the session it was pressed
 *   in.
 * - Both clear when every stop sent settles or when that session stops
 *   running, whichever comes first (some interrupts never return).
 */
export function usePendingStop(
  sessionId: string,
  stop: () => void | Promise<void>,
  isRunning: boolean,
): { pending: boolean; blocked: boolean; run: () => Promise<void> } {
  const [pendingFor, setPendingFor] = useState<ReadonlySet<string>>(() => new Set());
  const [resendFor, setResendFor] = useState<ReadonlySet<string>>(() => new Set());
  /** Stops sent and not yet settled, per session. */
  const inFlight = useRef(new Map<string, number>());
  const resendable = useRef(new Set<string>());
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>[]>());
  /** Bumped per session whenever its pending state is cleared: a stop
   *  pressed before that (in an earlier turn) settles without touching the
   *  stops pressed after it. */
  const epochs = useRef(new Map<string, number>());
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    const pendingTimers = timers.current;
    return () => {
      mounted.current = false;
      for (const ts of pendingTimers.values()) ts.forEach(clearTimeout);
      pendingTimers.clear();
    };
  }, []);

  const without = (sid: string) => (cur: ReadonlySet<string>) => {
    if (!cur.has(sid)) return cur;
    const next = new Set(cur);
    next.delete(sid);
    return next;
  };

  const clear = useCallback((sid: string) => {
    epochs.current.set(sid, (epochs.current.get(sid) ?? 0) + 1);
    inFlight.current.delete(sid);
    resendable.current.delete(sid);
    timers.current.get(sid)?.forEach(clearTimeout);
    timers.current.delete(sid);
    if (!mounted.current) return;
    setPendingFor(without(sid));
    setResendFor(without(sid));
  }, []);

  // The turn ended (or never ran): nothing is left to stop.
  useEffect(() => {
    if (!isRunning) clear(sessionId);
  }, [isRunning, sessionId, clear]);

  const run = useCallback(async () => {
    const sid = sessionId;
    const epoch = epochs.current.get(sid) ?? 0;
    const sent = inFlight.current.get(sid) ?? 0;
    if (sent > 0 && !resendable.current.has(sid)) return;
    inFlight.current.set(sid, sent + 1);
    if (sent === 0) {
      const show = setTimeout(() => {
        if (!mounted.current || !inFlight.current.has(sid)) return;
        setPendingFor((cur) => new Set(cur).add(sid));
        const resend = setTimeout(() => {
          if (!mounted.current || !inFlight.current.has(sid)) return;
          resendable.current.add(sid);
          setResendFor((cur) => new Set(cur).add(sid));
        }, STOP_RESEND_AFTER_MS);
        timers.current.get(sid)?.push(resend);
      }, STOP_PENDING_DELAY_MS);
      timers.current.set(sid, [show]);
    }
    try {
      await stop();
    } finally {
      // Cleared since this press (its turn ended): not ours to settle.
      if ((epochs.current.get(sid) ?? 0) === epoch) {
        const left = (inFlight.current.get(sid) ?? 1) - 1;
        if (left > 0) inFlight.current.set(sid, left);
        else clear(sid);
      }
    }
  }, [sessionId, stop, clear]);

  const pending = pendingFor.has(sessionId);
  return { pending, blocked: pending && !resendFor.has(sessionId), run };
}
