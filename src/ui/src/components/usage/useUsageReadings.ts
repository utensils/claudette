import { useCallback, useEffect, useRef, useState } from "react";
import { useAppStore } from "../../stores/useAppStore";
import { getAccountUsage, getClaudeCodeUsage } from "../../services/tauri";
import type { AccountUsageProvider, UsageSnapshot } from "../../types/usage";

export type AccountUsageState =
  | { status: "loading" }
  | { status: "ready"; snapshot: UsageSnapshot | null }
  | { status: "error"; error: string };

/**
 * Account-level plan quotas for a CLI-backed provider (Codex,
 * Antigravity). Fetches once on mount and again whenever `refreshToken`
 * changes; a refresh bypasses the backend's 5-minute cache. Never polls:
 * each fetch can spawn the provider's CLI. Every reading is also stored
 * in `accountUsage`, so the sidebar footer can show it without reading.
 */
export function useAccountUsage(
  provider: AccountUsageProvider,
  refreshToken: number,
): AccountUsageState {
  const setAccountUsage = useAppStore((s) => s.setAccountUsage);
  // Start from the last reading, if any, so returning to a view shows the
  // old figures while a new read runs instead of a "Reading" placeholder.
  // `null` is a real reading ("nothing to report"); `undefined` is none yet.
  const [state, setState] = useState<AccountUsageState>(() => {
    const stored = useAppStore.getState().accountUsage[provider];
    return stored === undefined ? { status: "loading" } : { status: "ready", snapshot: stored };
  });
  // The first fetch honours the cache; later ones are explicit refreshes.
  const mountedTokenRef = useRef(refreshToken);

  useEffect(() => {
    let cancelled = false;
    const force = refreshToken !== mountedTokenRef.current;
    setState((prev) => (prev.status === "ready" ? prev : { status: "loading" }));
    getAccountUsage(provider, force)
      .then((snapshot) => {
        if (cancelled) return;
        setAccountUsage(provider, snapshot);
        setState({ status: "ready", snapshot });
      })
      .catch((e: unknown) => {
        if (!cancelled) setState({ status: "error", error: String(e) });
      });
    return () => {
      cancelled = true;
    };
  }, [provider, refreshToken, setAccountUsage]);

  return state;
}

export type ClaudeUsageFetch =
  | { status: "loading" }
  | { status: "success" }
  | { status: "error"; error: string };

/**
 * Claude Pro/Max usage from Anthropic's OAuth usage API (cached 5 minutes
 * on the Rust side). The payload lands in `claudeCodeUsage`; this returns
 * the fetch state and a `refetch` for retry and sign-in flows.
 */
export function useClaudeUsage(refreshToken: number): {
  fetch: ClaudeUsageFetch;
  refetch: () => Promise<void>;
} {
  const setUsage = useAppStore((s) => s.setClaudeCodeUsage);
  const [fetchState, setFetchState] = useState<ClaudeUsageFetch>({ status: "loading" });

  const refetch = useCallback(async () => {
    setFetchState({ status: "loading" });
    try {
      const data = await getClaudeCodeUsage();
      setUsage(data);
      setFetchState({ status: "success" });
    } catch (e) {
      setFetchState({ status: "error", error: String(e) });
    }
  }, [setUsage]);

  useEffect(() => {
    void refetch();
  }, [refetch, refreshToken]);

  return { fetch: fetchState, refetch };
}
