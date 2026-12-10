import { useEffect, useRef } from "react";
import { documentForeground, FACTORY_UPDATED_EVENT, parseFactoryUpdated, useMobileClient, type Unlisten } from "../../client";

/**
 * The host emits `factory-updated` unthrottled (about 70 call sites: every
 * run status change, event and decision), so the refetch waits for a quiet
 * moment: trailing, 500 ms.
 */
export const FACTORY_REFRESH_DEBOUNCE_MS = 500;

/** Which factories to refetch: the ones events named, or all of them (foreground). */
export type Touched = ReadonlySet<string> | "all";

/**
 * Calls `onTouched` once after a burst of `factory-updated` events for this
 * connection (naming the factories they touched), and at once when the app
 * comes back to the foreground. Reconnects are `useHostData`'s own refetch.
 */
export function useFactoryUpdates(connectionId: string, onTouched: (touched: Touched) => void): void {
  const client = useMobileClient();
  const handler = useRef(onTouched);
  handler.current = onTouched;

  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const pending = new Set<string>();
    const flush = () => {
      timer = null;
      const touched = new Set(pending);
      pending.clear();
      if (touched.size > 0) handler.current(touched);
    };
    const unlisten: Unlisten[] = [];
    void client
      .listen(FACTORY_UPDATED_EVENT, (raw) => {
        const update = parseFactoryUpdated(raw);
        if (!update || update.connectionId !== connectionId) return;
        pending.add(update.factoryId);
        if (timer !== null) clearTimeout(timer);
        timer = setTimeout(flush, FACTORY_REFRESH_DEBOUNCE_MS);
      })
      .then((u) => (live ? unlisten.push(u) : u()))
      .catch(() => undefined);
    unlisten.push(
      documentForeground.onForeground(() => {
        if (timer !== null) clearTimeout(timer);
        timer = null;
        pending.clear();
        handler.current("all");
      }),
    );
    return () => {
      live = false;
      if (timer !== null) clearTimeout(timer);
      for (const u of unlisten) u();
    };
  }, [client, connectionId]);
}
