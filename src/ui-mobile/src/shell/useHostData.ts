import { useCallback, useEffect, useRef, useState } from "react";
import {
  errorMessage,
  useConnectionStatus,
  useFeatureGate,
  useLinkUps,
  useMobileClient,
  useSession,
  type ConnectionSession,
  type FeatureGate,
} from "../client";

interface Kept {
  data: unknown;
  fetchedAt: number;
}

/** Last good data per client, connection and screen, so a tab that unmounts (a push, a tab change) shows it again on return. */
const kept = new WeakMap<object, Map<string, Kept>>();

/** What a screen that holds host data needs: the data kept, why the last fetch failed, and when it arrived. */
export interface HostData<T> {
  data: T | null;
  /** Why the last fetch failed; `data` is kept. Cleared by the next good fetch. */
  error: string | null;
  loading: boolean;
  /** Unix ms of the last good fetch. */
  fetchedAt: number | null;
  refresh: () => Promise<void>;
}

/**
 * Loads a screen's own data once the link is up and again on every
 * reconnect (`useLinkUps`), keeping the last good data when a fetch fails
 * or the link drops. A reply that arrives after a newer fetch started is
 * dropped. Pass `enabled: false` while the host cannot serve the screen.
 */
export function useHostData<T>(
  connectionId: string,
  load: (session: ConnectionSession) => Promise<T>,
  options: { enabled?: boolean; key?: string; cache?: string } = {},
): HostData<T> {
  const { enabled = true, key = "", cache } = options;
  const client = useMobileClient();
  const session = useSession(connectionId);
  const cacheKey = cache === undefined ? null : `${connectionId}\u0000${cache}`;
  const store = (): Map<string, Kept> | null => {
    if (cacheKey === null) return null;
    let m = kept.get(client);
    if (!m) kept.set(client, (m = new Map()));
    return m;
  };
  const connected = useConnectionStatus(connectionId)?.state === "connected";
  const linkUps = useLinkUps(connectionId);
  const [state, setState] = useState<Omit<HostData<T>, "refresh">>(() => {
    const k = cacheKey === null ? undefined : store()?.get(cacheKey);
    return { data: (k?.data as T | undefined) ?? null, error: null, loading: false, fetchedAt: k?.fetchedAt ?? null };
  });
  const loadRef = useRef(load);
  loadRef.current = load;
  const latest = useRef(0);
  const alive = useRef(true);

  const refresh = useCallback(async () => {
    const id = ++latest.current;
    setState((s) => ({ ...s, loading: true }));
    try {
      const data = await loadRef.current(session);
      const fetchedAt = Date.now();
      // Keep it even if the screen has gone: the next visit starts from it.
      if (cacheKey !== null && id === latest.current) store()?.set(cacheKey, { data, fetchedAt });
      if (alive.current && id === latest.current) setState({ data, error: null, loading: false, fetchedAt });
    } catch (e) {
      if (alive.current && id === latest.current) setState((s) => ({ ...s, error: errorMessage(e), loading: false }));
    }
  }, [session, cacheKey]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!connected || !enabled) return;
    void refresh();
  }, [connected, enabled, linkUps, key, refresh]);

  // A fetch still in flight when the screen goes away must not set state.
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  return { ...state, refresh };
}

/** Which of a screen's states to draw. The same matrix for every tab. */
export type Phase = "checking" | "update" | "auth" | "content" | "error" | "loading" | "unreachable";

/**
 * `update`: the host lacks the feature. `checking`: capabilities not known.
 * `content`: data to show (kept while offline or after a failed refresh).
 * `error`: nothing loaded and the last fetch failed. `unreachable`: nothing
 * loaded and the link is down. `loading`: nothing loaded yet.
 */
export function screenPhase(args: {
  gate: FeatureGate;
  linkState: string | undefined;
  hasData: boolean;
  error: string | null;
}): Phase {
  const { gate, linkState, hasData, error } = args;
  // A session that ended before the host said what it supports will not say it now.
  if (gate === "checking") return linkState === "ended" ? "unreachable" : "checking";
  if (gate === "unsupported") return "update";
  if (hasData) return "content";
  if (linkState === "auth_failed") return "auth";
  if (error && linkState === "connected") return "error";
  if (linkState && linkState !== "connected" && linkState !== "connecting") return "unreachable";
  return "loading";
}

/** Gate by feature alone: a role too low to call a method is "view only", not "update your desktop". */
export function useScreenGate(connectionId: string, feature: string): FeatureGate {
  return useFeatureGate(connectionId, feature);
}
