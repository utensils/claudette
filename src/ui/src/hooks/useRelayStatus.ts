import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { getRelayStatus } from "../services/tauri";
import { useAppStore } from "../stores/useAppStore";
import type { RelayStatus } from "../types/relay";

/** Rust's `relay-status` event (`relay_ui::RELAY_STATUS_EVENT`). */
export const RELAY_STATUS_EVENT = "relay-status";

/**
 * Keep `relayStatus` in the store current: read it once, then follow
 * the `relay-status` event. Reading never starts the relay, so this is
 * safe to mount at launch.
 */
export function useRelayStatus(): RelayStatus | null {
  const setRelayStatus = useAppStore((s) => s.setRelayStatus);
  useEffect(() => {
    let cancelled = false;
    getRelayStatus()
      .then((status) => {
        if (!cancelled) setRelayStatus(status);
      })
      .catch((e) => console.error("Failed to read relay status:", e));
    const unlisten = listen<RelayStatus>(RELAY_STATUS_EVENT, (event) => {
      setRelayStatus(event.payload);
    });
    return () => {
      cancelled = true;
      void unlisten.then((fn) => fn());
    };
  }, [setRelayStatus]);
  return useAppStore((s) => s.relayStatus);
}
