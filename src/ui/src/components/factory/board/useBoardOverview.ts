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
  return useOverviewLoad(factoryId, snapshot).overview;
}

/**
 * Same load, plus whether it failed with nothing to show: the call rejected,
 * or an older app answered with no overview. Not set while still loading.
 */
export function useOverviewLoad(
  factoryId: string,
  snapshot: FactoryStatusSnapshot | undefined,
): { overview: FactoryOverview | null; unavailable: boolean } {
  const [state, setState] = useState<{
    factoryId: string;
    overview: FactoryOverview | null;
    failed: boolean;
  } | null>(null);
  useEffect(() => {
    if (!snapshot) return;
    let cancelled = false;
    void (async () => {
      try {
        const overview = (await getFactoryOverview(factoryId)) ?? null;
        if (!cancelled) setState({ factoryId, overview, failed: overview === null });
      } catch {
        // Cards degrade to the snapshot's facts; the previous overview stays.
        if (!cancelled) setState((prev) => ({ factoryId, overview: prev?.factoryId === factoryId ? prev.overview : null, failed: true }));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [factoryId, snapshot]);
  const mine = state && state.factoryId === factoryId ? state : null;
  const overview = mine?.overview ?? null;
  return { overview, unavailable: !!mine?.failed && overview === null };
}
