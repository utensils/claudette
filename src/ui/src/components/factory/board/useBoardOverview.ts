import { useFactoryOverview } from "../overview/useFactoryOverview";
import type { FactoryOverview, FactoryStatusSnapshot } from "../../../types/factory";

/**
 * The factory's overview, for the facts a card adds to the status snapshot
 * (what a backlog task waits on, cost, acceptance progress, review round,
 * the worker's question). A thin reader of the shared per-factory load the
 * header and the Overview tab use, so one refresh is one call. When it
 * cannot be read the cards keep what the snapshot alone says; the previous
 * overview stays until a newer one arrives.
 */
export function useBoardOverview(
  factoryId: string,
  snapshot: FactoryStatusSnapshot | undefined,
): FactoryOverview | null {
  return useOverviewLoad(factoryId, snapshot).overview;
}

/**
 * Same load, plus whether it failed with nothing to show: the call rejected,
 * or an older app answered with no overview. Not set while still loading,
 * and nothing is read until the status snapshot exists.
 */
export function useOverviewLoad(
  factoryId: string,
  snapshot: FactoryStatusSnapshot | undefined,
): { overview: FactoryOverview | null; unavailable: boolean } {
  const { data, fetchedAt } = useFactoryOverview(factoryId, !!snapshot);
  return { overview: data, unavailable: fetchedAt !== 0 && data === null };
}
