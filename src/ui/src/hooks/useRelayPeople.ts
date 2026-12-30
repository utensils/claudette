import { useCallback, useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { relayListPeople } from "../services/tauri";
import { useAppStore } from "../stores/useAppStore";
import type { RelayJoinRequest, RelayPeople } from "../types/relay";
import { shouldLoadPeople } from "../components/people/peopleModel";

/** Rust's `relay-join-requests` event (`relay_people::JOIN_REQUESTS_EVENT`). */
export const JOIN_REQUESTS_EVENT = "relay-join-requests";

/** How often the host's people are re-read while the section is shown. */
export const PEOPLE_REFRESH_MS = 10_000;

/**
 * Keep `relayPeople` current while this device is enrolled: read it,
 * follow `relay-join-requests`, and re-read every few seconds (sessions
 * start and end without an event). While not enrolled (the relay off
 * included) it invokes nothing and starts no timer.
 */
export function useRelayPeople(): { people: RelayPeople | null; refresh: () => void } {
  const enrolled = useAppStore((s) => shouldLoadPeople(s.relayStatus));
  const setRelayPeople = useAppStore((s) => s.setRelayPeople);
  const refresh = useCallback(() => {
    relayListPeople()
      .then((p) => setRelayPeople(p))
      .catch((e) => console.error("Failed to read relay people:", e));
  }, [setRelayPeople]);

  useEffect(() => {
    if (!enrolled) return;
    refresh();
    const timer = window.setInterval(refresh, PEOPLE_REFRESH_MS);
    const unlisten = listen<RelayJoinRequest[]>(JOIN_REQUESTS_EVENT, (event) => {
      const current = useAppStore.getState().relayPeople;
      if (current) setRelayPeople({ ...current, join_requests: event.payload });
      else refresh();
    });
    return () => {
      window.clearInterval(timer);
      void unlisten.then((fn) => fn());
    };
  }, [enrolled, refresh, setRelayPeople]);

  return { people: useAppStore((s) => s.relayPeople), refresh };
}
