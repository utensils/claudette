import { useEffect, useState } from "react";
import { getFactoryOverview } from "../../../services/tauri";
import type { FactoryOverview, FactoryStatusSnapshot } from "../../../types/factory";

/**
 * The factory's overview, for the facts a card adds to the status snapshot
 * (what a backlog task waits on, cost, acceptance progress, review round,
 * the worker's question). Reloaded whenever the snapshot is. When it cannot
 * be read the cards keep what the snapshot alone says; the previous overview
 * stays until a newer one arrives.
 */
export function useBoardOverview(
  factoryId: string,
  snapshot: FactoryStatusSnapshot | undefined,
): FactoryOverview | null {
  const [state, setState] = useState<{ factoryId: string; overview: FactoryOverview } | null>(null);
  useEffect(() => {
    if (!snapshot) return;
    let cancelled = false;
    void (async () => {
      try {
        const overview = await getFactoryOverview(factoryId);
        if (!cancelled) setState({ factoryId, overview });
      } catch {
        // Cards degrade to the snapshot's facts.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [factoryId, snapshot]);
  return state && state.factoryId === factoryId ? state.overview : null;
}
