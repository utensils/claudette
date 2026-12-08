import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getFactoriesPortfolio } from "../../../services/tauri";
import { localMidnightIso } from "../dashboard/factoriesTileModel";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { FACTORY_UPDATED_EVENT, type FactoriesPortfolio } from "../../../types/factory";

/** Same cadence as the rest of the app dashboard. */
export const PORTFOLIO_POLL_MS = 30_000;
/** Quiet period that folds a burst of `factory-updated` events into one read. */
export const PORTFOLIO_REFRESH_DEBOUNCE_MS = 300;

export interface PortfolioState {
  portfolio: FactoriesPortfolio | null;
  error: string | null;
}

/**
 * The portfolio: every factory's row in one `get_factories_portfolio` call.
 * It re-reads on a 30 s poll and on `factory-updated` (debounced), always
 * with that one call (since the local midnight, for today's spend), never one per factory. A response that lands after a
 * newer request started is dropped; a failed read keeps the last rows.
 */
export function usePortfolio(): PortfolioState {
  const [state, setState] = useState<PortfolioState>({ portfolio: null, error: null });
  const latest = useRef<symbol | null>(null);

  const load = useCallback(async () => {
    const token = Symbol();
    latest.current = token;
    try {
      const portfolio = await getFactoriesPortfolio(localMidnightIso());
      if (latest.current === token) setState({ portfolio, error: null });
    } catch (err) {
      if (latest.current === token) setState((s) => ({ ...s, error: factoryErrorMessage(err) }));
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    let debounce: ReturnType<typeof setTimeout> | undefined;
    const unlisten = listen(FACTORY_UPDATED_EVENT, () => {
      if (disposed) return;
      clearTimeout(debounce);
      debounce = setTimeout(() => void load(), PORTFOLIO_REFRESH_DEBOUNCE_MS);
    });
    unlisten.catch((err) => console.warn("factory-updated listener could not be registered:", err));
    void load();
    const poll = setInterval(() => void load(), PORTFOLIO_POLL_MS);
    return () => {
      disposed = true;
      clearTimeout(debounce);
      clearInterval(poll);
      latest.current = null;
      void unlisten.then((fn) => fn(), () => {});
    };
  }, [load]);

  return state;
}
